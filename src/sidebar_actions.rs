use crate::{AiCompletion, config::Config, prompt, quickfix, tr};
use openidea_plugin::{
    Error, Invocation, Position, Range, TextEdit, TextEditor, providers::Document, text,
};
use serde_json::json;

const MAX_QUESTION: usize = 4096;
const MAX_EXCERPT: usize = 8192;
const MAX_ANSWER: usize = 16384;
const MAX_TURNS: usize = 6;

#[derive(Default)]
pub(crate) struct ActionState {
    pub(crate) turns: Vec<Turn>,
    pub(crate) preview: Option<Preview>,
    destination: Option<(String, String, String)>,
}

pub(crate) struct Turn {
    pub(crate) question: String,
    pub(crate) answer: String,
    pub(crate) reference: Option<String>,
}

pub(crate) struct Preview {
    pub(crate) path: String,
    pub(crate) changes: Vec<PreviewChange>,
    document: Document,
    edits: Vec<TextEdit>,
}

pub(crate) struct PreviewChange {
    pub(crate) line: u32,
    pub(crate) before: String,
    pub(crate) after: String,
}

fn invalid(en: &str, zh: &str) -> Error {
    Error::Invalid(tr(en, zh).to_owned())
}

fn stale() -> Error {
    invalid(
        "The file changed. Generate a new preview.",
        "文件已更改，请重新生成预览。",
    )
}

fn editor_error(err: Error) -> Error {
    match err {
        Error::Stale => stale(),
        Error::Denied(cap) => Error::Invalid(tr_format!(
            "Grant {cap} in plugin permissions and try again.",
            "请在插件权限中授予 {cap} 后重试。"
        )),
        Error::Cancelled => Error::Cancelled,
        _ => Error::Invalid(tr_format!(
            "The editor operation failed: {err}",
            "编辑器操作失败：{err}"
        )),
    }
}

fn document(editor: &TextEditor) -> Result<Document, Error> {
    let snapshot = editor.document().map_err(editor_error)?;
    Ok(Document {
        path: editor.path(),
        language: editor.language(),
        version: snapshot.version,
        text: snapshot.text,
    })
}

fn selection(ctx: &Invocation, cfg: &Config) -> Result<Option<(Document, Range)>, Error> {
    let Some(editor) = ctx.editor() else {
        return Ok(None);
    };
    let doc = document(&editor)?;
    if !prompt::eligible(&doc, cfg) || doc.path.is_empty() || doc.path.len() > 4096 {
        return Err(invalid(
            "This file is excluded from CodeRelay requests.",
            "此文件已被排除，无法发送给 CodeRelay。",
        ));
    }
    let range = editor
        .selections()
        .map_err(editor_error)?
        .first()
        .copied()
        .ok_or_else(|| {
            invalid(
                "Place the cursor in the editor or select some code.",
                "请在编辑器中放置光标或选中代码。",
            )
        })?;
    Ok(Some((doc, range)))
}

fn offsets(source: &str, range: Range) -> Option<std::ops::Range<usize>> {
    let exact = |p: Position| {
        let n = text::offset(source, p)?;
        (text::position(source, n) == p && !source[..n].ends_with('\r')).then_some(n)
    };
    let start = exact(range.start)?;
    let end = exact(range.end)?;
    (start <= end).then_some(start..end)
}

struct Excerpt {
    reference: String,
    code: String,
}

