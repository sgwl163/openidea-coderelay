use openidea_plugin::{
    Context, Diagnostic, Event, EventKind, Invocation, host, providers::Document,
};

const MAX_FILES: usize = 8;
const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
const MAX_PROBLEMS: usize = 64;

#[derive(Default)]
pub(crate) struct ProblemCache {
    enabled: bool,
    files: Vec<File>,
}

struct File {
    path: String,
    version: u64,
    text: String,
    reports: Vec<(Diagnostic, bool)>,
}

impl ProblemCache {
    pub(crate) fn subscribe(&mut self, ctx: &Context) -> bool {
        self.files.clear();
        self.enabled = ctx.has("project.read")
            && ctx.has("editor.read")
            && host::subscribe_paths(EventKind::DocumentChanged.name(), &["**/*"]).is_ok();
        if self.enabled {
            for kind in [
                EventKind::ProblemsChanged,
                EventKind::FilesChanged,
                EventKind::FileOpened,
                EventKind::FileClosed,
                EventKind::ProjectClosed,
            ] {
                if host::subscribe(kind).is_err() {
                    self.enabled = false;
                    break;
                }
            }
        }
        self.enabled
    }

    pub(crate) fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        if !self.enabled {
            return;
        }
        // Coalesce window-wide notifications. Apply invalidations following the last refresh in order.
        let refresh = events.iter().rposition(|event| {
            matches!(event, Event::EditorFocused(Some(_)))
                || matches!(event, Event::Other {kind, ..} if kind == "problems-changed")
        });
        for (index, event) in events.iter().enumerate() {
            self.invalidate(event);
            if Some(index) == refresh {
                self.refresh(ctx);
            }
        }
    }

    fn invalidate(&mut self, event: &Event) {
        match event {
            Event::DocumentChanged(change) => {
                self.invalidate_path(&change.path, change.project.as_deref())
            }
            Event::FileOpened(path) => self.files.retain(|f| f.path != path.replace('\\', "/")),
            Event::Other { kind, data } if kind == "file-closed" => {
                if let Ok(path) = serde_json::from_str::<String>(data) {
                    self.files.retain(|f| f.path != path.replace('\\', "/"));
                } else {
                    self.files.clear();
                }
            }
            Event::ProjectClosed(_) => self.files.clear(),
            Event::FilesChanged(batch) => {
                for path in batch
                    .created
                    .iter()
                    .chain(&batch.modified)
                    .chain(&batch.removed)
                {
                    self.invalidate_path(path, batch.project.as_deref());
                }
            }
            Event::Other { kind, .. } if kind == "document-changed" || kind == "files-changed" => {
                for file in &mut self.files {
                    for (_, valid) in &mut file.reports {
                        *valid = false;
                    }
                }
            }
            _ => {}
        }
    }

    fn invalidate_path(&mut self, path: &str, project: Option<&str>) {
        let path = path.replace('\\', "/");
        let absolute = project
            .map(|root| format!("{}/{}", root.replace('\\', "/").trim_end_matches('/'), path));
        for file in &mut self.files {
            if file.path == path
                || absolute.as_ref() == Some(&file.path)
                || (project.is_none()
                    && file
                        .path
                        .strip_suffix(&path)
                        .is_some_and(|prefix| prefix.ends_with('/')))
            {
                for (_, valid) in &mut file.reports {
                    *valid = false;
                }
            }
        }
    }

    fn refresh(&mut self, ctx: &Invocation) {
        let (Some(project), Ok(mut editors)) = (ctx.project(), host::open_editors()) else {
            self.files.clear();
            return;
        };
        editors.sort_by_key(|e| !e.active);
        let mut previous = std::mem::take(&mut self.files);
        for editor in editors.into_iter().take(MAX_FILES) {
            let path = editor.path;
            if path.len() > 4096 {
                continue;
            }
            let Ok(before) = project.document(&path) else {
                continue;
            };
            if before.text.len() > MAX_DOCUMENT_BYTES {
                continue;
            }
            let Ok(groups) = host::problems(Some(&path)) else {
                continue;
            };
            let key = path.replace('\\', "/");
            let reports: Vec<_> = groups
                .into_iter()
                .filter(|g| g.path.replace('\\', "/") == key)
                .flat_map(|g| {
                    g.diagnostics.into_iter().filter_map(move |mut d| {
                        let source = d.source.as_deref().unwrap_or(&g.source);
                        if !matches!(
                            d.severity,
                            openidea_plugin::Severity::Error | openidea_plugin::Severity::Warning
                        ) || d.message.len() > 2048
                            || source.len() > 256
                            || d.code.as_ref().is_some_and(|v| v.len() > 256)
                        {
                            return None;
                        }
                        d.source = Some(source.to_owned());
                        d.related = Vec::new();
                        Some(d)
                    })
                })
                .take(MAX_PROBLEMS)
                .collect();
            if reports.is_empty() || !project.document(&path).is_ok_and(|after| after == before) {
                continue;
            }
            let old = previous
                .iter()
                .position(|f| f.path == key)
                .map(|i| previous.swap_remove(i));
            self.files
                .push(File::new(key, before, reports, old.as_ref()));
        }
    }

    pub(crate) fn on_line(&self, doc: &Document, line: u32) -> impl Iterator<Item = &Diagnostic> {
        let path = doc.path.replace('\\', "/");
        self.files
            .iter()
            .find(|f| f.version == doc.version && f.path == path && f.text == doc.text)
            .into_iter()
            .flat_map(|file| &file.reports)
            .filter_map(move |(d, valid)| {
                (*valid && d.range.start.line <= line && line <= d.range.end.line).then_some(d)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{Position, Range, Severity, mock::MockHost};

    const PATH: &str = "/project/foo.ts";
    fn changed() -> Event {
        Event::Other {
            kind: "problems-changed".into(),
            data: "{}".into(),
        }
    }
    fn setup() -> (MockHost, ProblemCache, Document) {
        let mock =
            MockHost::install().with_capabilities(&["events", "editor.read", "project.read"]);
        mock.open_editor(PATH, "typescript", "foo = bar\nbaz", &[]);
        let mut cache = ProblemCache::default();
        cache.subscribe(&mock.context("test"));
        let doc = Document {
            path: PATH.into(),
            language: "typescript".into(),
            version: mock.editor_version(),
            text: mock.editor_text(),
        };
        (mock, cache, doc)
    }
    fn diagnostic(message: &str) -> Diagnostic {
        Diagnostic::new(
            Range::new(Position::new(0, 0), Position::new(0, 3)),
            Severity::Error,
            message,
        )
    }

    #[test]
    fn window_refresh_retains_all_matching_problems_and_their_source() {
        let (mock, mut cache, doc) = setup();
        let first = diagnostic("unknown foo");
        let mut second = diagnostic("range spans two lines");
        second.range = Range::new(Position::new(0, 6), Position::new(1, 3));
        second.source = Some("eslint".into());
        let mut hint = diagnostic("hint");
        hint.severity = Severity::Hint;
        host::publish_diagnostics(PATH, &[first, second, hint]).unwrap();
        cache.handle_events(&[changed()], &mock.invocation());
        let sources: Vec<_> = cache
            .on_line(&doc, 0)
            .map(|d| d.source.as_deref())
            .collect();
        assert_eq!(sources, [Some("mock"), Some("eslint")]);
        assert_eq!(cache.on_line(&doc, 1).count(), 1);
        for wrong in [
            Document {
                version: 3,
                ..doc.clone()
            },
            Document {
                text: "different".into(),
                ..doc.clone()
            },
            Document {
                path: "/other/foo.ts".into(),
                ..doc.clone()
            },
        ] {
            assert_eq!(cache.on_line(&wrong, 0).count(), 0);
        }
    }

    #[test]
    fn edit_and_unrelated_problems_notification_cannot_revive_an_old_report() {
        let (mock, mut cache, mut doc) = setup();
        let stale = diagnostic("old");
        host::publish_diagnostics(PATH, std::slice::from_ref(&stale)).unwrap();
        cache.handle_events(&[changed()], &mock.invocation());
        mock.type_in_editor("!");
        doc.version = mock.editor_version();
        doc.text = mock.editor_text();
        cache.handle_events(&[Event::from_other("document-changed".into(), r#"{"path":"foo.ts","project":"/project","baseVersion":1,"version":2,"changes":[]}"#.into()), changed()], &mock.invocation());
        assert_eq!(cache.on_line(&doc, 0).count(), 0);
        host::publish_diagnostics(PATH, &[stale, diagnostic("fresh")]).unwrap();
        cache.handle_events(&[changed()], &mock.invocation());
        assert_eq!(
            cache
                .on_line(&doc, 0)
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>(),
            ["fresh"]
        );
        cache.handle_events(
            &[Event::Other {
                kind: "file-closed".into(),
                data: serde_json::to_string(PATH).unwrap(),
            }],
            &mock.invocation(),
        );
        assert_eq!(cache.on_line(&doc, 0).count(), 0);
    }

    #[test]
    fn bounds_per_file_and_disables_reads_after_optional_grant_removed() {
        let (mock, mut cache, doc) = setup();
        let many: Vec<_> = (0..MAX_PROBLEMS + 4)
            .map(|i| diagnostic(&i.to_string()))
            .collect();
        host::publish_diagnostics(PATH, &many).unwrap();
        cache.handle_events(&[changed()], &mock.invocation());
        assert_eq!(cache.on_line(&doc, 0).count(), MAX_PROBLEMS);
        let mut ctx = mock.context("test");
        ctx.capabilities.retain(|c| c != "project.read");
        cache.subscribe(&ctx);
        cache.handle_events(&[changed()], &mock.invocation());
        assert_eq!(cache.on_line(&doc, 0).count(), 0);
    }
}

impl File {
    fn new(
        path: String,
        doc: openidea_plugin::Document,
        reports: Vec<Diagnostic>,
        old: Option<&File>,
    ) -> Self {
        let reports = reports
            .into_iter()
            .map(|d| {
                // A global ProblemsChanged may just concern a different file or source. The host does
                // not stamp diagnostics, so an unchanged old report cannot establish fresh analysis.
                let valid = old.is_none_or(|file| {
                    !file.reports.iter().any(|(previous, valid)| {
                        previous == &d
                            && (!valid || file.version != doc.version || file.text != doc.text)
                    })
                });
                (d, valid)
            })
            .collect();
        Self {
            path,
            version: doc.version,
            text: doc.text,
            reports,
        }
    }
}
