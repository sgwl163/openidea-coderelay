use std::collections::{HashMap, HashSet};

use openidea_plugin::{Event, Invocation, Position, host, providers::Document, text};

use crate::{
    config::Config,
    prompt::{RelatedSnippet, eligible},
};

const MAX_TABS: usize = 16;
const MAX_BYTES: usize = 128 * 1024;

#[derive(Default)]
pub(crate) struct RelatedCache {
    root: String,
    files: Vec<Snapshot>,
    active: Option<String>,
    ambiguous_focus: bool,
}

struct Snapshot {
    doc: Document,
    key: String,
    path: String,
    symbols: HashMap<String, usize>,
}

impl Snapshot {
    fn new(doc: Document, key: String, root: &str) -> Self {
        let path = doc.path.replace('\\', "/")[root.trim_end_matches('/').len() + 1..].to_owned();
        let mut symbols = HashMap::new();
        for line in doc.text.lines() {
            let mut prev = "";
            for word in words(line) {
                if identifier(word) && (symbols.len() < 4096 || symbols.contains_key(word)) {
                    let offset = word.as_ptr() as usize - doc.text.as_ptr() as usize;
                    let location = symbols.entry(word.to_owned()).or_insert(offset);
                    if matches!(
                        prev,
                        "fn" | "def"
                            | "function"
                            | "struct"
                            | "class"
                            | "interface"
                            | "type"
                            | "enum"
                            | "const"
                    ) {
                        *location = offset;
                    }
                }
                prev = word;
            }
        }
        Self {
            doc,
            key,
            path,
            symbols,
        }
    }
}

fn enabled(cfg: &Config) -> bool {
    cfg.enabled && cfg.related_tabs && cfg.related_files > 0 && cfg.related_chars > 0
}

pub(crate) fn path_key(path: &str) -> String {
    let mut path = path.replace('\\', "/");
    if path.as_bytes().get(1..3) == Some(b":/") || path.starts_with("//") {
        path.make_ascii_lowercase();
    }
    path
}

fn relative<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let rest = path
        .strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')?;
    (!rest.split('/').any(|p| matches!(p, "" | "." | ".."))).then_some(rest)
}

fn owned(path: &str, root: &str, roots: &[String]) -> bool {
    let mut owners = roots.iter().filter(|r| relative(path, r).is_some());
    owners.next().is_some_and(|r| r == root) && owners.next().is_none()
}