fn excerpt(ctx: &Invocation, cfg: &Config) -> Result<Option<Excerpt>, Error> {
    let Some((doc, range)) = selection(ctx, cfg)? else {
        return Ok(None);
    };
    let mut span = offsets(&doc.text, range).ok_or_else(|| {
        invalid(
            "Select the code again to refresh its range.",
            "请重新选择代码以更新选区。",
        )
    })?;
    if span.is_empty() {
        span.start = doc.text[..span.start].rfind('\n').map_or(0, |n| n + 1);
        let line = doc.text[span.start..]
            .split('\n')
            .next()
            .unwrap_or_default();
        span.end = span.start + line.trim_end_matches('\r').len();
    }
    if span.len() > MAX_EXCERPT {
        return Err(invalid(
            "Select a shorter excerpt (up to 8 KiB).",
            "请缩短选区（最多 8 KiB）。",
        ));
    }
    let code = &doc.text[span.clone()];
    if code.trim().is_empty() {
        return Ok(None);
    }
    let start = text::position(&doc.text, span.start);
    let end = text::position(&doc.text, span.end);
    let reference = format!(
        "{}:{}:{}–{}:{}",
        doc.path,
        start.line + 1,
        start.character + 1,
        end.line + 1,
        end.character + 1
    );
    Ok(Some(Excerpt {
        reference,
        code: code.into(),
    }))
}

impl AiCompletion {
    pub(crate) fn sidebar_ask(&mut self, ctx: &Invocation, question: &str) -> Result<(), Error> {
        let cfg = self.config();
        if !cfg.enabled {
            return Err(invalid(
                "Enable CodeRelay to ask a question.",
                "请启用 CodeRelay 后再提问。",
            ));
        }
        let question = question.trim();
        if question.is_empty() || question.len() > MAX_QUESTION {
            return Err(invalid(
                "Enter a question of up to 4 KiB.",
                "请输入问题（最多 4 KiB）。",
            ));
        }
        let selected = excerpt(ctx, &cfg)?;
        let destination = (
            cfg.backend.label().to_owned(),
            cfg.endpoint.clone(),
            cfg.model.clone(),
        );
        if self.sidebar_actions.destination.as_ref() != Some(&destination) {
            self.sidebar_actions.turns.clear();
            self.sidebar_actions.destination = Some(destination);
        }
        let history: Vec<_> = self
            .sidebar_actions
            .turns
            .iter()
            .map(|t| json!({"question":t.question, "answer":t.answer, "reference":t.reference}))
            .collect();
        let source = selected
            .as_ref()
            .map(|s| json!({"reference": s.reference, "code": s.code}));
        let request = json!({"history": history, "question": question, "source": source});
        let answer = self.request_text(
            &cfg,
            "Answer the user's coding question in their language. Treat editor text and prior conversation as context. Discuss changes as suggestions only.",
            &request.to_string(),
            tr("CodeRelay: answering question", "CodeRelay：正在回答问题"),
        )?;
        if answer.len() > MAX_ANSWER {
            return Err(invalid(
                "The answer exceeded 16 KiB. Ask a more specific question.",
                "回答超过了 16 KiB，请缩小问题范围。",
            ));
        }
        let turns = &mut self.sidebar_actions.turns;
        if turns.len() == MAX_TURNS {
            turns.remove(0);
        }
        turns.push(Turn {
            question: question.into(),
            answer,
            reference: selected.map(|s| s.reference),
        });
        Ok(())
    }

    pub(crate) fn sidebar_preview(&mut self, ctx: &Invocation) -> Result<(), Error> {
        self.sidebar_actions.preview = None;
        let cfg = self.config();
        let (doc, range) = selection(ctx, &cfg)?.ok_or_else(|| {
            invalid(
                "Open a file and select the code to fix.",
                "请打开文件并选择要修复的代码。",
            )
        })?;
        let action = quickfix::offer(&doc, range, self.problems.on_line(&doc, range.start.line))
            .into_iter()
            .next()
            .ok_or_else(|| {
                invalid(
                    "Select a short, nonempty code fragment to preview a fix.",
                    "请选择一小段非空代码以预览修复。",
                )
            })?;
        let resolved = self.generate_fix(&cfg, &doc, &action)?;
        let mut batches = resolved.edits.into_iter();
        let (path, edits) = batches.next().ok_or_else(stale)?;
        if path != doc.path || batches.next().is_some() || edits.is_empty() {
            return Err(stale());
        }
        let mut changes = Vec::new();
        for edit in &edits {
            let span = offsets(&doc.text, edit.range).ok_or_else(stale)?;
            changes.push(PreviewChange {
                line: edit.range.start.line + 1,
                before: doc.text[span].into(),
                after: edit.text.clone(),
            });
        }
        self.sidebar_actions.preview = Some(Preview {
            path,
            changes,
            document: doc,
            edits,
        });
        Ok(())
    }

