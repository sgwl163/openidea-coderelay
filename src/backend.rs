//! Request/response shapes for OpenAI-compatible completions: the legacy
//! `/v1/completions` API (prompt + suffix) and the `/v1/chat/completions`
//! fallback used by chat-only models and servers.

use openidea_plugin::host;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::{Api, Backend, Config, Fim};
use crate::errors::Failure;
use crate::prompt::Prompt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    Completions,
    Chat,
}

pub struct Request {
    pub url: String,
    pub body: String,
    pub auth: Option<(&'static str, String)>,
    pub kind: RequestKind,
}

#[cfg(test)]
pub fn request(cfg: &Config, prompt: &Prompt<'_>) -> Result<Request, Failure> {
    request_kind(cfg, prompt, preferred_kind(cfg))
}

pub fn preferred_kind(cfg: &Config) -> RequestKind {
    match cfg.api {
        Api::Chat => RequestKind::Chat,
        Api::Completions => RequestKind::Completions,
        Api::Auto => match cfg.backend {
            // An instruct model lives on the legacy completions endpoint; a
            // chat model on a modern OpenAI model list does not.
            Backend::OpenAi if !cfg.model.to_ascii_lowercase().contains("instruct") => {
                RequestKind::Chat
            }
            _ => RequestKind::Completions,
        },
    }
}

pub fn request_kind(
    cfg: &Config,
    prompt: &Prompt<'_>,
    kind: RequestKind,
) -> Result<Request, Failure> {
    let fields = match kind {
        RequestKind::Completions => {
            let (text, suffix) = prompt.completion_fields();
            json!({"prompt": text, "suffix": suffix})
        }
        RequestKind::Chat => {
            let system = "You are an inline code completion engine. Output only the missing code to insert at <CURSOR>, including a complete multiline block when appropriate. If a comment describes code to write, implement it on the following line. If the cursor is already on a blank line, begin the code there. Preserve indentation and internal blank lines. Do not repeat text on either side of <CURSOR>. Do not use markdown fences or explanations. If nothing is needed, return an empty string.";
            let blank_line_hint = if prompt
                .document_prefix
                .rsplit('\n')
                .next()
                .is_some_and(|line| line.trim().is_empty())
                && prompt
                    .document_suffix
                    .split('\n')
                    .next()
                    .is_some_and(|line| line.trim().is_empty())
            {
                "The caret is on a fresh line. Continue the surrounding code pattern with the next likely statement or sibling entry, even without a comment. Match adjacent entries and leave existing closing delimiters in place.\n"
            } else {
                ""
            };
            let user = format!(
                "{}File: {}\nLanguage: {}\n\n{blank_line_hint}<code>\n{}<CURSOR>{}\n</code>",
                prompt.related_context(),
                prompt.path,
                prompt.language,
                prompt.document_prefix,
                prompt.document_suffix
            );
            json!({"messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ]})
        }
    };
    build_request(cfg, kind, fields)
}

pub fn instruction_request(
    cfg: &Config,
    system: &str,
    user: &str,
    kind: RequestKind,
) -> Result<Request, Failure> {
    let fields = match kind {
        RequestKind::Completions => json!({"prompt": format!("{system}\n\n{user}")}),
        RequestKind::Chat => json!({"messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ]}),
    };
    build_request(cfg, kind, fields)
}

fn build_request(cfg: &Config, kind: RequestKind, mut body: Value) -> Result<Request, Failure> {
    let path = match kind {
        RequestKind::Completions => "/v1/completions",
        RequestKind::Chat => "/v1/chat/completions",
    };
    body["model"] = json!(cfg.model);
    body["max_tokens"] = json!(cfg.max_tokens);
    body["temperature"] = json!(0);
    body["stream"] = json!(false);
    let (url, auth) = request_target(cfg, path)?;
    Ok(Request {
        url,
        // The host scans raw UTF-8 request bodies before the server parses
        // JSON. Escape one brace to keep document and model text literal.
        body: body.to_string().replace("{{secret:", "{\\u007bsecret:"),
        auth,
        kind,
    })
}

pub struct CustomKeyEndpoint(String);

impl CustomKeyEndpoint {
    pub fn for_config(cfg: &Config) -> Option<Self> {
        if cfg.backend != Backend::Custom || cfg.custom_no_key {
            return None;
        }
        crate::config::custom_base_url(&cfg.endpoint).and_then(Self::from_base)
    }

    fn from_base(base: String) -> Option<Self> {
        base.starts_with("https://").then_some(Self(base))
    }

    pub fn base(&self) -> &str {
        &self.0
    }

    pub fn slot(&self) -> String {
        format!(
            "custom-endpoint-keys/{:x}",
            Sha256::digest(self.0.as_bytes())
        )
    }
}

type AuthHeader = Option<(&'static str, String)>;

// Both the URL and the credential are derived from the same validated base.
pub fn request_target(cfg: &Config, path: &str) -> Result<(String, AuthHeader), Failure> {
    if cfg.endpoint.trim().is_empty() {
        return Err(Failure::invalid(crate::tr(
            "No endpoint is configured. Open Settings › Plugins › OpenIDEA CodeRelay and set one.",
            "尚未配置服务地址。请打开「设置 → 插件 → OpenIDEA CodeRelay」填写地址。",
        )));
    }
    if cfg.backend == Backend::Custom {
        let base = crate::config::custom_base_url(&cfg.endpoint).ok_or_else(|| {
            Failure::invalid(crate::tr(
                "Enter a valid custom Base URL without credentials, a query, or a fragment.",
                "请输入有效的自定义 Base URL，不要包含凭据、查询参数或片段。",
            ))
        })?;
        if cfg.custom_no_key {
            return Ok((format!("{base}{path}"), None));
        }
        let endpoint = CustomKeyEndpoint::from_base(base).ok_or_else(|| {
            Failure::invalid(crate::tr(
                "A custom API key requires HTTPS. Use No key only for a service that does not require authentication.",
                "自定义 API 密钥要求 HTTPS。仅当服务无需鉴权时才可选择无密钥模式。",
            ))
        })?;
        let slot = endpoint.slot();
        if !host::secret_is_set(&slot) {
            let base = endpoint.base();
            return Err(Failure::invalid(tr_format!(
                "No API key is available for {base}. Grant Secrets permission and save a key for this address in the CodeRelay sidebar → Settings.",
                "{base} 没有可用的 API 密钥。请授予密钥权限，再到 CodeRelay 侧栏 → 设置为该地址保存密钥。"
            )));
        }
        return Ok((
            format!("{}{path}", endpoint.base()),
            Some(("Authorization", format!("Bearer {{{{secret:{slot}}}}}"))),
        ));
    }
    let base = crate::config::base_url(&cfg.endpoint);
    let header =
        (cfg.backend == Backend::OpenAi && is_openai(base) && host::secret_is_set("api-key"))
            .then(|| ("Authorization", "Bearer {{secret:api-key}}".into()));
    Ok((format!("{base}{path}"), header))
}

/// Only the official HTTPS origin can receive the fixed OpenAI key.
pub fn is_openai(endpoint: &str) -> bool {
    crate::config::custom_base_url(endpoint)
        .and_then(|base| url::Url::parse(&base).ok())
        .is_some_and(|url| {
            url.scheme() == "https"
                && url.host_str() == Some("api.openai.com")
                && url.port().is_none()
        })
}

/// The suggestion in a response, from `choices[0].text` or
/// `choices[0].message.content`.
pub fn suggestion(body: &str, kind: RequestKind) -> Result<Option<String>, Failure> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| Failure::bad_response("the server did not return JSON"))?;

    if let Some(error) = value.get("error") {
        return Err(Failure::server(error));
    }

    let choice = &value["choices"][0];
    let text = match kind {
        RequestKind::Completions => choice["text"].as_str().unwrap_or_default().to_owned(),
        RequestKind::Chat => {
            let content = &choice["message"]["content"];
            if let Some(text) = content.as_str() {
                text.to_owned()
            } else {
                content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|part| part["text"].as_str())
                    .collect()
            }
        }
    };
    if !text.trim().is_empty() {
        return Ok(Some(text));
    }
    if choice["finish_reason"] == "length" {
        return Err(Failure::invalid(crate::tr(
            "The model reached its token limit without returning code. Try a larger Max tokens value or a faster code model.",
            "模型用完了生成 Token，仍未返回代码。请调高最大生成 Token 数，或换用响应更快的代码模型。",
        )));
    }
    Ok(None)
}

/// Extract the entire edit payload before the caller validates its JSON schema.
/// Inline suggestions may use a partial completion, but edits must be complete.
pub fn complete_response_text(body: &str, kind: RequestKind) -> Result<String, Failure> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| Failure::bad_response("the server did not return JSON"))?;
    if let Some(error) = value.get("error") {
        return Err(Failure::server(error));
    }
    let choice = &value["choices"][0];
    if choice
        .get("finish_reason")
        .is_some_and(|reason| reason != "stop")
        || value["truncated"] == true
        || value["stopped_limit"] == true
        || value["done_reason"] == "length"
    {
        return Err(Failure::bad_response(
            "the model did not finish its response",
        ));
    }

    let malformed = || Failure::bad_response("the server returned malformed response content");
    let text = match kind {
        RequestKind::Completions => choice["text"].as_str().ok_or_else(malformed)?.to_owned(),
        RequestKind::Chat => {
            let message = &choice["message"];
            if !message["refusal"].is_null() || !message["tool_calls"].is_null() {
                return Err(malformed());
            }
            match &message["content"] {
                Value::String(text) => text.clone(),
                Value::Array(parts) => {
                    let mut text = String::new();
                    for part in parts {
                        if part["type"] != "text" {
                            return Err(malformed());
                        }
                        text.push_str(part["text"].as_str().ok_or_else(malformed)?);
                    }
                    text
                }
                _ => return Err(malformed()),
            }
        }
    };
    if text.trim().is_empty() {
        return Err(Failure::bad_response(
            "the model returned an empty response",
        ));
    }
    Ok(text)
}

/// A request used by the “Test connection” command: a tiny function body.
pub fn test_prompt() -> Prompt<'static> {
    Prompt {
        related_snippets: Vec::new(),
        document_prefix: "fn add(a: i32, b: i32) -> i32 {\n    ",
        document_suffix: "\n}\n",
        path: "a.rs",
        language: "rust",
        indent: "    ",
        fim: Fim::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    fn cfg() -> Config {
        Config {
            endpoint: "http://localhost:11434".into(),
            model: "m".into(),
            fim: Fim::None,
            skip_globs: vec![],
            ..Config::default()
        }
    }

    #[test]
    fn asks_with_prompt_and_suffix() {
        let _host = MockHost::install();
        let mut config = cfg();
        config.fim = Fim::Qwen;
        let req = request(&config, &test_prompt()).unwrap();
        assert_eq!(req.url, "http://localhost:11434/v1/completions");
        assert_eq!(req.kind, RequestKind::Completions);
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
        assert_eq!(body["suffix"], "\n}\n");
        assert!(body.get("stop").is_none());
        assert!(req.auth.is_none());

        let mut with_v1 = cfg();
        with_v1.endpoint = "http://localhost:11434/v1/".into();
        assert_eq!(
            request(&with_v1, &test_prompt()).unwrap().url,
            "http://localhost:11434/v1/completions"
        );
    }

    #[test]
    fn chat_uses_messages_and_the_document_suffix() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://llm.example.com".into();
        c.custom_no_key = true;
        c.model = "gpt-4o-mini".into();
        c.api = Api::Chat;
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/v1/chat/completions");
        assert_eq!(req.kind, RequestKind::Chat);
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["messages"][0]["role"], "system");
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.contains("<CURSOR>"));
        assert!(user.contains("\n}\n"));
    }

    #[test]
    fn related_snippets_precede_the_active_file_in_each_request_format() {
        use crate::prompt::RelatedSnippet;

        let _host = MockHost::install();
        let config = cfg();
        let mut prompt = test_prompt();
        prompt.document_prefix = "let x = ";
        prompt.document_suffix = ";\n";
        for with_context in [false, true] {
            let context = if with_context {
                prompt.related_snippets = vec![
                    RelatedSnippet {
                        path: "b.rs".into(),
                        text: "fn 日本() {}".into(),
                    },
                    RelatedSnippet {
                        path: "c.rs".into(),
                        text: "// second\n// line".into(),
                    },
                ];
                "Related file: b.rs\nfn 日本() {}\n\nRelated file: c.rs\n// second\n// line\n\n"
            } else {
                ""
            };
            let request = request_kind(&config, &prompt, RequestKind::Chat).unwrap();
            let body: Value = serde_json::from_str(&request.body).unwrap();
            assert_eq!(
                body["messages"][1]["content"],
                format!(
                    "{context}File: a.rs\nLanguage: rust\n\n<code>\nlet x = <CURSOR>;\n\n</code>"
                )
            );

            let file = if with_context { "File: a.rs\n" } else { "" };
            for (fim, opening, ending, suffix) in [
                (Fim::None, "", "", ";\n"),
                (
                    Fim::Qwen,
                    "<|fim_prefix|>",
                    "<|fim_suffix|>;\n<|fim_middle|>",
                    "",
                ),
                (Fim::CodeLlama, "<PRE>", "<SUF>;\n<MID>", ""),
            ] {
                prompt.fim = fim;
                let request = request_kind(&config, &prompt, RequestKind::Completions).unwrap();
                let body: Value = serde_json::from_str(&request.body).unwrap();
                assert_eq!(
                    body["prompt"],
                    format!("{opening}{context}{file}let x = {ending}")
                );
                assert_eq!(body["suffix"], suffix);
                assert_eq!(
                    (prompt.document_prefix, prompt.document_suffix),
                    ("let x = ", ";\n")
                );
            }
        }
    }

    #[test]
    fn auto_picks_chat_for_modern_openai_models() {
        let mut c = cfg();
        c.backend = Backend::OpenAi;
        c.endpoint = "https://api.openai.com".into();
        c.model = "gpt-4o-mini".into();
        assert_eq!(preferred_kind(&c), RequestKind::Chat);
        c.model = "gpt-3.5-turbo-instruct".into();
        assert_eq!(preferred_kind(&c), RequestKind::Completions);
        c.api = Api::Completions;
        c.model = "gpt-4o-mini".into();
        assert_eq!(preferred_kind(&c), RequestKind::Completions);
    }

    #[test]
    fn openai_uses_the_secret_only_at_the_real_host() {
        let host = MockHost::install().with_capabilities(&["secrets"]);
        host.set_secret("api-key", "sk-test");
        let mut c = cfg();
        c.backend = Backend::OpenAi;
        c.endpoint = "https://api.openai.com".into();
        c.model = "gpt-3.5-turbo-instruct".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert!(req.auth.is_some());
        assert!(is_openai("https://api.openai.com/v1"));
        assert!(!is_openai("https://api.openai.com@localhost:9999"));
        assert!(!is_openai("http://api.openai.com"));
        drop(host);
    }

    #[test]
    fn custom_no_key_mode_never_attaches_a_credential() {
        let host = MockHost::install().with_capabilities(&["secrets"]);
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://relay.test/gateway".into();
        host.set_secret(
            &CustomKeyEndpoint::for_config(&c).unwrap().slot(),
            "fixture",
        );
        c.endpoint = "http://relay.test/gateway".into();
        assert!(request(&c, &test_prompt()).is_err());
        c.custom_no_key = true;
        for scheme in ["http", "https"] {
            c.endpoint = format!("{scheme}://relay.test/gateway/v1/");
            let req = request(&c, &test_prompt()).unwrap();
            assert_eq!(
                req.url,
                format!("{scheme}://relay.test/gateway/v1/completions")
            );
            assert!(req.auth.is_none());
        }
    }

    #[test]
    fn preserves_literal_json_in_both_routes() {
        let _host = MockHost::install();
        let mut c = cfg();
        let literal = "{{{secret:example}} / {{secret:unfinished";
        c.model = literal.into();
        for kind in [RequestKind::Chat, RequestKind::Completions] {
            let req = instruction_request(&c, literal, literal, kind).unwrap();
            assert!(!req.body.contains("{{secret:"));
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body["model"], literal);
            match kind {
                RequestKind::Chat => {
                    assert_eq!(body["messages"][0]["content"], literal);
                    assert_eq!(body["messages"][1]["content"], literal);
                }
                RequestKind::Completions => assert_eq!(
                    body["prompt"],
                    [literal, literal].join(
                        "

"
                    )
                ),
            }
            let mut prompt = test_prompt();
            prompt.document_prefix = literal;
            prompt.document_suffix = literal;
            let req = request_kind(&c, &prompt, kind).unwrap();
            assert!(!req.body.contains("{{secret:"));
            let body: Value = serde_json::from_str(&req.body).unwrap();
            match kind {
                RequestKind::Chat => assert!(
                    body["messages"][1]["content"]
                        .as_str()
                        .unwrap()
                        .contains(&format!("{literal}<CURSOR>{literal}"))
                ),
                RequestKind::Completions => {
                    assert_eq!(body["prompt"], literal);
                    assert_eq!(body["suffix"], literal);
                }
            }
        }
    }

    #[test]
    fn parses_text_chat_and_server_errors() {
        let ok = r#"{"choices":[{"text":"a + b\n"}]}"#;
        assert_eq!(
            suggestion(ok, RequestKind::Completions).unwrap().as_deref(),
            Some("a + b\n")
        );
        let chat = r#"{"choices":[{"message":{"content":"a + b"}}]}"#;
        assert_eq!(
            suggestion(chat, RequestKind::Chat).unwrap().as_deref(),
            Some("a + b")
        );
        let parts = r#"{"choices":[{"message":{"content":[{"type":"text","text":"a + "},{"type":"text","text":"b"}]}}]}"#;
        assert_eq!(
            suggestion(parts, RequestKind::Chat).unwrap().as_deref(),
            Some("a + b")
        );
        let err = r#"{"error":{"message":"model 'm' not found"}}"#;
        assert_eq!(
            suggestion(err, RequestKind::Completions)
                .unwrap_err()
                .message,
            "model 'm' not found"
        );
        assert!(suggestion("not json", RequestKind::Completions).is_err());
    }

    #[test]
    fn quickfix_uses_configured_request_fields_and_supplied_prompt() {
        let host = MockHost::install().with_capabilities(&["secrets"]);
        host.set_secret("api-key", "sk-test");
        let mut c = cfg();
        c.backend = Backend::OpenAi;
        c.endpoint = "https://api.openai.com/v1/".into();
        c.max_tokens = 512;
        let system = "Return the fix as JSON edits.";
        let user = "Fix the unresolved import.";
        for (kind, path) in [
            (RequestKind::Chat, "chat/completions"),
            (RequestKind::Completions, "completions"),
        ] {
            let request = instruction_request(&c, system, user, kind).unwrap();
            assert_eq!(request.kind, kind);
            assert_eq!(request.url, format!("https://api.openai.com/v1/{path}"));
            assert_eq!(request.auth.unwrap().1, "Bearer {{secret:api-key}}");
            let body: Value = serde_json::from_str(&request.body).unwrap();
            assert_eq!(body["model"], c.model);
            assert_eq!(body["max_tokens"], 512);
            assert_eq!(body["temperature"], 0);
            assert_eq!(body["stream"], false);
            assert!(body.get("suffix").is_none());
            match kind {
                RequestKind::Chat => assert_eq!(
                    body["messages"],
                    json!([
                        {"role":"system", "content":system},
                        {"role":"user", "content":user},
                    ])
                ),
                RequestKind::Completions => {
                    assert_eq!(body["prompt"], format!("{system}\n\n{user}"))
                }
            }
        }
    }

    #[test]
    fn quickfix_extracts_complete_provider_text() {
        let parts = json!({"choices":[{"finish_reason":"stop","message":{"content":[
            {"type":"text","text":"["},{"type":"text","text":"]"}
        ]}}]});
        assert_eq!(
            complete_response_text(&parts.to_string(), RequestKind::Chat).unwrap(),
            "[]"
        );
        for (kind, choice) in [
            (RequestKind::Completions, json!({"text":" [] "})),
            (RequestKind::Chat, json!({"message":{"content":" [] "}})),
        ] {
            let mut response = json!({"choices":[choice]});
            assert_eq!(
                complete_response_text(&response.to_string(), kind).unwrap(),
                " [] "
            );
            response["choices"][0]["finish_reason"] = json!("length");
            assert!(complete_response_text(&response.to_string(), kind).is_err());
        }
    }

    #[test]
    fn quickfix_rejects_malformed_empty_and_incomplete_responses() {
        for body in [
            "bad json",
            r#"{"choices":[]}"#,
            r#"{"error":{"message":"model not found"}}"#,
            r#"{"choices":[{"message":{"content":"  "}}]}"#,
            r#"{"choices":[{"message":{"content":[{"type":"text","text":"[]"},{}]}}]}"#,
            r#"{"choices":[{"message":{"content":"[]","refusal":"denied"}}]}"#,
            r#"{"choices":[{"message":{"content":"[]"},"finish_reason":"content_filter"}]}"#,
            r#"{"choices":[{"message":{"content":"[]"}}],"truncated":true}"#,
            r#"{"choices":[{"message":{"content":"[]"}}],"stopped_limit":true}"#,
            r#"{"choices":[{"message":{"content":"[]"}}],"done_reason":"length"}"#,
        ] {
            assert!(
                complete_response_text(body, RequestKind::Chat).is_err(),
                "{body}"
            );
        }
        assert!(
            complete_response_text(r#"{"choices":[{"text":42}]}"#, RequestKind::Completions)
                .is_err()
        );
    }

    #[test]
    fn reports_an_empty_token_limited_response_but_keeps_partial_code() {
        let _host = MockHost::install();
        let empty = r#"{"choices":[{"finish_reason":"length","message":{"content":null}}]}"#;
        assert!(suggestion(empty, RequestKind::Chat).is_err());
        let partial = r#"{"choices":[{"finish_reason":"length","message":{"content":"42"}}]}"#;
        assert_eq!(
            suggestion(partial, RequestKind::Chat).unwrap().as_deref(),
            Some("42")
        );
    }
}