impl RelatedCache {
    pub(crate) fn handle_events(
        &mut self,
        events: &[Event],
        ctx: &Invocation,
        cfg: &Config,
        subscriptions_ready: bool,
    ) {
        if !subscriptions_ready || !enabled(cfg) {
            self.files.clear();
            return;
        }
        let edits_only = !events.is_empty()
            && events
                .iter()
                .all(|e| matches!(e, Event::DocumentChanged(_)));
        let window = edits_only.then(host::open_editors);
        if matches!(&window, Some(Err(openidea_plugin::Error::Denied(_)))) {
            self.files.clear();
            return;
        }
        // Background document changes carry a root but may have no invoking window.
        if edits_only
            && (ctx.project().is_none()
                || matches!(&window, Some(Err(openidea_plugin::Error::Invalid(_)))))
        {
            let Ok(projects) = host::projects() else {
                self.files.clear();
                return;
            };
            let Ok(roots) = projects
                .iter()
                .map(|p| p.root().map(|r| path_key(&r)))
                .collect::<Result<Vec<_>, _>>()
            else {
                self.files.clear();
                return;
            };
            let Some(index) = roots.iter().position(|r| r == &self.root) else {
                self.files.clear();
                return;
            };
            self.files.retain_mut(|file| {
                if !owned(&file.key, &self.root, &roots) || !eligible(&file.doc, cfg) {
                    return false;
                }
                for event in events {
                    let Event::DocumentChanged(change) = event else {
                        continue;
                    };
                    let path = path_key(&change.path);
                    let matches = file.key == path
                        || relative(&file.key, &self.root)
                            .is_some_and(|rel| rel.eq_ignore_ascii_case(&path));
                    if !matches {
                        continue;
                    }
                    if change
                        .project
                        .as_ref()
                        .is_none_or(|p| path_key(p) != self.root)
                    {
                        return false;
                    }
                    let Ok(snapshot) = projects[index].document(&file.doc.path) else {
                        return false;
                    };
                    if snapshot.text.len() > MAX_BYTES {
                        return false;
                    }
                    let doc = Document {
                        path: file.doc.path.clone(),
                        language: file.doc.language.clone(),
                        version: snapshot.version,
                        text: snapshot.text,
                    };
                    *file = Snapshot::new(doc, file.key.clone(), &self.root);
                    break;
                }
                true
            });
            return;
        }
        let mut refresh = false;
        for event in events {
            match event {
                Event::DocumentChanged(change) => {
                    let path = path_key(&change.path);
                    // Background changes may lack a project. Invalidate every matching suffix.
                    self.files.retain(|f| {
                        let key = &f.key;
                        *key != path
                            && !key.strip_suffix(&path).is_some_and(|s| s.ends_with('/'))
                            && !relative(key, &self.root)
                                .is_some_and(|rel| rel.eq_ignore_ascii_case(&path))
                    });
                }
                Event::EditorFocused(_) => (),
                Event::FileOpened(_)
                | Event::FileSaved(_)
                | Event::FilesChanged(_)
                | Event::ProjectClosed(_) => self.files.clear(),
                Event::Other { kind, .. }
                    if matches!(
                        kind.as_str(),
                        "file-closed"
                            | "file-renamed"
                            | "files-changed"
                            | "document-changed"
                            | "settings-changed"
                    ) =>
                {
                    self.files.clear()
                }
                _ => continue,
            }
            refresh = true;
        }
        if !refresh {
            return;
        }
        // open_editors is window-scoped. A provider call has no equivalent window handle.
        let (Some(project), Ok(editors)) =
            (ctx.project(), window.unwrap_or_else(host::open_editors))
        else {
            self.files.clear();
            return;
        };
        let roots = host::projects().and_then(|projects| {
            projects
                .iter()
                .map(|p| p.root().map(|r| path_key(&r)))
                .collect::<Result<Vec<_>, _>>()
        });
        let (Ok(root), Ok(roots)) = (project.root(), roots) else {
            self.files.clear();
            return;
        };
        // Without a window ID an unexplained tab-set change for the same
        // focused path could be a switch to another window on the same root.
        if events
            .iter()
            .any(|event| matches!(event, Event::EditorFocused(_)))
            && !events.iter().any(|event| {
                matches!(
                    event,
                    Event::FileOpened(_) | Event::FilesChanged(_) | Event::Other { kind: _, .. }
                )
            })
            && !self.files.is_empty()
            && self.root == path_key(&root)
            && editors
                .iter()
                .any(|e| e.active && self.active.as_deref() == Some(&path_key(&e.path)))
            && self
                .files
                .iter()
                .any(|f| !editors.iter().any(|e| path_key(&e.path) == f.key))
        {
            self.ambiguous_focus = true;
        }
        self.reconcile(path_key(&root), &roots, editors, cfg, |path| {
            project.document(path).ok()
        });
    }

    #[cfg(test)]
    pub(crate) fn set_open_documents(&mut self, root: &str, docs: &[Document], cfg: &Config) {
        self.files.clear();
        let root = path_key(root);
        let editors = docs
            .iter()
            .map(|d| openidea_plugin::OpenEditor {
                path: d.path.clone(),
                language: d.language.clone(),
                active: docs.first().is_some_and(|active| active.path == d.path),
                dirty: true,
            })
            .collect();
        self.reconcile(root.clone(), &[root], editors, cfg, |path| {
            docs.iter()
                .find(|d| d.path == path)
                .map(|d| openidea_plugin::Document {
                    version: d.version,
                    text: d.text.clone(),
                })
        });
    }

