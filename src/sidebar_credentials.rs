use super::*;

pub(super) const MESSAGE_PREFIX: &str = "custom-credential:";
const MAX_KEY_BYTES: usize = 4096;

pub(super) fn update(cfg: &Config, payload: &str) -> Result<&'static str, &'static str> {
    let invalid = || tr("Invalid credential action.", "密钥操作无效。");
    // Never surface parser or key-store error details from a secret-bearing event.
    let (action, displayed_base, value): (String, String, Option<String>) =
        serde_json::from_str(payload).map_err(|_| invalid())?;
    let endpoint = backend::CustomKeyEndpoint::for_config(cfg)
        .filter(|endpoint| endpoint.base() == displayed_base)
        .ok_or_else(|| tr(
            "The endpoint or authentication mode changed. Review the current address and try again.",
            "服务地址或鉴权模式已变更。请核对当前地址后重试。",
        ))?;
    let slot = endpoint.slot();
    let (result, notice) = match (action.as_str(), value.as_deref()) {
        ("save", Some(key))
            if !key.is_empty()
                && key.len() <= MAX_KEY_BYTES
                && key.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            (
                host::secret_set(&slot, key),
                tr(
                    "API key saved for this address.",
                    "已为此地址保存 API 密钥。",
                ),
            )
        }
        ("save", _) => {
            return Err(tr(
                "Enter an API key using printable ASCII without spaces (up to 4096 bytes).",
                "请输入不含空格的可打印 ASCII 密钥（最多 4096 字节）。",
            ));
        }
        ("delete", None) => (
            host::secret_delete(&slot),
            tr(
                "API key deleted for this address.",
                "已删除此地址的 API 密钥。",
            ),
        ),
        _ => return Err(invalid()),
    };
    result.map(|()| notice).map_err(|error| match error {
        Error::Denied(_) => tr(
            "Grant Secrets permission in the plugin settings.",
            "请在插件设置中授予密钥权限。",
        ),
        _ => tr(
            "The host could not update the key. Check the plugin permissions and key store.",
            "宿主未能更新密钥，请检查插件权限和密钥存储。",
        ),
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn row(title: &str, value: &str) -> String {
    format!(
        "<div><small>{}</small><span>{}</span></div>",
        escape(title),
        escape(value)
    )
}

fn key_status(stored: bool) -> &'static str {
    if stored {
        tr("Stored", "已保存")
    } else {
        tr("No stored key available", "无可用的已保存密钥")
    }
}

fn custom_key_form(endpoint: &backend::CustomKeyEndpoint, stored: bool) -> String {
    let delete = if stored {
        format!(
            r#"<button id="delete-key" type="button">{}</button>"#,
            tr("Delete key for this address", "删除此地址的密钥")
        )
    } else {
        String::new()
    };
    format!(
        r#"<div id="credential" data-base="{}">
        <label for="credential-key">{}</label>
        <input id="credential-key" type="password" autocomplete="off" spellcheck="false" maxlength="{MAX_KEY_BYTES}">
        <button id="save-key" type="button">{}</button>{delete}</div>
        <script>
        (() => {{
            const base = document.getElementById('credential').dataset.base;
            const input = document.getElementById('credential-key');
            const send = (action, value) => openidea.postMessage('{MESSAGE_PREFIX}' + JSON.stringify([action, base, value]));
            document.getElementById('save-key').addEventListener('click', () => {{
                const value = input.value;
                input.value = '';
                send('save', value);
            }});
            document.getElementById('delete-key')?.addEventListener('click', () => {{
                input.value = '';
                send('delete', null);
            }});
        }})();
        </script>"#,
        escape(endpoint.base()),
        tr("API key", "API 密钥"),
        tr("Save key for this address", "为此地址保存密钥"),
    )
}

pub(super) fn settings_body(cfg: &Config, enabled: &str, related: &str) -> Body {
    let mut html = String::from(
        r#"<style>
        main { display:grid; gap:.8em; overflow-wrap:anywhere }
        div { display:grid; gap:.25em } small { color:var(--openidea-fg-muted) }
        button,input { font:inherit; color:inherit; background:var(--openidea-bg-input); border:1px solid var(--openidea-border); border-radius:4px; padding:.35em .6em }
        button { cursor:pointer; justify-self:start } input { min-width:0 }
        </style><main>"#,
    );
    html.push_str(&row(tr("Backend", "服务类型"), cfg.backend.label()));
    html.push_str(&format!(
        r#"<button type="button" onclick="openidea.postMessage('open-settings')">{}</button>"#,
        tr("Change backend", "更改服务类型")
    ));
    html.push_str(&row(tr("Model", "模型"), &cfg.model));
    let custom = backend::CustomKeyEndpoint::for_config(cfg);
    html.push_str(&row(
        tr("Endpoint", "服务地址"),
        custom
            .as_ref()
            .map_or(&cfg.endpoint, |endpoint| endpoint.base()),
    ));
    match cfg.backend {
        Backend::Custom => {
            let label = tr("Custom endpoint API key", "自定义服务 API 密钥");
            if let Some(endpoint) = custom {
                let stored = host::secret_is_set(&endpoint.slot());
                html.push_str(&row(label, key_status(stored)));
                html.push_str(&custom_key_form(&endpoint, stored));
            } else if cfg.custom_no_key {
                html.push_str(&row(label, tr("No key mode", "无密钥模式")));
            } else {
                html.push_str(&row(
                    label,
                    tr(
                        "Set a valid HTTPS endpoint to enter a key.",
                        "请先设置有效的 HTTPS 服务地址，再输入密钥。",
                    ),
                ));
            }
        }
        Backend::OpenAi => {
            let label = tr("OpenAI API key", "OpenAI API 密钥");
            if backend::is_openai(&cfg.endpoint) {
                html.push_str(&row(label, key_status(host::secret_is_set("api-key"))));
                html.push_str(&format!(
                    r#"<button type="button" onclick="openidea.postMessage('open-settings')">{}</button>"#,
                    tr("Manage API key", "管理密钥"),
                ));
            } else {
                html.push_str(&row(
                    label,
                    tr(
                        "Set the endpoint to https://api.openai.com to enter an OpenAI key.",
                        "请先将服务地址设为 https://api.openai.com，再输入 OpenAI 密钥。",
                    ),
                ));
            }
        }
        Backend::Ollama => {}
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
