use super::*;

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn credential_slot(cfg: &Config) -> Option<&'static str> {
    match cfg.backend {
        Backend::OpenAi if backend::is_openai(&cfg.endpoint) => Some("api-key"),
        Backend::Custom if backend::custom_key_endpoint(cfg).is_ok() => Some("custom-api-key"),
        _ => None,
    }
}

pub(super) fn settings_body(cfg: &Config, enabled: &str, related: &str) -> Body {
    let mut html = String::from(
        r#"<style>
        main { display:grid; gap:.8em; overflow-wrap:anywhere }
        div { display:grid; gap:.25em } small { color:var(--openidea-fg-muted) }
        button { font:inherit; color:inherit; background:var(--openidea-bg-input); border:1px solid var(--openidea-border); border-radius:4px; padding:.35em .6em }
        button { cursor:pointer; justify-self:start }
        </style><main>"#,
    );
    let row = |title: &str, value: &str| {
        format!(
            "<div><small>{}</small><span>{}</span></div>",
            escape(title),
            escape(value)
        )
    };
    html.push_str(&row(tr("Backend", "服务类型"), cfg.backend.label()));
    html.push_str(&format!(
        r#"<button type="button" onclick="openidea.postMessage('open-settings')">{}</button>"#,
        tr("Change backend", "更改服务类型")
    ));
    html.push_str(&row(tr("Model", "模型"), &cfg.model));
    html.push_str(&row(tr("Endpoint", "服务地址"), &cfg.endpoint));
    if let Some(slot) = credential_slot(cfg) {
        let label = match cfg.backend {
            Backend::OpenAi => tr("OpenAI API key", "OpenAI API 密钥"),
            _ => tr("Custom endpoint API key", "自定义服务 API 密钥"),
        };
        let status = if host::secret_is_set(slot) {
            tr("Stored", "已保存")
        } else {
            tr("No stored key available", "无可用的已保存密钥")
        };
        html.push_str(&row(label, status));
        html.push_str(&format!(
            r#"<button type="button" onclick="openidea.postMessage('open-settings')">{}</button>"#,
            tr("Manage API key", "管理密钥")
        ));
    } else if cfg.backend != Backend::Ollama {
        html.push_str(&row(
            tr("API key", "API 密钥"),
            if cfg.backend == Backend::Custom {
                tr(
                    "Set a valid HTTPS endpoint to enter a key.",
                    "请先设置有效的 HTTPS 服务地址，再输入密钥。",
                )
            } else {
                tr(
                    "Set the endpoint to https://api.openai.com to enter an OpenAI key.",
                    "请先将服务地址设为 https://api.openai.com，再输入 OpenAI 密钥。",
                )
            },
        ));
    }
    for (title, value) in [
        (tr("Inline completion", "行内补全"), enabled),
        (tr("Related tab context", "相关标签页上下文"), related),
    ] {
        html.push_str(&row(title, value));
    }
    html.push_str("</main>");
    Body::Html(html)
}