    fn reconcile(
        &mut self,
        root: String,
        roots: &[String],
        editors: Vec<openidea_plugin::OpenEditor>,
        cfg: &Config,
        mut read: impl FnMut(&str) -> Option<openidea_plugin::Document>,
    ) {
        if self.root != root {
            self.files.clear();
        }
        self.root = root;
        let mut active = editors.iter().filter(|e| e.active);
        let focused = active.next().map(|editor| path_key(&editor.path));
        if self.active != focused {
            self.ambiguous_focus = false;
        }
        self.active = focused;
        if self.active.is_none() || active.next().is_some() {
            self.files.clear();
            return;
        }
        let mut previous = std::mem::take(&mut self.files);
        let mut editors = editors;
        editors.sort_by_key(|editor| !editor.active);
        for editor in editors {
            let key = path_key(&editor.path);
            if editor.path.len() > 4096
                || editor.language.len() > 128
                || !owned(&key, &self.root, roots)
            {
                continue;
            }
            let mut doc = Document {
                path: editor.path,
                language: editor.language,
                version: 0,
                text: String::new(),
            };
            if !eligible(&doc, cfg) {
                continue;
            }
            if let Some(index) = previous
                .iter()
                .position(|f| f.doc.path == doc.path && f.doc.language == doc.language)
            {
                self.files.push(previous.swap_remove(index));
            } else if let Some(snapshot) = read(&doc.path)
                && snapshot.text.len() <= MAX_BYTES
            {
                doc.version = snapshot.version;
                doc.text = snapshot.text;
                if !doc.text.trim().is_empty() || editor.active {
                    self.files.push(Snapshot::new(doc, key, &self.root));
                }
            }
            if self.files.len() == MAX_TABS {
                break;
            }
        }
    }

    pub(crate) fn active_snapshot(&self) -> Option<&Document> {
        self.files
            .iter()
            .find(|file| !self.ambiguous_focus && Some(&file.key) == self.active.as_ref())
            .map(|f| &f.doc)
    }

    pub(crate) fn follow_up_documents(
        &self,
        doc: &Document,
        at: Position,
        cfg: &Config,
        symbols: &[&str],
    ) -> Vec<&Document> {
        self.ranked(doc, at, cfg, symbols)
            .into_iter()
            .map(|(f, _)| &f.doc)
            .collect()
    }

    fn ranked(
        &self,
        doc: &Document,
        at: Position,
        cfg: &Config,
        extra_symbols: &[&str],
    ) -> Vec<(&Snapshot, usize)> {
        if self.files.is_empty() || self.ambiguous_focus || !enabled(cfg) || !eligible(doc, cfg) {
            return Vec::new();
        }
        let key = path_key(&doc.path);
        // The SDK deduplicates equal project roots across windows. Check the
        // focused buffer's identity as far as the provider payload permits.
        if self.active.as_deref() != Some(&key)
            || !self
                .files
                .iter()
                .any(|f| f.key == key && f.doc.version == doc.version && f.doc.text == doc.text)
        {
            return Vec::new();
        }
        let Some(offset) = text::offset(&doc.text, at) else {
            return Vec::new();
        };
        let start = doc.text.ceil_char_boundary(offset.saturating_sub(768));
        let end = doc
            .text
            .floor_char_boundary((offset + 256).min(doc.text.len()));
        let mut nearby: HashSet<_> = words(&doc.text[start..end])
            .filter(|word| identifier(word))
            .collect();
        nearby.extend(extra_symbols.iter().copied());
        let call = doc.text[start..offset]
            .trim_end()
            .trim_end_matches('(')
            .trim_end();
        let focus = call
            .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
            .next()
            .filter(|s| identifier(s));
        let header = &doc.text[..doc.text.floor_char_boundary(doc.text.len().min(8192))];
        let active = relative(&key, &self.root).unwrap_or("");
        let mut imported = HashSet::new();
        for spec in header.lines().filter_map(import_specifier) {
            let mut target = module_path(active, spec);
            if key.as_bytes().get(1..3) == Some(b":/") || key.starts_with("//") {
                target.make_ascii_lowercase();
            }
            let mut matches = self.files.iter().filter(|f| {
                let path = relative(&f.key, &self.root).unwrap_or("");
                let stem = path.rsplit_once('.').map_or(path, |(p, _)| p);
                let module = stem
                    .strip_suffix("/index")
                    .or_else(|| stem.strip_suffix("/mod"))
                    .unwrap_or(stem);
                path == target
                    || module == target
                    || (!spec.starts_with('.')
                        && module
                            .strip_suffix(&target)
                            .is_some_and(|prefix| prefix.ends_with('/')))
            });
            if let Some(file) = matches.next()
                && matches.next().is_none()
            {
                imported.insert(&file.key);
            }
        }
        let mut ranked = Vec::new();
        for file in &self.files {
            if file.key == key || !eligible(&file.doc, cfg) || file.doc.text.is_empty() {
                continue;
            }
            let imported = imported.contains(&file.key);
            let mut hits = 0;
            let mut anchor = usize::MAX;
            for offset in nearby.iter().filter_map(|word| file.symbols.get(*word)) {
                hits += 1;
                anchor = anchor.min(*offset);
            }
            if imported || hits > 0 {
                ranked.push((
                    imported,
                    focus.is_some_and(|word| file.symbols.contains_key(word)),
                    hits,
                    file,
                    focus
                        .and_then(|word| file.symbols.get(word))
                        .copied()
                        .unwrap_or(if hits == 0 { 0 } else { anchor }),
                ));
            }
        }
        ranked.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.cmp(&a.1))
                .then(b.2.cmp(&a.2))
                .then(a.3.path.cmp(&b.3.path))
        });
        ranked.truncate(cfg.related_files as usize);
        ranked
            .into_iter()
            .map(|(_, _, _, file, anchor)| (file, anchor))
            .collect()
    }

    pub(crate) fn snippets(
        &self,
        doc: &Document,
        at: Position,
        cfg: &Config,
    ) -> Vec<RelatedSnippet> {
        let ranked = self.ranked(doc, at, cfg, &[]);
        let count = ranked.len();
        let mut budget = cfg.related_chars as usize;
        let mut result = Vec::new();
        for (i, (file, anchor)) in ranked.into_iter().enumerate() {
            if budget == 0 {
                break;
            }
            let limit = budget.div_ceil(count - i);
            let source = &file.doc.text;
            let earliest = source.ceil_char_boundary(anchor.saturating_sub(limit / 2));
            let start = source[earliest..anchor]
                .rfind('\n')
                .map_or(earliest, |at| earliest + at + 1);
            let text: String = source[start..].chars().take(limit).collect();
            budget -= text.chars().count();
            result.push(RelatedSnippet {
                path: file.path.clone(),
                text,
            });
        }
        result
    }
}

