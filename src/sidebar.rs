use openidea_plugin::views::{Body, Button, Field, FieldValue, View, ViewEvent, Viewport, Views};
use openidea_plugin::{Error, Invocation, Plugin, host};

use crate::{
    AiCompletion, backend,
    config::{Backend, Config},
    tr,
};

#[path = "sidebar_credentials.rs"]
mod credentials;

#[derive(Default)]
pub(crate) struct SidebarState {
    question: String,
    displayed_reference: Option<String>,
    ask_notice: Option<String>,
    preview_notice: Option<String>,
    settings_notice: Option<String>,
    show_completion_sources: bool,
}

fn label(key: &str, title: &str, text: &str) -> Field {
    Field::new(key, title, FieldValue::label(text))
}

fn readonly(key: &str, title: &str, text: &str) -> Field {
    Field::new(key, title, FieldValue::readonly_text(text, true))
}

fn button(id: &str, english: &str, chinese: &str) -> Button {
    Button::new(id, tr(english, chinese))
}

fn with_notice(mut view: View, notice: &Option<String>) -> View {
    view.status.clone_from(notice);
    view
}

fn editor_reference(ctx: &Invocation) -> String {
    let Some(editor) = ctx.editor() else {
        return tr("No active file", "无活动文件").into();
    };
    let path = editor.path();
    let Some(r) = editor.selections().ok().and_then(|s| s.first().copied()) else {
        return path;
    };
    let line = u64::from(r.start.line) + 1;
    if r.start == r.end {
        return format!("{path}:{line}");
    }
    format!(
        "{path}:{line}:{}–{}:{}",
        u64::from(r.start.character) + 1,
        u64::from(r.end.line) + 1,
        u64::from(r.end.character) + 1
    )
}

impl AiCompletion {
    fn ask_view(&mut self, ctx: &Invocation) -> View {
        let reference = editor_reference(ctx);
        self.sidebar.displayed_reference = Some(reference.clone());
        let mut fields = vec![
            label(
                "source",
                tr(
                    "Editor context at send time (selection or current line)",
                    "发送时的编辑器上下文（选区或当前行）",
                ),
                &reference,
            ),
            Field::new(
                "question",
                tr("Question", "问题"),
                FieldValue::Multiline(self.sidebar.question.clone()),
            ),
        ];
        for (index, turn) in self.sidebar_actions.turns.iter().enumerate().rev() {
            fields.push(readonly(
                &format!("question-{index}"),
                tr("You", "你的问题"),
                &turn.question,
            ));
            if let Some(reference) = &turn.reference {
                fields.push(label(
                    &format!("source-{index}"),
                    tr("Source sent", "已发送的引用"),
                    reference,
                ));
            }
            fields.push(readonly(
                &format!("answer-{index}"),
                tr("Answer", "回答"),
                &turn.answer,
            ));
        }
        with_notice(
            View::new(Body::Form(fields))
                .button(button("send", "Send", "发送"))
                .button(button("clear", "Clear conversation", "清空对话")),
            &self.sidebar.ask_notice,
        )
    }

    fn preview_view(&self, ctx: &Invocation) -> View {
        let preview = self.sidebar_actions.preview.as_ref();
        let mut fields = Vec::new();
        if let Some(preview) = preview {
            fields.push(label(
                "path",
                tr("File to change", "待修改文件"),
                &preview.path,
            ));
            for (index, change) in preview.changes.iter().enumerate() {
                let line = change.line;
                fields.push(readonly(
                    &format!("before-{index}"),
                    &tr_format!("Line {line} · Before", "第 {line} 行 · 修改前"),
                    &change.before,
                ));
                fields.push(readonly(
                    &format!("after-{index}"),
                    &tr_format!("Line {line} · After", "第 {line} 行 · 修改后"),
                    &change.after,
                ));
            }
        } else {
            fields.push(label(
                "source",
                tr("Selection or current line", "选区或当前行"),
                &editor_reference(ctx),
            ));
            fields.push(label(
                "review",
                tr("Fix preview", "修复预览"),
                tr(
                    "Generate a fix to review the changes before applying them.",
                    "生成修复后，可逐项对照修改，再决定是否应用。",
                ),
            ));
        }
        with_notice(
            View::new(Body::Form(fields))
                .button(button("generate", "Generate fix", "生成修复"))
                .button(button("next-edit", "Suggest next edit", "下一处修改建议"))
                .button(button("jump", "Go to change", "跳转到此处").enabled(preview.is_some()))
                .button(button("apply", "Apply changes", "应用修改").enabled(preview.is_some()))
                .button(button("discard", "Discard", "放弃修改").enabled(preview.is_some())),
            &self.sidebar.preview_notice,
        )
    }

