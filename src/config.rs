//! Configuration read from the plugin's settings page, with `enabled` kept in
//! plugin storage so the status bar can toggle it without a settings round-trip.

use openidea_plugin::host::{self, storage};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Ollama,
    OpenAi,
    Custom,
}

impl Backend {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "openai" | "open-ai" => Self::OpenAi,
            "custom" => Self::Custom,
            _ => Self::Ollama,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::OpenAi => "OpenAI",
            Self::Custom => "Custom",
        }
    }

    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::Ollama => "http://localhost:11434",
            Self::OpenAi => "https://api.openai.com",
            // A custom backend must name its endpoint.
            Self::Custom => "",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Ollama => "qwen2.5-coder:1.5b",
            Self::OpenAi => "gpt-3.5-turbo-instruct",
            Self::Custom => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    Auto,
    Completions,
    Chat,
}

impl Api {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "completions" | "completion" => Self::Completions,
            "chat" | "chat-completions" => Self::Chat,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Completions => "completions",
            Self::Chat => "chat",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Smart,
    LineEnd,
    BeforePunctuation,
    Always,
}

impl Trigger {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "line-end" | "line_end" | "end" => Self::LineEnd,
            "always" | "anywhere" => Self::Always,
            "before-punctuation" => Self::BeforePunctuation,
            _ => Self::Smart,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fim {
    Auto,
    None,
    Qwen,
    CodeLlama,
}

impl Fim {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => Self::None,
            "qwen" => Self::Qwen,
            "codellama" | "code-llama" => Self::CodeLlama,
            _ => Self::Auto,
        }
    }

    /// The format actually used for `model`, resolving `Auto`. `Auto` keeps
    /// the server-side `suffix` field: both Ollama and OpenAI-compatible APIs
    /// understand it, while explicit FIM tokens only work on servers that pass
    /// the prompt through without a chat template.
    pub fn resolve(self, _model: &str) -> Self {
        match self {
            Self::Auto => Self::None,
            other => other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::Qwen => "qwen",
            Self::CodeLlama => "codellama",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub enabled: bool,
    pub backend: Backend,
    pub endpoint: String,
    pub custom_no_key: bool,
    pub model: String,
    pub api: Api,
    pub trigger: Trigger,
    pub fim: Fim,
    pub max_tokens: u32,
    pub max_lines: u32,
    pub timeout_ms: u32,
    pub prefix_chars: usize,
    pub suffix_chars: usize,
    pub related_tabs: bool,
    pub related_files: u32,
    pub related_chars: u32,
    pub languages: Vec<String>,
    pub skip_globs: Vec<String>,
}

pub const DEFAULT_SKIP_GLOBS: &[&str] = &[
    ".env",
    ".env.*",
    ".npmrc",
    ".pypirc",
    ".netrc",
    ".pgpass",
    ".htpasswd",
    "secrets.*",
    "credentials.*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.p8",
    "*.keystore",
    "*.jks",
    "*.kdbx",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    "*.min.js",
    "*.min.css",
    "*.map",
    "**/node_modules/**",
    "**/.git/**",
    "**/dist/**",
    "**/build/**",
    "**/target/**",
    "**/vendor/**",
];

const DEFAULT_MAX_TOKENS: u32 = 192;
const DEFAULT_MAX_LINES: u32 = 8;
const DEFAULT_RELATED_FILES: u32 = 2;
const DEFAULT_RELATED_CHARS: u32 = 2_000;

impl Default for Config {
    fn default() -> Self {
        let backend = Backend::Ollama;
        Self {
            enabled: true,
            backend,
            endpoint: backend.default_endpoint().to_owned(),
            custom_no_key: false,
            model: backend.default_model().to_owned(),
            api: Api::Auto,
            trigger: Trigger::Smart,
            fim: Fim::Auto,
            max_tokens: DEFAULT_MAX_TOKENS,
            max_lines: DEFAULT_MAX_LINES,
            timeout_ms: 4_000,
            prefix_chars: 3_000,
            suffix_chars: 1_000,
            related_tabs: true,
            related_files: DEFAULT_RELATED_FILES,
            related_chars: DEFAULT_RELATED_CHARS,
            languages: Vec::new(),
            skip_globs: DEFAULT_SKIP_GLOBS.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let enabled = storage::get("enabled").ok().flatten().as_deref() != Some("false");
        let backend = Backend::parse(&string_setting("backend", "ollama"));

        let endpoint = string_setting("endpoint", "");
        let endpoint = if endpoint.trim().is_empty() {
            backend.default_endpoint().to_owned()
        } else {
            endpoint.trim().to_owned()
        };

        let manual = string_setting("model", "");
        let manual = manual.trim();
        let selected = storage::get("selected-model")
            .ok()
            .flatten()
            .and_then(|value| {
                serde_json::from_str::<(String, String, String, String)>(&value).ok()
            });
        let model = selected
            .filter(|(saved_backend, saved_endpoint, saved_manual, _)| {
                saved_backend == backend.label()
                    && *saved_endpoint == endpoint_identity(backend, &endpoint)
                    && saved_manual == manual
            })
            .map(|(_, _, _, model)| model)
            .unwrap_or_else(|| {
                if manual.is_empty() {
                    backend.default_model().to_owned()
                } else {
                    manual.to_owned()
                }
            });

        Self {
            enabled,
            backend,
            endpoint,
            custom_no_key: string_setting("customAuth", "api-key") == "no-key",
            model,
            api: Api::parse(&string_setting("api", "auto")),
            trigger: Trigger::parse(&string_setting("trigger", "smart")),
            fim: Fim::parse(&string_setting("fim", "auto")),
            max_tokens: int_setting("maxTokens", DEFAULT_MAX_TOKENS, 8, 512),
            max_lines: int_setting("maxLines", DEFAULT_MAX_LINES, 0, 32),
            timeout_ms: int_setting("timeoutMs", 4_000, 500, 60_000),
            prefix_chars: int_setting("prefixChars", 3_000, 100, 20_000) as usize,
            suffix_chars: int_setting("suffixChars", 1_000, 0, 20_000) as usize,
            related_tabs: host::setting_bool("relatedTabs").unwrap_or(true),
            related_files: int_setting("relatedFiles", DEFAULT_RELATED_FILES, 0, 8),
            related_chars: int_setting("relatedChars", DEFAULT_RELATED_CHARS, 0, 16_000),
            languages: string_list_setting("languages"),
            skip_globs: skip_globs_setting(),
        }
    }

    pub fn select_model(&self, model: &str) -> Result<(), openidea_plugin::Error> {
        let manual = string_setting("model", "");
        let selection = (
            self.backend.label(),
            self.endpoint_identity(),
            manual.trim(),
            model,
        );
        storage::set("selected-model", &serde_json::json!(selection).to_string())
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<Self, openidea_plugin::Error> {
        storage::set("enabled", if enabled { "true" } else { "false" })?;
        let mut next = self.clone();
        next.enabled = enabled;
        Ok(next)
    }

    pub fn endpoint_identity(&self) -> String {
        endpoint_identity(self.backend, &self.endpoint)
    }

    pub fn host(&self) -> String {
        host_of(&self.endpoint)
    }
}

fn string_setting(key: &str, default: &str) -> String {
    host::setting_string(key).unwrap_or_else(|| default.to_owned())
}

fn int_setting(key: &str, default: u32, min: u32, max: u32) -> u32 {
    host::setting_number(key)
        .map(|n| n.round() as u32)
        .unwrap_or(default)
        .clamp(min, max)
}

fn skip_globs_setting() -> Vec<String> {
    if let Some(json) = host::setting("skipGlobs")
        && let Ok(globs) = serde_json::from_str::<Vec<String>>(&json)
    {
        return globs;
    }
    DEFAULT_SKIP_GLOBS.iter().map(|s| (*s).to_owned()).collect()
}

fn string_list_setting(key: &str) -> Vec<String> {
    host::setting(key)
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .unwrap_or_default()
}

/// `scheme://host[:port]/path` → `host[:port]`.
pub fn host_of(endpoint: &str) -> String {
    let rest = endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .to_owned()
}

fn endpoint_identity(backend: Backend, endpoint: &str) -> String {
    if backend == Backend::Custom {
        custom_base_url(endpoint).unwrap_or_else(|| endpoint.to_owned())
    } else {
        base_url(endpoint).to_owned()
    }
}

/// Parse a custom Base URL without letting the URL parser silently repair
/// malformed authorities or normalize ambiguous gateway paths.
pub fn custom_base_url(endpoint: &str) -> Option<String> {
    let endpoint = endpoint.trim();
    let (scheme, rest) = endpoint.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || endpoint.contains(['?', '#', '\\', '%'])
        || endpoint
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty() || authority.contains('@') || authority.ends_with(':') {
        return None;
    }
    let path = path.trim_end_matches('/');
    if path.starts_with('/')
        || path.contains("//")
        || path.split('/').any(|piece| matches!(piece, "." | ".."))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
    {
        return None;
    }
    let url = Url::parse(endpoint).ok()?;
    url.host()?;
    Some(format!(
        "{}{}",
        &url[..url::Position::BeforePath],
        base_url(url.path()),
    ))
}

/// The endpoint without a trailing `/v1`, `/v1/completions` or
/// `/v1/chat/completions`, so a user can paste any of them.
pub fn base_url(endpoint: &str) -> &str {
    let base = endpoint.trim_end_matches('/');
    for suffix in ["/v1/completions", "/v1/chat/completions", "/v1"] {
        if let Some(rest) = base.strip_suffix(suffix) {
            return rest.trim_end_matches('/');
        }
    }
    base
}

/// Whether a file should never be sent to a model.
pub fn skip_rule<'a>(path: &str, globs: &'a [String]) -> Option<&'a str> {
    let path = path.replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or(&path);
    globs.iter().map(|pattern| pattern.trim()).find(|&pattern| {
        if pattern.is_empty() {
            return false;
        }
        if pattern.contains('/') {
            glob_match(pattern, &path)
        } else {
            glob_match(pattern, name)
        }
    })
}

/// Small wildcard matcher: `*` and `?` stay within one path segment, `**`
/// crosses segments. Enough for the skip list and has no dependencies.
fn glob_match(pattern: &str, text: &str) -> bool {
    wildcard(pattern.as_bytes(), text.as_bytes())
}

fn wildcard(pattern: &[u8], text: &[u8]) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    if let Some(rest) = pattern.strip_prefix(b"**") {
        if wildcard(rest, text) {
            return true;
        }
        return !text.is_empty() && wildcard(pattern, &text[1..]);
    }
    match pattern[0] {
        b'*' => {
            if wildcard(&pattern[1..], text) {
                return true;
            }
            !text.is_empty() && text[0] != b'/' && wildcard(pattern, &text[1..])
        }
        b'?' => !text.is_empty() && text[0] != b'/' && wildcard(&pattern[1..], &text[1..]),
        byte => !text.is_empty() && text[0] == byte && wildcard(&pattern[1..], &text[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn should_skip(path: &str, globs: &[String]) -> bool {
        skip_rule(path, globs).is_some()
    }

    #[test]
    fn defaults_follow_the_backend() {
        assert_eq!(Backend::Ollama.default_endpoint(), "http://localhost:11434");
        assert_eq!(Backend::OpenAi.default_endpoint(), "https://api.openai.com");
        assert_eq!(Backend::parse("CUSTOM"), Backend::Custom);
        assert_eq!(Backend::parse("anything else"), Backend::Ollama);
        assert_eq!(Api::parse("chat"), Api::Chat);
        assert_eq!(Api::parse("something"), Api::Auto);
        assert_eq!(Config::default().api, Api::Auto);
    }

    #[test]
    fn completion_settings_use_defaults_and_honor_explicit_values() {
        let host = openidea_plugin::mock::MockHost::install().with_capabilities(&["storage"]);
        for cfg in [Config::default(), Config::load()] {
            assert_eq!(cfg.trigger, Trigger::Smart);
            assert_eq!((cfg.max_tokens, cfg.max_lines), (192, 8));
        }
        for (value, trigger) in [
            ("smart", Trigger::Smart),
            ("before-punctuation", Trigger::BeforePunctuation),
            ("line-end", Trigger::LineEnd),
            ("always", Trigger::Always),
        ] {
            host.set_setting("trigger", &serde_json::json!(value).to_string());
            assert_eq!(Config::load().trigger, trigger);
        }
        host.set_setting("maxTokens", "64");
        host.set_setting("maxLines", "2");
        let cfg = Config::load();
        assert_eq!((cfg.max_tokens, cfg.max_lines), (64, 2));
        host.set_setting("maxLines", "0");
        assert_eq!(Config::load().max_lines, 0);
    }

    #[test]
    fn related_tab_settings_default_and_clamp() {
        let host = openidea_plugin::mock::MockHost::install().with_capabilities(&["storage"]);
        for cfg in [Config::default(), Config::load()] {
            assert!(cfg.related_tabs);
            assert_eq!((cfg.related_files, cfg.related_chars), (2, 2_000));
        }
        host.set_setting("relatedTabs", "false");
        for (files, chars, expected) in [
            (3, 512, (3, 512)),
            (-1, -1, (0, 0)),
            (99, 100_000, (8, 16_000)),
        ] {
            host.set_setting("relatedFiles", &files.to_string());
            host.set_setting("relatedChars", &chars.to_string());
            let cfg = Config::load();
            assert!(!cfg.related_tabs);
            assert_eq!((cfg.related_files, cfg.related_chars), expected);
        }
    }

    #[test]
    fn host_is_extracted_from_a_url() {
        assert_eq!(host_of("http://localhost:11434"), "localhost:11434");
        assert_eq!(host_of("https://api.openai.com/v1"), "api.openai.com");
        assert_eq!(
            host_of("https://api.openai.com:443?x=1"),
            "api.openai.com:443"
        );
        assert_eq!(
            base_url("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com"
        );
        assert_eq!(
            base_url("http://localhost:11434/v1/"),
            "http://localhost:11434"
        );
        assert_eq!(base_url("https://host/api/v1"), "https://host/api");
    }

    #[test]
    fn custom_base_urls_keep_gateway_paths_and_ports_distinct() {
        let canonical = "https://relay.test/Gateway";
        for equivalent in [
            canonical,
            "HTTPS://RELAY.TEST:443/Gateway/",
            "https://relay.test/Gateway/v1",
            "https://relay.test/Gateway/v1/chat/completions/",
            "https://relay.test/Gateway/v1/completions",
        ] {
            assert_eq!(custom_base_url(equivalent).as_deref(), Some(canonical));
        }
        for distinct in [
            "https://relay.test/gateway",
            "https://relay.test/Gateway/b",
            "https://relay.test:444/Gateway",
        ] {
            assert_eq!(custom_base_url(distinct).as_deref(), Some(distinct));
        }
        assert_eq!(
            custom_base_url("https://[::1]:443/v1").as_deref(),
            Some("https://[::1]")
        );
        for invalid in [
            "https:///relay.test",
            "https://@relay.test",
            "https://user@relay.test",
            "https://relay.test:invalid",
            "https://relay.test/gateway?",
            "https://relay.test/gateway#",
            "https://relay.test/a/../b",
            "https://relay.test/a/%2e%2e/b",
            "https://relay.test/a//b",
            "https://relay.test/gateway name",
            "ftp://relay.test",
        ] {
            assert!(custom_base_url(invalid).is_none(), "accepted {invalid}");
        }
    }

    #[test]
    fn skip_globs_match_names_and_paths() {
        let globs: Vec<String> = DEFAULT_SKIP_GLOBS.iter().map(|s| (*s).to_owned()).collect();
        assert!(should_skip("/p/.env", &globs));
        assert!(should_skip("/p/.npmrc", &globs));
        assert!(should_skip("/p/secrets.yaml", &globs));
        assert!(should_skip("/p/certs/server.pem", &globs));
        assert!(should_skip("/p/node_modules/lib/a.js", &globs));
        assert!(should_skip("C:\\p\\target\\debug\\a.rs", &globs));
        assert!(!should_skip("/p/src/main.rs", &globs));
        assert!(
            !should_skip("/p/src/environment.rs", &globs),
            "a name is not a suffix"
        );
    }

    #[test]
    fn fim_resolves_from_the_model_name() {
        assert_eq!(Fim::Auto.resolve("qwen2.5-coder:1.5b"), Fim::None);
        assert_eq!(Fim::Qwen.resolve("gpt-3.5-turbo-instruct"), Fim::Qwen);
        assert_eq!(Fim::None.resolve("qwen2.5-coder:1.5b"), Fim::None);
    }
}
