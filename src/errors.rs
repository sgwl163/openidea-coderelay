//! Turns transport and HTTP failures into one actionable sentence.

use openidea_plugin::{Error, HttpResponse};
use serde_json::Value;

use crate::config::{Backend, Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Denied,
    Offline,
    ModelMissing,
    Auth,
    RateLimit,
    Timeout,
    Context,
    Http,
    BadResponse,
    Other,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub kind: FailureKind,
    pub message: String,
}

impl Failure {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            kind: FailureKind::Other,
            message: message.into(),
        }
    }

    pub fn bad_response(message: impl Into<String>) -> Self {
        Self {
            kind: FailureKind::BadResponse,
            message: message.into(),
        }
    }

    pub fn server(error: &Value) -> Self {
        let message = server_message(error);
        let lower = message.to_ascii_lowercase();
        let kind = if lower.contains("model")
            && (lower.contains("not found") || lower.contains("does not exist"))
        {
            FailureKind::ModelMissing
        } else {
            FailureKind::Other
        };
        Self { kind, message }
    }

    pub fn from_response(response: &HttpResponse, _cfg: &Config) -> Self {
        let body = response.text();
        let detail = server_message_from_body(&body);
        let lower = detail.to_ascii_lowercase();
        let kind = match response.status {
            400 if lower.contains("context")
                || lower.contains("too many tokens")
                || lower.contains("maximum context") =>
            {
                FailureKind::Context
            }
            401 | 403 => FailureKind::Auth,
            404 => FailureKind::ModelMissing,
            408 | 504 => FailureKind::Timeout,
            413 => FailureKind::Context,
            429 => {
                let code = serde_json::from_str::<Value>(&body).ok().and_then(|value| {
                    ["code", "type"].into_iter().find_map(|key| {
                        let code = value["error"][key].as_str()?;
                        match code {
                            "insufficient_quota" | "rate_limit_exceeded" => Some(code.to_owned()),
                            _ => None,
                        }
                    })
                });
                return Self {
                    kind: FailureKind::RateLimit,
                    message: code.unwrap_or_default(),
                };
            }
            500..=599 => FailureKind::Http,
            _ => FailureKind::Http,
        };
        Self {
            kind,
            message: format!("HTTP {}: {}", response.status, detail),
        }
    }

    /// `None` for a request the user superseded by typing on.
    pub fn from_error(error: Error, _cfg: &Config) -> Option<Self> {
        let (kind, message) = match error {
            Error::Cancelled => return None,
            Error::Denied(capability) => (
                FailureKind::Denied,
                format!("{capability} is not granted to this plugin"),
            ),
            Error::Stale => (
                FailureKind::Other,
                "the document changed in the meantime".into(),
            ),
            Error::NotFound(message) => (FailureKind::Other, message),
            Error::Invalid(message) => (FailureKind::Other, message),
            Error::Failed(message) => (classify(&message), message),
        };
        Some(Self { kind, message })
    }

    pub fn hint(&self, cfg: &Config) -> String {
        let host = cfg.host();
        if self.kind == FailureKind::Auth
            && cfg.backend == Backend::OpenAi
            && !crate::backend::is_openai(&cfg.endpoint)
        {
            return tr_format!(
                "{host} rejected the request. OpenAI mode sends no API key to this host. Choose custom in CodeRelay settings, apply, then save a key for this HTTPS address in CodeRelay sidebar → Settings.",
                "{host} 拒绝了请求。OpenAI 模式不会向该地址发送密钥。请在 CodeRelay 设置中将服务类型改为 custom 并应用，然后到 CodeRelay 侧栏 → 设置为该 HTTPS 地址保存密钥。"
            );
        }
        if crate::zh() {
            return match self.kind {
                FailureKind::Denied => format!(
                    "尚未授权访问 {host}。请在 OpenIDEA CodeRelay 设置中应用服务地址并授权域名。"
                ),
                FailureKind::Offline => match cfg.backend {
                    Backend::Ollama => format!(
                        "无法连接 {}，请检查 Ollama 是否已启动，可运行 `ollama serve`。",
                        cfg.endpoint
                    ),
                    _ => format!("无法连接 {}，请检查服务地址和网络。", cfg.endpoint),
                },
                FailureKind::ModelMissing => match cfg.backend {
                    Backend::Ollama => format!(
                        "{host} 上找不到模型 {}，请运行 `ollama pull {}`。",
                        cfg.model, cfg.model
                    ),
                    _ => format!(
                        "{host} 返回找不到模型或接口，请检查模型 ID {} 和接口类型。",
                        cfg.model
                    ),
                },
                FailureKind::Auth => {
                    "鉴权失败，请检查 OpenIDEA CodeRelay 的 API 密钥和服务权限。".into()
                }
                FailureKind::RateLimit if self.message == "insufficient_quota" => {
                    "服务返回 HTTP 429（insufficient_quota）。请检查中转站的余额或账号额度。".into()
                }
                FailureKind::RateLimit if self.message == "rate_limit_exceeded" => {
                    "服务返回 HTTP 429（rate_limit_exceeded）。请检查中转站的请求速率和并发限制。"
                        .into()
                }
                FailureKind::RateLimit => {
                    "服务返回 HTTP 429。请检查请求频率和账号额度，稍后重试。".into()
                }
                FailureKind::Timeout => format!(
                    "请求超时（插件设置上限 {} 毫秒）。请尝试响应更快的模型，或减少最大生成 Token 数。",
                    cfg.timeout_ms
                ),
                FailureKind::Context => {
                    "上下文太长，请减少光标前后上下文长度或最大生成 Token 数。".into()
                }
                FailureKind::Http => format!("{host} 的请求失败。服务返回：{}", self.message),
                FailureKind::BadResponse => {
                    format!("{host} 返回了无法识别的响应：{}", self.message)
                }
                FailureKind::Other => self.message.clone(),
            };
        }
        match self.kind {
            FailureKind::Denied => format!(
                "Network access to {host} is not granted. Open Settings › Plugins › OpenIDEA CodeRelay, apply the endpoint and approve the host."
            ),
            FailureKind::Offline => match cfg.backend {
                Backend::Ollama => format!(
                    "Cannot reach {}. Is Ollama running? Start it with `ollama serve`.",
                    cfg.endpoint
                ),
                _ => format!(
                    "Cannot reach {}. Check the endpoint and your network.",
                    cfg.endpoint
                ),
            },
            FailureKind::ModelMissing => match cfg.backend {
                Backend::Ollama => format!(
                    "Model `{}` was not found at {host}. Run `ollama pull {}`.",
                    cfg.model, cfg.model
                ),
                _ => format!(
                    "Model `{}` was not found at {host}. Check the model name.",
                    cfg.model
                ),
            },
            FailureKind::Auth => {
                "Authentication failed. Check the API key in Settings › Plugins › OpenIDEA CodeRelay."
                    .into()
            }
            FailureKind::RateLimit if self.message == "insufficient_quota" => {
                "The service returned HTTP 429 (insufficient_quota). Check your balance or account quota.".into()
            }
            FailureKind::RateLimit if self.message == "rate_limit_exceeded" => {
                "The service returned HTTP 429 (rate_limit_exceeded). Check request rate and concurrency limits.".into()
            }
            FailureKind::RateLimit => {
                "The service returned HTTP 429. Check the request rate and account quota, then try again.".into()
            }
            FailureKind::Timeout => format!(
                "Request timed out (configured limit: {} ms). Try a faster model or a lower maximum token count.",
                cfg.timeout_ms
            ),
            FailureKind::Context => "The context is too long for this model. Reduce Prefix context (chars), Suffix context (chars) or Max tokens in Settings › Plugins › OpenIDEA CodeRelay.".into(),
            FailureKind::Http => format!("HTTP error from {host}: {}", self.message),
            FailureKind::BadResponse => {
                format!("Unexpected response from {host}: {}", self.message)
            }
            FailureKind::Other => self.message.clone(),
        }
    }
}