    fn settings_view(&mut self) -> View {
        let cfg = self.config();
        let enabled = if cfg.enabled {
            tr("Enabled", "已启用")
        } else {
            tr("Disabled", "已停用")
        };
        let related_state = if cfg.related_tabs && cfg.related_files > 0 && cfg.related_chars > 0 {
            tr("Enabled", "已启用")
        } else {
            tr("Disabled", "已停用")
        };
        let related = tr_format!(
            "{related_state} · file limit {} · total character limit {}",
            "{related_state} · 文件数上限 {} · 总字符数上限 {}",
            cfg.related_files,
            cfg.related_chars,
        );
        let view = View::new(credentials::settings_body(&cfg, enabled, &related))
            .button(button(
                "inline-settings",
                "Inline completion settings",
                "行内补全设置",
            ))
            .button(button(
                "completion-sources",
                "Completion sources",
                "补全来源",
            ))
            .button(button("open-settings", "Open settings", "打开设置").icon("settings"))
            .button(button("select-model", "Switch model", "切换模型"))
            .button(button("test", "Test connection", "测试连接").icon("run"))
            .button(if cfg.enabled {
                button("toggle", "Disable", "停用")
            } else {
                button("toggle", "Enable", "启用")
            })
            .button(button(
                "status-with-inline-diagnostics",
                "Show status",
                "查看状态",
            ));
        with_notice(view, &self.sidebar.settings_notice)
    }