// Recognize common single-line JS, Python, Rust and C module references.
fn import_specifier(line: &str) -> Option<&str> {
    let line = line.trim();
    let value = if let Some((_, value)) = line.split_once("require(") {
        value
    } else if let Some((_, value)) = line.split_once(" from ") {
        value
    } else {
        [
            "import ", "from ", "pub use ", "use ", "pub mod ", "mod ", "#include",
        ]
        .iter()
        .find_map(|prefix| line.strip_prefix(prefix))?
    };
    let value = value.trim_start().trim_start_matches(['\'', '"', '<']);
    let spec = value
        .split(['\'', '"', '>', ';', ',', '{', ' ', ')'])
        .next()?;
    (!spec.is_empty()).then_some(spec)
}

fn module_path(active: &str, spec: &str) -> String {
    let mut parts = Vec::new();
    let spec = spec.trim_start_matches("crate::").replace("::", "/");
    if (spec.starts_with("./") || spec.starts_with("../"))
        && let Some((dir, _)) = active.rsplit_once('/')
    {
        parts.extend(dir.split('/'));
    }
    for part in spec.split('/') {
        match part {
            "." | "" => (),
            ".." => {
                if parts.pop().is_none() {
                    return String::new();
                }
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
}

pub(crate) fn identifier(s: &str) -> bool {
    s.len() >= 4
        && s.len() <= 128
        && !s.starts_with(char::is_numeric)
        && !matches!(
            s,
            "import"
                | "export"
                | "from"
                | "return"
                | "const"
                | "function"
                | "class"
                | "self"
                | "this"
                | "None"
                | "Some"
                | "null"
                | "true"
                | "false"
                | "static"
                | "public"
                | "private"
                | "void"
                | "async"
                | "await"
                | "impl"
                | "struct"
                | "enum"
                | "type"
                | "else"
                | "match"
                | "while"
                | "crate"
                | "super"
                | "default"
                | "string"
                | "String"
                | "number"
                | "interface"
                | "require"
                | "Result"
                | "Option"
                | "main"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{DocumentChanged, mock::MockHost};

    fn doc(path: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: "typescript".into(),
            version: 1,
            text: text.into(),
        }
    }

    #[test]
    fn relative_import_beats_shared_symbol_and_excerpts_share_unicode_budget() {
        let docs = [
            doc(
                "/p/src/page.ts",
                "import './api';
renderWidget()",
            ),
            doc("/p/src/api.ts", "你好世界你好世界你好世界"),
            doc("/p/lib/api.ts", "unrelated"),
            doc("/p/widget.ts", "function renderWidget() {}"),
            doc("/p/.env", "renderWidget"),
        ];
        let cfg = Config {
            related_chars: 10,
            ..Config::default()
        };
        let mut cache = RelatedCache::default();
        cache.set_open_documents("/p", &docs, &cfg);
        let at = Position::new(1, 0);
        let snippets = cache.snippets(&docs[0], at, &cfg);
        assert_eq!(
            snippets.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
            ["src/api.ts", "widget.ts"]
        );
        assert_eq!(
            snippets
                .iter()
                .map(|s| s.text.chars().count())
                .sum::<usize>(),
            10
        );
        assert_eq!(snippets[0].text, "你好世界你");
        let mut filtered = cfg.clone();
        filtered.skip_globs.push("page.ts".into());
        assert!(cache.snippets(&docs[0], at, &filtered).is_empty());
        filtered.skip_globs.pop();
        filtered.skip_globs.push("api.ts".into());
        assert_eq!(cache.snippets(&docs[0], at, &filtered)[0].path, "widget.ts");
        filtered.languages = vec!["rust".into()];
        assert!(cache.snippets(&docs[0], at, &filtered).is_empty());
    }

    #[test]
    fn excerpt_centers_on_the_called_function_in_a_large_imported_module() {
        let docs = [
            doc(
                "/p/page.ts",
                "import { getUser, getTeam } from './api';\ngetUser(",
            ),
            doc(
                "/p/api.ts",
                &format!(
                    "export function getTeam() {{}}\n{}export function getUser(id: UserId) {{}}",
                    "// filler\n".repeat(100)
                ),
            ),
        ];
        let cfg = Config {
            related_chars: 80,
            ..Config::default()
        };
        let mut cache = RelatedCache::default();
        cache.set_open_documents("/p", &docs, &cfg);
        let snippets = cache.snippets(&docs[0], Position::new(1, 8), &cfg);
        assert!(snippets[0].text.contains("getUser(id: UserId)"));
    }

    #[test]
    fn ambiguous_modules_and_project_owners_are_excluded() {
        let docs = [
            doc("/p/app.ts", "import 'api';"),
            doc("/p/src/api.ts", "const left = 1;"),
            doc("/p/lib/api.ts", "const right = 2;"),
        ];
        let cfg = Config::default();
        let mut cache = RelatedCache::default();
        cache.set_open_documents("/p", &docs, &cfg);
        assert!(
            cache
                .snippets(&docs[0], Position::new(0, 0), &cfg)
                .is_empty()
        );
        let roots = ["/p".into(), "/p/sub".into()];
        assert!(!owned("/p/sub/a.ts", "/p/sub", &roots));
        assert!(!owned("/p2/a.ts", "/p", &roots));
        assert!(!owned("/p/../a.ts", "/p", &roots));
    }

    #[test]
    fn window_events_refresh_unsaved_edits_and_drop_closed_renamed_or_disabled_buffers() {
        let host = MockHost::install().with_capabilities(&["project.read", "editor.read"]);
        host.set_project_root(Some("/p"));
        let cfg = Config::default();
        let mut cache = RelatedCache::default();
        host.open_editor("/p/a.ts", "typescript", "old", &[]);
        cache.handle_events(
            &[Event::FileOpened("/p/a.ts".into())],
            &host.invocation(),
            &cfg,
            true,
        );
        assert_eq!(cache.files[0].doc.text, "old");
        host.type_in_editor(" + unsaved");
        let change = DocumentChanged {
            path: "a.ts".into(),
            project: Some("/p".into()),
            base_version: 1,
            version: 2,
            changes: vec![],
        };
        cache.handle_events(
            &[Event::DocumentChanged(change)],
            &host.invocation(),
            &cfg,
            true,
        );
        assert_eq!(cache.files[0].doc.text, "old + unsaved");
        host.open_editor("/p/b.ts", "typescript", "renamed", &[]);
        cache.handle_events(
            &[Event::Other {
                kind: "file-closed".into(),
                data: r#""/p/a.ts""#.into(),
            }],
            &host.invocation(),
            &cfg,
            true,
        );
        assert_eq!(cache.files.len(), 1);
        assert_eq!(cache.files[0].path, "b.ts");
        cache.handle_events(&[], &host.invocation(), &cfg, false);
        assert!(cache.files.is_empty());
        let host = host.with_capabilities(&["project.read"]);
        cache.handle_events(
            &[Event::EditorFocused(Some("/p/b.ts".into()))],
            &host.invocation(),
            &cfg,
            true,
        );
        assert!(cache.files.is_empty());
    }
}