fn classify(message: &str) -> FailureKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        FailureKind::Timeout
    } else if lower.contains("connection refused")
        || lower.contains("failed to connect")
        || lower.contains("unreachable")
        || lower.contains("dns")
        || lower.contains("network error")
    {
        FailureKind::Offline
    } else {
        FailureKind::Other
    }
}

fn server_message_from_body(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        for key in ["error", "message"] {
            if let Some(value) = value.get(key) {
                return server_message(value);
            }
        }
    }
    head(body, 300).trim().to_owned()
}

fn server_message(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    if let Some(text) = value.get("message").and_then(Value::as_str) {
        return text.to_owned();
    }
    if let Some(text) = value.get("error").and_then(Value::as_str) {
        return text.to_owned();
    }
    value.to_string()
}

fn head(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn cfg() -> Config {
        Config {
            endpoint: "http://localhost:11434".into(),
            model: "qwen2.5-coder:1.5b".into(),
            ..Config::default()
        }
    }

    #[test]
    fn rate_limit_hints_distinguish_quota_from_request_rate() {
        let _host = openidea_plugin::mock::MockHost::install();
        for code in ["insufficient_quota", "rate_limit_exceeded"] {
            let response = HttpResponse {
                status: 429,
                headers: vec![],
                body: serde_json::json!({"error": {"code": code, "message": "raw detail"}})
                    .to_string()
                    .into_bytes(),
            };
            let failure = Failure::from_response(&response, &cfg());
            assert_eq!(failure.kind, FailureKind::RateLimit);
            assert!(failure.hint(&cfg()).contains(code));
            assert!(!failure.hint(&cfg()).contains("raw detail"));
        }
    }

    #[test]
    fn explains_missing_models_and_auth() {
        let host = openidea_plugin::mock::MockHost::install();
        host.set_locale("en-US");
        let missing = Failure::from_response(
            &HttpResponse {
                status: 404,
                headers: vec![],
                body: br#"{"error":"model 'nope' not found"}"#.to_vec(),
            },
            &cfg(),
        );
        assert_eq!(missing.kind, FailureKind::ModelMissing);
        assert!(
            missing
                .hint(&cfg())
                .contains("ollama pull qwen2.5-coder:1.5b")
        );

        let auth = Failure::from_response(
            &HttpResponse {
                status: 401,
                headers: vec![],
                body: b"{}".to_vec(),
            },
            &cfg(),
        );
        assert_eq!(auth.kind, FailureKind::Auth);
        assert!(auth.hint(&cfg()).contains("API key"));

        let context = Failure::from_response(
            &HttpResponse {
                status: 400,
                headers: vec![],
                body: br#"{"error":"maximum context length exceeded"}"#.to_vec(),
            },
            &cfg(),
        );
        assert_eq!(context.kind, FailureKind::Context);
        assert!(context.hint(&cfg()).contains("Prefix context"));

        let model = Failure::server(&serde_json::json!({"message": "model 'x' not found"}));
        assert_eq!(model.kind, FailureKind::ModelMissing);
    }

    #[test]
    fn classifies_transport_errors() {
        let host = openidea_plugin::mock::MockHost::install();
        host.set_locale("en-US");
        let timeout =
            Failure::from_error(Error::Failed("request timed out".into()), &cfg()).unwrap();
        assert_eq!(timeout.kind, FailureKind::Timeout);
        let offline =
            Failure::from_error(Error::Failed("connection refused".into()), &cfg()).unwrap();
        assert_eq!(offline.kind, FailureKind::Offline);
        assert!(Failure::from_error(Error::Cancelled, &cfg()).is_none());
        let denied = Failure::from_error(Error::Denied("net:localhost".into()), &cfg()).unwrap();
        assert_eq!(denied.kind, FailureKind::Denied);
        assert!(denied.hint(&cfg()).contains("Settings"));
    }
}