    fn sidebar_settings_action(
        &mut self,
        id: &str,
        ctx: &Invocation,
    ) -> Result<Option<String>, Error> {
        match id {
            "completion-sources" | "hide-sources" => Ok(None),
            "clear-recent-sources" => self.run_command(id, ctx, None),
            "inline-settings" => host::execute_command(
                "file.settings",
                Some(r#""editor.general.inlineCompletion""#),
            )
            .map_err(|_| {
                Error::Failed(
                    tr(
                        "Open Settings → Editor → General → Inline Completion.",
                        "请打开「设置 → 编辑器 → 常规 → 行内补全」。",
                    )
                    .into(),
                )
            }),
            "open-settings" => host::execute_command(
                "file.settings",
                Some(r#""plugins.localdev-relay-completion""#),
            )
            .map_err(|error| {
                Error::Failed(tr_format!(
                    "Open Settings → Plugins → OpenIDEA CodeRelay manually. {error}",
                    "请手动打开「设置 → 插件 → OpenIDEA CodeRelay」。{error}"
                ))
            }),
            "status-with-inline-diagnostics" => self.run_command("status", ctx, None),
            "select-model" | "test" | "toggle" | "setup" | "status" => {
                self.run_command(id, ctx, None)
            }
            _ => Ok(None),
        }
    }
}

impl Views for AiCompletion {
    fn render(&mut self, view: &str, _: Option<Viewport>, ctx: &Invocation) -> Result<View, Error> {
        match view {
            "ask" => Ok(self.ask_view(ctx)),
            "preview" => Ok(self.preview_view(ctx)),
            "settings" => {
                let mut view = self.settings_view();
                if self.sidebar.show_completion_sources {
                    view.status = self.run_command("recent-sources", ctx, None)?;
                    view.toolbar.push(button(
                        "clear-recent-sources",
                        "Clear source filenames",
                        "清除来源文件名",
                    ));
                    view.toolbar
                        .push(button("hide-sources", "Hide sources", "收起来源"));
                }
                Ok(view)
            }
            _ => Err(Error::NotFound(view.into())),
        }
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        match (view, event) {
            ("ask", ViewEvent::Field(key, value)) if key == "question" => {
                self.sidebar.question = value;
                self.sidebar.ask_notice = None;
            }
            ("ask", ViewEvent::Button(id)) if id == "send" => {
                let question = self.sidebar.question.trim().to_owned();
                if question.is_empty() {
                    self.sidebar.ask_notice =
                        Some(tr("Enter a question first.", "请先输入问题。").into());
                } else if self
                    .sidebar
                    .displayed_reference
                    .as_ref()
                    .is_some_and(|shown| shown != &editor_reference(ctx))
                {
                    self.sidebar.ask_notice = Some(
                        tr(
                            "The editor context changed. Review the source above and send again.",
                            "编辑器上下文已变化。请核对上方引用后重新发送。",
                        )
                        .into(),
                    );
                } else {
                    match self.sidebar_ask(ctx, &question) {
                        Ok(()) => {
                            self.sidebar.question.clear();
                            self.sidebar.ask_notice = None;
                        }
                        Err(error) => self.sidebar.ask_notice = Some(error.to_string()),
                    }
                }
            }
            ("ask", ViewEvent::Button(id)) if id == "clear" => {
                self.sidebar_actions.turns.clear();
                self.sidebar.question.clear();
                self.sidebar.ask_notice = None;
            }
            ("preview", ViewEvent::Button(id)) if id == "next-edit" => {
                self.sidebar.preview_notice = match self.sidebar_next_edit(ctx) {
                    Ok(true) => None,
                    Ok(false) => {
                        Some(tr("No follow-up edit found.", "没有找到需要跟进的修改。").into())
                    }
                    Err(error) => Some(error.to_string()),
                };
            }
            ("preview", ViewEvent::Button(id)) if id == "jump" => {
                if let Some(preview) = &self.sidebar_actions.preview {
                    self.sidebar.preview_notice =
                        host::open_editor(&preview.path, Some(preview.target_range()))
                            .err()
                            .map(|e| e.to_string());
                }
            }
            ("preview", ViewEvent::Button(id)) if id == "generate" => {
                self.sidebar_actions.preview = None;
                self.sidebar.preview_notice =
                    self.sidebar_preview(ctx).err().map(|e| e.to_string());
            }
            ("preview", ViewEvent::Button(id))
                if id == "apply" && self.sidebar_actions.preview.is_some() =>
            {
                self.sidebar.preview_notice = Some(match self.sidebar_apply(ctx) {
                    Ok(()) => tr("Changes applied.", "已应用修改。").into(),
                    Err(error) => error.to_string(),
                });
            }
            ("preview", ViewEvent::Button(id)) if id == "discard" => {
                self.sidebar_actions.preview = None;
                self.sidebar.preview_notice = None;
            }
            ("settings", ViewEvent::Message(message)) if message == "open-settings" => {
                self.sidebar.show_completion_sources = false;
                self.sidebar.settings_notice = self
                    .sidebar_settings_action("open-settings", ctx)
                    .unwrap_or_else(|err| Some(err.to_string()));
            }
            ("settings", ViewEvent::Message(message)) => {
                let Some(payload) = message.strip_prefix(credentials::MESSAGE_PREFIX) else {
                    return Ok(());
                };
                self.sidebar.show_completion_sources = false;
                let cfg = Config::load();
                self.sidebar.settings_notice = Some(match credentials::update(&cfg, payload) {
                    Ok(notice) => {
                        self.invalidate();
                        self.refresh_status_with(&cfg);
                        notice.into()
                    }
                    Err(notice) => {
                        self.cfg = None;
                        notice.into()
                    }
                });
            }
            ("settings", ViewEvent::Field(key, payload))
                if key == crate::inline_diagnostic::STATUS_FIELD =>
            {
                self.sidebar.show_completion_sources = false;
                self.sidebar.settings_notice = self
                    .run_command("status", ctx, Some(&payload))
                    .unwrap_or_else(|error| Some(error.to_string()));
            }
            ("settings", ViewEvent::Button(id)) => {
                self.sidebar.show_completion_sources = id == "completion-sources";
                self.sidebar.settings_notice = match self.sidebar_settings_action(&id, ctx) {
                    Ok(message) => message,
                    Err(error) => Some(error.to_string()),
                };
            }
            ("ask" | "preview" | "settings", _) => return Ok(()),
            _ => return Err(Error::NotFound(view.into())),
        }
        host::refresh_view(view);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn drafts_survive_tab_changes_and_a_changed_source_requires_review() {
        let host = MockHost::install().with_capabilities(&["editor.read", "storage"]);
        let caret = [(0, 1, 0, 1)];
        host.open_editor("/project/a.rs", "rust", "one", &caret);
        let mut plugin = AiCompletion::default();
        plugin.render("ask", None, &host.invocation()).unwrap();
        let question = ViewEvent::Field("question".into(), "Explain this".into());
        plugin.handle("ask", question, &host.invocation()).unwrap();
        host.set_locale("zh-CN");
        let preview = plugin.render("preview", None, &host.invocation()).unwrap();
        assert_eq!(preview.toolbar[0].label, "生成修复");
        assert!(
            !preview
                .toolbar
                .iter()
                .find(|b| b.id == "apply")
                .unwrap()
                .enabled
        );
        let ask = plugin.render("ask", None, &host.invocation()).unwrap();
        assert!(
            matches!(ask.body, Body::Form(fields) if fields.iter().any(|f| f.value == FieldValue::Multiline("Explain this".into())))
        );
        host.open_editor("/project/b.rs", "rust", "two", &caret);
        plugin
            .handle("ask", ViewEvent::Button("send".into()), &host.invocation())
            .unwrap();
        let ask = plugin.render("ask", None, &host.invocation()).unwrap();
        assert!(ask.status.unwrap().contains("重新发送"));
        assert_eq!(plugin.sidebar.question, "Explain this");
        assert!(host.requests().is_empty());
    }

    #[test]
    fn settings_show_effective_related_tab_limits() {
        let host = MockHost::install().with_capabilities(&["storage"]);
        for (enabled, files, chars, summary) in [
            (
                true,
                20,
                300,
                "Enabled · file limit 8 · total character limit 300",
            ),
            (
                false,
                2,
                300,
                "Disabled · file limit 2 · total character limit 300",
            ),
            (
                true,
                0,
                300,
                "Disabled · file limit 0 · total character limit 300",
            ),
            (
                true,
                2,
                0,
                "Disabled · file limit 2 · total character limit 0",
            ),
        ] {
            host.set_setting("relatedTabs", &enabled.to_string());
            host.set_setting("relatedFiles", &files.to_string());
            host.set_setting("relatedChars", &chars.to_string());
            let view = AiCompletion::default().settings_view();
            assert!(matches!(view.body, Body::Html(html) if html.contains(summary)));
        }
    }

    fn settings_html(plugin: &mut AiCompletion) -> String {
        match plugin.settings_view().body {
            Body::Html(html) => html,
            _ => panic!("expected sandboxed settings"),
        }
    }

    #[test]
    fn sidebar_saves_and_deletes_only_the_displayed_current_endpoint_key() {
        let host = MockHost::install().with_capabilities(&["secrets", "storage"]);
        let mut plugin = AiCompletion::default();
        assert!(!settings_html(&mut plugin).contains("credential-key"));
        host.set_setting("backend", r#""openai""#);
        plugin.invalidate();
        assert!(settings_html(&mut plugin).contains("Manage API key"));
        host.set_setting("backend", r#""custom""#);
        let a = "https://relay.test/gateway-a";
        let b = "https://relay.test/gateway-b";
        let select = |url: &str| {
            host.set_setting("endpoint", &serde_json::json!(url).to_string());
            backend::CustomKeyEndpoint::for_config(&Config::load())
                .unwrap()
                .slot()
        };
        let slot_a = select(a);
        let slot_b = select(b);
        host.declare_secret(&slot_a);
        host.declare_secret(&slot_b);
        select(a);
        plugin.invalidate();
        let html = settings_html(&mut plugin);
        assert!(html.contains(a) && html.contains("No stored key available"));
        assert!(html.contains(r#"type="password""#));
        let send = |plugin: &mut AiCompletion, action: &str, base: &str, key: Option<&str>| {
            let packet = serde_json::json!([action, base, key]);
            let event = ViewEvent::Message(format!("{}{packet}", credentials::MESSAGE_PREFIX));
            plugin
                .handle("settings", event, &host.invocation())
                .unwrap();
        };
        select(b); // No settings event yet: the form and cached config still show A.
        send(&mut plugin, "save", a, Some("stale-fixture"));
        assert!(
            plugin
                .sidebar
                .settings_notice
                .as_deref()
                .unwrap()
                .contains("changed")
        );
        assert!(!host::secret_is_set(&slot_a) && !host::secret_is_set(&slot_b));
        assert!(settings_html(&mut plugin).contains(b));
        send(&mut plugin, "save", b, Some("new-fixture"));
        assert!(host::secret_is_set(&slot_b) && !host::secret_is_set(&slot_a));
        let html = settings_html(&mut plugin);
        assert!(html.contains("Stored") && html.contains("Delete key for this address"));
        assert!(!html.contains("new-fixture"));
        assert!(
            host.logs()
                .iter()
                .all(|(_, entry)| !entry.contains("fixture"))
        );
        select(a);
        send(&mut plugin, "delete", b, None);
        assert!(host::secret_is_set(&slot_b));
        select(b);
        send(&mut plugin, "delete", b, None);
        assert!(!host::secret_is_set(&slot_b));
        assert!(host.requests().is_empty());
    }

    #[test]
    fn denied_secret_writes_do_not_echo_the_key() {
        let host = MockHost::install().with_capabilities(&[]);
        host.set_setting("backend", r#""custom""#);
        host.set_setting("endpoint", r#""https://relay.test""#);
        let cfg = Config::load();
        host.declare_secret(&backend::CustomKeyEndpoint::for_config(&cfg).unwrap().slot());
        let result = credentials::update(&cfg, r#"["save","https://relay.test","denied-fixture"]"#);
        assert_eq!(
            result,
            Err("Grant Secrets permission in the plugin settings.")
        );
        assert!(host.logs().is_empty());
    }

    #[test]
    fn inline_settings_button_opens_the_native_page() {
        let host = MockHost::install().with_capabilities(&["ide.commands"]);
        host.on_command("file.settings", |arg| {
            assert_eq!(arg, Some(r#""editor.general.inlineCompletion""#));
            Ok(None)
        });
        let mut plugin = AiCompletion::default();
        plugin
            .handle(
                "settings",
                ViewEvent::Button("inline-settings".into()),
                &host.invocation(),
            )
            .unwrap();
        assert!(plugin.sidebar.settings_notice.is_none());
    }

    #[test]
    fn settings_button_opens_the_plugin_page_or_gives_its_manual_path() {
        let mut plugin = AiCompletion::default();
        let click = || ViewEvent::Button("open-settings".into());
        let host = MockHost::install();
        plugin
            .handle("settings", click(), &host.invocation())
            .unwrap();
        assert!(
            plugin
                .sidebar
                .settings_notice
                .as_deref()
                .unwrap()
                .contains("Settings → Plugins → OpenIDEA CodeRelay")
        );
        let host = host.with_capabilities(&["ide.commands"]);
        host.on_command("file.settings", |arg| {
            assert_eq!(arg, Some(r#""plugins.localdev-relay-completion""#));
            Ok(None)
        });
        plugin
            .handle("settings", click(), &host.invocation())
            .unwrap();
        assert!(plugin.sidebar.settings_notice.is_none());
    }
}