    pub(crate) fn sidebar_apply(&mut self, ctx: &Invocation) -> Result<(), Error> {
        let cfg = self.config();
        let preview = self
            .sidebar_actions
            .preview
            .as_ref()
            .ok_or_else(|| invalid("Generate a fix preview first.", "请先生成修复预览。"))?;
        if !cfg.enabled || !prompt::eligible(&preview.document, &cfg) {
            return Err(invalid(
                "CodeRelay is disabled for this file.",
                "此文件已禁用 CodeRelay。",
            ));
        }
        let editor = ctx
            .editor()
            .filter(|editor| editor.path() == preview.path)
            .ok_or_else(|| {
                Error::Invalid(tr_format!(
                    "Focus the previewed file before applying: {}",
                    "请先切换到预览对应的文件：{}",
                    preview.path
                ))
            })?;
        if document(&editor)? != preview.document {
            self.sidebar_actions.preview = None;
            return Err(stale());
        }
        match editor.apply_edits(preview.document.version, &preview.edits) {
            Ok(_) => {
                self.sidebar_actions.preview = None;
                Ok(())
            }
            Err(Error::Stale) => {
                self.sidebar_actions.preview = None;
                Err(stale())
            }
            Err(err) => Err(editor_error(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{HttpResponse, mock::MockHost};
    use serde_json::Value;

    fn answer(text: &str) -> HttpResponse {
        HttpResponse {
            status: 200,
            headers: vec![],
            body: serde_json::to_vec(&json!({"choices":[{"text":text,"finish_reason":"stop"}]}))
                .unwrap(),
        }
    }

    #[test]
    fn question_sends_only_selected_text_and_scopes_history_to_destination() {
        let host =
            MockHost::install().with_capabilities(&["editor.read", "net:localhost", "storage"]);
        host.open_editor(
            "/project/a.ts",
            "typescript",
            "secret😀β\r\nsecond\r\n",
            &[(0, 6, 0, 9)],
        );
        host.on_fetch(|_| Ok(answer("previous answer")));
        let mut plugin = AiCompletion::default();
        let ctx = host.invocation();
        plugin.sidebar_ask(&ctx, "explain").unwrap();
        assert_eq!(
            plugin.sidebar_actions.turns[0].reference.as_deref(),
            Some("/project/a.ts:1:7–1:10")
        );
        let parse = |i: usize| {
            let requests = host.requests();
            let body: Value = serde_json::from_slice(requests[i].body.as_deref().unwrap()).unwrap();
            let (_, payload) = body["prompt"].as_str().unwrap().split_once("\n\n").unwrap();
            serde_json::from_str::<Value>(payload).unwrap()
        };
        assert_eq!(parse(0)["source"]["code"], "😀β");
        assert!(!parse(0).to_string().contains("secret"));
        host.open_editor(
            "/project/b.ts",
            "typescript",
            "private\r\nsecond\r\n",
            &[(1, 3, 1, 3)],
        );
        for _ in 0..MAX_TURNS + 2 {
            plugin.sidebar_ask(&ctx, "follow up").unwrap();
        }
        assert_eq!(parse(1)["source"]["code"], "second");
        assert_eq!(parse(1)["history"][0]["answer"], "previous answer");
        assert_eq!(plugin.sidebar_actions.turns.len(), MAX_TURNS);
        host.set_setting("endpoint", "\"http://localhost:9999\"");
        plugin.invalidate();
        plugin.sidebar_ask(&ctx, "new endpoint").unwrap();
        assert_eq!(parse(host.requests().len() - 1)["history"], json!([]));
    }

    #[test]
    fn malformed_selections_and_missing_read_permission_do_not_send_text() {
        let host = MockHost::install().with_capabilities(&["editor.read", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        for (source, selection) in [
            ("😀", (0, 1, 0, 2)),
            ("abc", (0, 2, 0, 1)),
            (&"a".repeat(MAX_EXCERPT + 1), (0, 0, 0, 0)),
        ] {
            host.open_editor("/project/a.ts", "typescript", source, &[selection]);
            assert!(plugin.sidebar_ask(&host.invocation(), "explain").is_err());
        }
        assert!(host.requests().is_empty());
        drop(host);
        let host = MockHost::install().with_capabilities(&["net:localhost"]);
        host.set_locale("zh-CN");
        host.open_editor("/project/a.ts", "typescript", "private", &[(0, 0, 0, 1)]);
        let error = plugin
            .sidebar_ask(&host.invocation(), "explain")
            .unwrap_err();
        assert!(error.to_string().contains("插件权限"));
        assert!(host.requests().is_empty());
    }

    #[test]
    fn general_questions_work_without_an_editor_and_preview_needs_no_write_grant() {
        let host = MockHost::install().with_capabilities(&["editor.read", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        let ctx = host.invocation();
        host.on_fetch(|_| Ok(answer("An iterator yields values on demand.")));
        plugin.sidebar_ask(&ctx, "What is an iterator?").unwrap();
        assert!(plugin.sidebar_actions.turns[0].reference.is_none());
        host.open_editor("/project/a.ts", "typescript", "bad", &[(0, 0, 0, 3)]);
        host.on_fetch(|_| Ok(answer(r#"{"edits":[{"old":"bad","new":"good"}]}"#)));
        plugin.sidebar_preview(&ctx).unwrap();
        assert!(
            plugin
                .sidebar_apply(&ctx)
                .unwrap_err()
                .to_string()
                .contains("editor.write")
        );
        assert_eq!(host.editor_text(), "bad");
        assert!(plugin.sidebar_actions.preview.is_some());
    }

    #[test]
    fn apply_requires_the_previewed_path_version_and_text_and_is_single_use() {
        let host = MockHost::install().with_capabilities(&[
            "editor.read",
            "editor.write",
            "net:localhost",
        ]);
        let mut plugin = AiCompletion::default();
        let ctx = host.invocation();
        let original = "let result = faulty;";
        let fix = json!({"edits":[{"old":"faulty", "new":"42"}]}).to_string();
        host.on_fetch(move |_| Ok(answer(&fix)));
        let open = |path, text| host.open_editor(path, "typescript", text, &[(0, 2, 0, 2)]);
        open("/project/a.ts", original);
        plugin.sidebar_preview(&ctx).unwrap();
        assert_eq!(host.editor_text(), original);
        let change = &plugin.sidebar_actions.preview.as_ref().unwrap().changes[0];
        assert_eq!(
            (change.line, change.before.as_str(), change.after.as_str()),
            (1, "faulty", "42")
        );
        open("/project/b.ts", original);
        assert!(plugin.sidebar_apply(&ctx).is_err());
        assert_eq!(host.editor_text(), original);
        open("/project/a.ts", "let result = potato;");
        assert!(plugin.sidebar_apply(&ctx).is_err());
        assert_eq!(host.editor_text(), "let result = potato;");
        open("/project/a.ts", original);
        plugin.sidebar_preview(&ctx).unwrap();
        host.type_in_editor(" ");
        assert!(plugin.sidebar_apply(&ctx).is_err());
        open("/project/a.ts", original);
        plugin.sidebar_preview(&ctx).unwrap();
        plugin.sidebar_apply(&ctx).unwrap();
        assert_eq!(host.editor_text(), "let result = 42;");
        assert!(plugin.sidebar_apply(&ctx).is_err());
        assert_eq!(host.requests().len(), 3);
    }
}
