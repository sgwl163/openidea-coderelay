use serde_json::Value;

use crate::tr;

pub(crate) const STATUS_FIELD: &str = "openidea.inlineCompletion.status";
pub(crate) const REQUEST_SETTING: &str = "openidea.inlineCompletion.request";

#[derive(PartialEq, Eq)]
pub(crate) struct RequestKey {
    window: String,
    request: u64,
}

impl RequestKey {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        Self::from_value(&serde_json::from_str(raw).ok()?)
    }

    fn from_value(value: &Value) -> Option<Self> {
        let window = value.get("window")?.as_str()?;
        if window.is_empty() {
            return None;
        }
        Some(Self {
            window: window.to_owned(),
            request: value.get("request")?.as_u64()?,
        })
    }
}

pub(crate) struct EditorDiagnostic {
    pub(crate) key: RequestKey,
    trigger: &'static str,
    phase: &'static str,
    wait_ms: Option<u64>,
}

impl EditorDiagnostic {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let envelope: Value = serde_json::from_str(raw).ok()?;
        let value = envelope.get("inlineCompletion")?;
        let trigger = match value.get("trigger")?.as_str()? {
            "enter" => "Enter",
            "edit" => tr("Editing", "编辑"),
            "manual" => tr("Manual command", "手动触发"),
            _ => return None,
        };
        let phase = match value.get("phase")?.as_str()? {
            "queued" => tr("Waiting for typing to pause", "等待输入停顿"),
            "requesting" => tr("Request in progress", "正在请求"),
            "shown" => tr("Suggestion displayed", "已显示灰字"),
            "empty" => tr("Editor received no suggestion", "编辑器未收到建议"),
            "inapplicable" => tr(
                "Suggestion does not fit this position",
                "建议不适用于当前位置",
            ),
            "disabled" => tr(
                "Inline completion is disabled in the editor",
                "编辑器已关闭行内补全",
            ),
            "noDocument" => tr("No active document", "没有活动文档"),
            "noBackend" => tr("Editor service unavailable", "编辑器服务不可用"),
            "selection" => tr("Text is selected", "当前选中了文本"),
            "readOnly" => tr("Document is read-only", "文档为只读"),
            "backoff" => tr("Editor is waiting before retrying", "编辑器正在等待重试"),
            "notFocused" => tr("Editor lost focus", "编辑器已失去焦点"),
            "completionActive" => tr("The completion menu is open", "已有补全菜单打开"),
            "existingGhost" => tr("An inline suggestion is already visible", "已有灰字建议"),
            "cancelled" => tr("Editor cancelled the request", "编辑器已取消请求"),
            "stale" => tr("The document or caret changed", "文档或光标已变化"),
            "unavailable" => tr("No inline provider available", "没有可用的行内补全提供方"),
            "error" => tr("Editor request failed", "编辑器请求失败"),
            _ => return None,
        };
        Some(Self {
            key: RequestKey::from_value(value)?,
            trigger,
            phase,
            wait_ms: value.get("waitMs").and_then(Value::as_u64),
        })
    }

    pub(crate) fn label(&self) -> String {
        let Self {
            trigger,
            phase,
            wait_ms,
            ..
        } = self;
        match wait_ms {
            Some(ms) => tr_format!(
                "Editor: {trigger} → {phase} (wait: {ms} ms)",
                "编辑器：{trigger} → {phase}（等待 {ms} 毫秒）"
            ),
            None => tr_format!("Editor: {trigger} → {phase}", "编辑器：{trigger} → {phase}"),
        }
    }
}
