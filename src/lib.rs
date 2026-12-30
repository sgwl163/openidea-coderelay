//! OpenIDEA CodeRelay for OpenIDEA: inline suggestions from Ollama, OpenAI or any
//! OpenAI-compatible `/v1/completions` endpoint (fill-in-the-middle with
//! `prompt` + `suffix`). The IDE cancels a request as soon as the user types on;
//! the API key is filled in by the IDE (`{{secret:api-key}}`) and never seen here.

fn zh() -> bool {
    let locale = openidea_plugin::host::locale();
    locale
        .split(['-', '_'])
        .next()
        .is_some_and(|language| language.eq_ignore_ascii_case("zh"))
}

fn tr<'a>(english: &'a str, chinese: &'a str) -> &'a str {
    if zh() { chinese } else { english }
}

macro_rules! tr_format {
    ($english:literal, $chinese:literal $(, $arg:expr)* $(,)?) => {
        if crate::zh() {
            format!($chinese $(, $arg)*)
        } else {
            format!($english $(, $arg)*)
        }
    };
}

mod backend;
mod config;
mod errors;
mod inline_diagnostic;
mod postprocess;
mod problems;
mod prompt;
mod quickfix;
mod related;
mod sidebar;
mod sidebar_actions;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use openidea_plugin::Range;
use openidea_plugin::host;
use openidea_plugin::providers::{CodeAction, Document, InlineSuggestion, Providers};
use openidea_plugin::{
    Context, Error, Event, EventKind, HttpRequest, HttpResponse, Invocation, LogLevel,
    NotificationAction, NotificationLevel, PickItem, Plugin, Position, StatusItem, StatusMenuEntry,
    register_plugin,
};

use backend::RequestKind;
use config::Config;
use errors::{Failure, FailureKind};
use prompt::Prompt;

const STATUS_ID: &str = "localdev.relay-completion.status";

enum CompletionResponse {
    Text(Option<String>),
    Cancelled,
    Failed(Failure),
}

#[derive(Default, PartialEq, Eq)]
enum CompletionOutcome {
    #[default]
    Pending,
    Skipped(prompt::SkipReason),
    Disabled,
    RetryCooldown,
    Suggestion,
    CachedSuggestion,
    CachedEmpty,
    Empty,
    Cancelled,
    RateLimited,
    RateLimitCooldown,
    TimedOut,
    Failed,
}

impl CompletionOutcome {
    fn label(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Pending => tr(
                "Waiting for the editor to request completion",
                "等待编辑器触发补全",
            ),
            Self::Disabled => tr("CodeRelay is disabled", "CodeRelay 已停用"),
            Self::RetryCooldown => tr(
                "Waiting to retry after a service error",
                "服务出错，正在等待重试",
            ),
            Self::Skipped(reason) => match reason {
                prompt::SkipReason::FileRule(rule) => {
                    return tr_format!("File excluded by {rule}", "文件被 {rule} 规则跳过").into();
                }
                prompt::SkipReason::Language => {
                    tr("Language excluded by settings", "当前语言不在启用列表中")
                }
                prompt::SkipReason::Size => {
                    tr("File exceeds 1,500,000 bytes", "文件超过 1,500,000 字节")
                }
                prompt::SkipReason::Position => tr("Caret position is invalid", "光标位置无效"),
                prompt::SkipReason::Trigger => tr(
                    "Skipped by trigger at this position",
                    "光标位置不符合触发条件",
                ),
                prompt::SkipReason::InsideWord => {
                    tr("Skipped by trigger inside a word", "光标位于单词中间")
                }
            },
            Self::CachedSuggestion => tr("Suggestion from cache", "已从缓存返回补全建议"),
            Self::CachedEmpty => tr("No suggestion (cached)", "无可用建议（命中缓存）"),
            Self::Suggestion => tr("Suggestion returned", "已返回补全建议"),
            Self::Empty => tr(
                "Model returned no usable suggestion",
                "模型未返回可用的补全建议",
            ),
            Self::Cancelled => tr("Request cancelled", "补全请求已取消（例如继续输入）"),
            Self::RateLimited => tr("Service returned HTTP 429", "服务返回 HTTP 429"),
            Self::RateLimitCooldown => {
                tr("Skipped during rate-limit cooldown", "限流冷却期间未发请求")
            }
            Self::TimedOut => tr("Timed out", "请求超时"),
            Self::Failed => tr("Request failed", "请求失败"),
        }
        .into()
    }
}

#[derive(Default)]
pub struct AiCompletion {
    sidebar: sidebar::SidebarState,
    sidebar_actions: sidebar_actions::ActionState,
    problems: problems::ProblemCache,
    related: related::RelatedCache,
    related_events: bool,
    recent_sources: Option<RecentSources>,
    cfg: Option<Rc<Config>>,
    last_error: Option<String>,
    last_error_kind: Option<FailureKind>,
    cached: Option<CachedCompletion>,
    /// After a failure, do not hammer a dead server on every keystroke.
    retry_after: Option<Instant>,
    rate_limit_until: Option<(String, Instant)>,
    /// Log the first provider call of this instance once.
    logged_call: bool,
    /// Log the first skipped/empty/successful result once.
    logged_result: bool,
    logged_skip: bool,
    /// The last Test Connection result, shown in the status tooltip.
    last_test: Option<String>,
    last_completion: CompletionOutcome,
    last_request_ms: Option<u128>,
    last_request_key: Option<inline_diagnostic::RequestKey>,
    chat_route_until: Option<Instant>,
}

const EMPTY_COMPLETION_TTL: Duration = Duration::from_secs(2);

struct CachedCompletion {
    key: u64,
    text: Option<String>,
    received: Instant,
}

struct RecentSources {
    project_root: String,
    names: Vec<String>,
}

impl RecentSources {
    fn from_prompt(prompt: &Prompt) -> Option<Self> {
        let project_root = host::project_of(prompt.path)?.root().ok()?;
        let names = std::iter::once(prompt.path)
            .chain(
                prompt
                    .related_snippets
                    .iter()
                    .map(|snippet| snippet.path.as_str()),
            )
            .filter_map(|path| path.rsplit(['/', '\\']).next())
            .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
            .map(str::to_owned)
            .collect();
        Some(Self {
            project_root,
            names,
        })
    }
}

fn fetch(cfg: &Config, request: backend::Request) -> Result<HttpResponse, Error> {
    let mut http =
        HttpRequest::post(&request.url, request.body).header("Content-Type", "application/json");
    if let Some((name, value)) = &request.auth {
        http = http.header(name, value);
    }
    http.timeout_ms = Some(cfg.timeout_ms);
    host::fetch(&http)
}

/// Sends the preferred request. For a custom OpenAI-compatible server in
/// `auto` mode, a 404/405 on `/v1/completions` retries on
/// `/v1/chat/completions`.
fn send(
    cfg: &Config,
    prefer_chat: bool,
    build: impl Fn(RequestKind) -> Result<backend::Request, Failure>,
    begin_progress: impl FnOnce() -> Option<host::Task>,
    mut dispatch: impl FnMut(backend::Request) -> Result<HttpResponse, Error>,
) -> Result<(RequestKind, Result<HttpResponse, Error>), Failure> {
    let auto_custom = cfg.api == config::Api::Auto && cfg.backend == config::Backend::Custom;
    let kind = if auto_custom && prefer_chat {
        RequestKind::Chat
    } else {
        backend::preferred_kind(cfg)
    };
    let request = build(kind)?;
    // Keep one status-bar task alive across both routes.
    let _progress = begin_progress();
    let mut kind = request.kind;
    let mut result = dispatch(request);

    if auto_custom && matches!(&result, Ok(response) if matches!(response.status, 404 | 405)) {
        let alternative = match kind {
            RequestKind::Completions => RequestKind::Chat,
            RequestKind::Chat => RequestKind::Completions,
        };
        let fallback = build(alternative)?;
        kind = fallback.kind;
        result = dispatch(fallback);
    }
    Ok((kind, result))
}

fn context_key(cfg: &Config, prompt: &Prompt) -> u64 {
    let mut hash = DefaultHasher::new();
    cfg.backend.label().hash(&mut hash);
    cfg.endpoint.hash(&mut hash);
    cfg.custom_no_key.hash(&mut hash);
    cfg.model.hash(&mut hash);
    cfg.api.as_str().hash(&mut hash);
    cfg.fim.as_str().hash(&mut hash);
    cfg.max_tokens.hash(&mut hash);
    cfg.max_lines.hash(&mut hash);
    cfg.prefix_chars.hash(&mut hash);
    cfg.suffix_chars.hash(&mut hash);
    prompt.document_prefix.hash(&mut hash);
    prompt.document_suffix.hash(&mut hash);
    prompt.indent.hash(&mut hash);
    prompt.path.hash(&mut hash);
    prompt.language.hash(&mut hash);
    prompt.related_snippets.hash(&mut hash);
    hash.finish()
}

impl AiCompletion {
    fn config(&mut self) -> Rc<Config> {
        Rc::clone(self.cfg.get_or_insert_with(|| Rc::new(Config::load())))
    }

    fn invalidate(&mut self) {
        self.recent_sources = None;
        self.cfg = None;
        self.last_error = None;
        self.last_error_kind = None;
        self.cached = None;
        self.retry_after = None;
        self.last_test = None;
        self.last_completion = CompletionOutcome::Pending;
        self.last_request_ms = None;
        self.last_request_key = None;
        self.chat_route_until = None;
    }

    fn rate_limit_remaining(&self, cfg: &Config) -> Option<Duration> {
        let (endpoint, until) = self.rate_limit_until.as_ref()?;
        if *endpoint != cfg.endpoint_identity() {
            return None;
        }
        until
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
    }

    fn check_rate_limit(&self, cfg: &Config) -> Result<(), Failure> {
        if let Some(remaining) = self.rate_limit_remaining(cfg) {
            let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
            return Err(Failure::invalid(tr_format!(
                "The service returned HTTP 429. Try again in {seconds} seconds.",
                "服务返回 HTTP 429，请在 {seconds} 秒后重试。"
            )));
        }
        Ok(())
    }

    fn observe_rate_limit(&mut self, cfg: &Config, response: &HttpResponse) {
        if response.status != 429 {
            return;
        }
        let seconds = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
            .and_then(|(_, value)| value.trim().parse::<u64>().ok())
            .unwrap_or(60)
            .clamp(1, 86400);
        self.rate_limit_until = Some((
            cfg.endpoint_identity(),
            Instant::now() + Duration::from_secs(seconds),
        ));
    }

    fn send(
        &mut self,
        cfg: &Config,
        prompt: &Prompt,
        inline: bool,
    ) -> Result<CompletionResponse, Failure> {
        self.check_rate_limit(cfg)?;
        let prefer_chat = self
            .chat_route_until
            .is_some_and(|until| Instant::now() < until);
        let mut received_response = false;
        let mut request_started = None;
        let sent = send(
            cfg,
            prefer_chat,
            |kind| backend::request_kind(cfg, prompt, kind),
            || {
                inline.then(|| {
                    self.render_status(cfg, true);
                    let model = &cfg.model;
                    let title = tr_format!(
                        "AI: {model} · requesting completion",
                        "AI：{model} · 正在请求补全"
                    );
                    host::begin_task(&title, false)
                })
            },
            |request| {
                if inline {
                    request_started.get_or_insert_with(Instant::now);
                }
                let result = fetch(cfg, request);
                received_response |= result.is_ok();
                result
            },
        );
        if inline {
            self.last_request_ms = request_started.map(|at| at.elapsed().as_millis());
        }
        // A response (including HTTP errors) confirms dispatch. Host errors can occur
        // before any bytes leave the IDE, e.g. when network permission is denied.
        if inline && received_response {
            self.recent_sources = RecentSources::from_prompt(prompt);
        }
        let (kind, result) = sent?;
        let unsupported = matches!(&result, Ok(r) if matches!(r.status, 404 | 405));
        let outcome = match result {
            Ok(response) if response.status == 200 => {
                match backend::suggestion(&response.text(), kind) {
                    Ok(text) => CompletionResponse::Text(text),
                    Err(failure) => CompletionResponse::Failed(failure),
                }
            }
            Ok(response) => {
                self.observe_rate_limit(cfg, &response);
                CompletionResponse::Failed(Failure::from_response(&response, cfg))
            }
            Err(error) => match Failure::from_error(error, cfg) {
                Some(failure) => CompletionResponse::Failed(failure),
                None => CompletionResponse::Cancelled,
            },
        };
        if cfg.backend == config::Backend::Custom && cfg.api == config::Api::Auto {
            if kind != RequestKind::Chat || unsupported {
                self.chat_route_until = None;
            } else if matches!(outcome, CompletionResponse::Text(Some(_))) {
                self.chat_route_until = Some(Instant::now() + Duration::from_secs(300));
            }
        }
        Ok(outcome)
    }

    fn diagnostic_text(&self, cfg: &Config) -> String {
        let cooldown = self
            .check_rate_limit(cfg)
            .err()
            .map(|failure| format!("\n{}", failure.message))
            .unwrap_or_default();
        let test = self
            .last_test
            .as_deref()
            .unwrap_or_else(|| tr("Not run", "尚未测试"));
        let outcome = self.last_completion.label();
        let timing = self
            .last_request_ms
            .map(|ms| {
                tr_format!(
                    "\nLast inline request: {ms} ms",
                    "\n最近一次补全请求耗时：{ms} 毫秒"
                )
            })
            .unwrap_or_default();
        tr_format!(
            "Last test: {test}\nLast inline completion: {outcome}{timing}{cooldown}",
            "上次测试：{test}\n最近行内补全：{outcome}{timing}{cooldown}"
        )
    }

    fn record_completion(&mut self, outcome: CompletionOutcome, cfg: &Config) {
        if self.last_request_ms.take().is_some() || self.last_completion != outcome {
            self.last_completion = outcome;
            self.refresh_status_with(cfg);
        }
    }

    fn report_completion_failure(&mut self, failure: Failure, cfg: &Config) {
        self.last_completion = match failure.kind {
            FailureKind::Timeout => CompletionOutcome::TimedOut,
            FailureKind::RateLimit => CompletionOutcome::RateLimited,
            _ => CompletionOutcome::Failed,
        };
        self.report(failure, cfg);
    }

    fn refresh_status(&mut self) {
        let cfg = self.config();
        self.refresh_status_with(&cfg);
        let _ = host::refresh_view("settings");
    }

    fn refresh_status_with(&self, cfg: &Config) {
        self.render_status(cfg, false);
    }

    fn render_status(&self, cfg: &Config, requesting: bool) {
        let chinese = zh();
        let tr = |en: &'static str, zh: &'static str| if chinese { zh } else { en };
        let model = if cfg.model.is_empty() {
            tr("Select model", "选择模型").to_owned()
        } else {
            short_model(&cfg.model)
        };
        let mut text = format!("{}{model}", tr("AI: ", "AI："));
        let (label, tooltip) = if requesting {
            (
                tr("requesting…", "正在请求…"),
                tr("Requesting a code completion", "正在请求代码补全").to_owned(),
            )
        } else if !cfg.enabled {
            (
                tr("off", "已停用"),
                tr(
                    "OpenIDEA CodeRelay is off. Open the menu to enable it.",
                    "OpenIDEA CodeRelay 已停用。可从菜单启用。",
                )
                .to_owned(),
            )
        } else if let Some(kind) = self.last_error_kind
            && self.last_completion != CompletionOutcome::Cancelled
        {
            let label = match kind {
                FailureKind::Timeout => tr("timed out", "超时"),
                FailureKind::RateLimit => tr("rate limited", "限流中"),
                _ => tr("error", "错误"),
            };
            (
                label,
                self.last_error.clone().unwrap_or_else(|| {
                    tr(
                        "OpenIDEA CodeRelay could not reach the model.",
                        "无法连接模型服务。",
                    )
                    .to_owned()
                }),
            )
        } else {
            let label = match self.last_completion {
                CompletionOutcome::Suggestion | CompletionOutcome::CachedSuggestion => {
                    tr("ready", "建议就绪")
                }
                CompletionOutcome::Empty | CompletionOutcome::CachedEmpty => {
                    tr("no suggestion", "无建议")
                }
                CompletionOutcome::Cancelled => tr("cancelled", "已取消"),
                _ => "",
            };
            (
                label,
                format!(
                    "{} · {}
{}
{}",
                    cfg.backend.label(),
                    cfg.model,
                    cfg.endpoint,
                    tr("Click to open the menu.", "点击打开菜单。")
                ),
            )
        };
        if !label.is_empty() {
            text.push_str(" · ");
            text.push_str(label);
        }

        let item = StatusItem {
            text,
            tooltip: Some(format!("{tooltip}\n\n{}", self.diagnostic_text(cfg))),
            command: Some("select-model".into()),
        };
        let toggle = if cfg.enabled {
            tr("Disable OpenIDEA CodeRelay", "停用 OpenIDEA CodeRelay")
        } else {
            tr("Enable OpenIDEA CodeRelay", "启用 OpenIDEA CodeRelay")
        };
        let menu = vec![
            StatusMenuEntry::action(toggle, "toggle"),
            StatusMenuEntry::action(tr("Test connection", "测试连接"), "test"),
            StatusMenuEntry::action(tr("Switch model", "切换模型"), "select-model"),
            StatusMenuEntry::Separator,
            StatusMenuEntry::Header(format!("{} · {}", cfg.backend.label(), cfg.model)),
            StatusMenuEntry::action(tr("Show status", "查看状态"), "status"),
            StatusMenuEntry::action(tr("Setup help", "配置指南"), "setup"),
        ];
        // Set the text first, then attach the menu. Some hosts update only the
        // menu when `set_status_item_menu` is called, leaving stale text.
        host::set_status_item(STATUS_ID, &item);
        let _ = host::set_status_item_menu(STATUS_ID, &item, &menu);
    }

    fn success(&mut self, cfg: &Config, outcome: CompletionOutcome) {
        self.last_completion = outcome;
        let had_error = self.last_error.take().is_some()
            && !matches!(
                self.last_error_kind,
                Some(FailureKind::Timeout | FailureKind::RateLimit)
            );
        self.last_error_kind = None;
        self.retry_after = None;
        if had_error {
            host::notify(
                NotificationLevel::Info,
                "OpenIDEA CodeRelay",
                tr(
                    "The completion service is responding again.",
                    "补全服务已恢复响应。",
                ),
            );
        }
        self.refresh_status_with(cfg);
    }

    fn report(&mut self, failure: Failure, cfg: &Config) {
        let message = failure.hint(cfg);
        let changed = self.last_error_kind != Some(failure.kind);
        self.last_error = Some(message.clone());
        self.last_error_kind = Some(failure.kind);
        self.retry_after = (failure.kind != FailureKind::RateLimit)
            .then(|| Instant::now() + Duration::from_secs(5));

        if changed && !matches!(failure.kind, FailureKind::Timeout | FailureKind::RateLimit) {
            host::log(LogLevel::Warn, &format!("OpenIDEA CodeRelay: {message}"));
            let actions = [
                NotificationAction::new(tr("Test connection", "测试连接"), "test"),
                NotificationAction::new(tr("Show status", "查看状态"), "status"),
            ];
            if host::notify_with_actions(
                NotificationLevel::Warning,
                "OpenIDEA CodeRelay",
                &message,
                &actions,
            )
            .is_err()
            {
                host::notify(NotificationLevel::Warning, "OpenIDEA CodeRelay", &message);
            }
        } else {
            host::log(LogLevel::Debug, &format!("OpenIDEA CodeRelay: {message}"));
        }
        self.refresh_status_with(cfg);
    }

    fn notify_output(&self, level: NotificationLevel, message: &str) {
        let actions = [NotificationAction::new(
            tr("Show status", "查看状态"),
            "status",
        )];
        if host::notify_with_actions(level, "OpenIDEA CodeRelay", message, &actions).is_err() {
            host::notify(level, "OpenIDEA CodeRelay", message);
        }
    }

    fn test_connection(&mut self, cfg: &Config, notify: bool) -> Result<String, Error> {
        let prompt = backend::test_prompt();
        let cooling_down = self.rate_limit_remaining(cfg).is_some();
        let result = self.send(cfg, &prompt, false);
        match &result {
            Ok(CompletionResponse::Text(_)) => {
                self.last_error = None;
                self.last_error_kind = None;
                self.retry_after = None;
            }
            Ok(CompletionResponse::Failed(failure)) | Err(failure) if !cooling_down => {
                self.last_error = Some(failure.hint(cfg));
                self.last_error_kind = Some(failure.kind);
            }
            _ => {}
        }
        let (message, level) = match result {
            Ok(CompletionResponse::Text(Some(raw))) => {
                let message = match postprocess::clean(&raw, &prompt, cfg.max_lines) {
                    Some(text) => tr_format!(
                        "Connected. Suggestion: {}",
                        "连接成功。补全示例：{}",
                        text.lines().next().unwrap_or("")
                    ),
                    None => tr(
                        "Connected. The model returned no usable text.",
                        "连接成功，但模型没有返回可用的补全文本。",
                    )
                    .to_owned(),
                };
                (message, Some(NotificationLevel::Info))
            }
            Ok(CompletionResponse::Text(None)) => (
                tr(
                    "Connected. The model returned no suggestion.",
                    "连接成功，但模型没有返回补全建议。",
                )
                .to_owned(),
                Some(NotificationLevel::Info),
            ),
            Ok(CompletionResponse::Cancelled) => {
                (tr("Test cancelled.", "测试已取消。").to_owned(), None)
            }
            Ok(CompletionResponse::Failed(failure)) | Err(failure) => {
                (failure.hint(cfg), Some(NotificationLevel::Warning))
            }
        };
        self.last_test = Some(message.clone());
        self.refresh_status_with(cfg);
        if notify && let Some(level) = level {
            self.notify_output(level, &message);
        }
        Ok(message)
    }

    fn available_models(&mut self, cfg: &Config) -> Result<Vec<String>, Failure> {
        self.check_rate_limit(cfg)?;
        let (path, key) = match cfg.backend {
            config::Backend::Ollama => ("/api/tags", "models"),
            _ => ("/v1/models", "data"),
        };
        let (url, auth) = backend::request_target(cfg, path)?;
        let mut request = HttpRequest::get(&url);
        if let Some((name, value)) = auth {
            request = request.header(name, &value);
        }
        request.timeout_ms = Some(cfg.timeout_ms);

        let result = host::fetch(&request);
        if let Ok(response) = &result {
            self.observe_rate_limit(cfg, response);
        }
        match result {
            Ok(response) if response.status == 200 => {
                let value: serde_json::Value = serde_json::from_str(&response.text())
                    .map_err(|_| Failure::bad_response("the server did not return JSON"))?;
                let field = if key == "models" { "name" } else { "id" };
                let mut names: Vec<String> = value[key]
                    .as_array()
                    .map(|models| {
                        models
                            .iter()
                            .filter_map(|model| model[field].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                names.sort();
                names.dedup();
                Ok(names)
            }
            Ok(response) => Err(Failure::from_response(&response, cfg)),
            Err(error) => Err(Failure::from_error(error, cfg)
                .unwrap_or_else(|| Failure::invalid("The model list request was cancelled."))),
        }
    }

    fn select_model(&mut self, cfg: &Config) -> Result<Option<String>, Error> {
        let models = match self.available_models(cfg) {
            Ok(models) => models,
            Err(failure) => {
                let hint = failure.hint(cfg);
                let message = tr_format!(
                    "Could not list models. You can still enter the model ID in settings.\n{hint}",
                    "无法获取模型列表。你仍然可以在设置中填写模型 ID。\n{hint}"
                );
                self.notify_output(NotificationLevel::Warning, &message);
                return Ok(Some(message));
            }
        };
        if models.is_empty() {
            let pull = if cfg.backend == config::Backend::Ollama {
                tr_format!(
                    " For Ollama run `ollama pull {}` first.",
                    "使用 Ollama 时，请先运行 `ollama pull {}`。",
                    cfg.model
                )
            } else {
                String::new()
            };
            let message = tr_format!(
                "{} at {} reported no models.{pull}",
                "{}（{}）未返回模型。可以在设置中手动填写模型 ID。{pull}",
                cfg.backend.label(),
                cfg.endpoint
            );
            self.notify_output(NotificationLevel::Info, &message);
            return Ok(Some(message));
        }

        let items: Vec<_> = models
            .iter()
            .map(|id| {
                if id == &cfg.model {
                    PickItem::new(id, id).description(tr("Current model", "当前模型"))
                } else {
                    PickItem::new(id, id)
                }
            })
            .collect();
        let title = tr("Switch model", "切换模型");
        let choice = match host::pick(title, &items) {
            Ok(Some(id)) if id != cfg.model => id,
            Ok(_) | Err(Error::Cancelled) => return Ok(None),
            Err(error) => {
                let message = tr_format!(
                    "Could not open the model selector: {error}. Enter a model ID in Settings.",
                    "无法打开模型选择器：{error}。可在设置中填写模型 ID。"
                );
                self.notify_output(NotificationLevel::Warning, &message);
                return Ok(Some(message));
            }
        };
        cfg.select_model(&choice)?;
        self.invalidate();
        self.refresh_status();
        Ok(None)
    }

    #[cfg(test)]
    fn status_text(&self, cfg: &Config) -> String {
        self.status_text_with_editor(cfg, None)
    }

    fn status_text_with_editor(
        &self,
        cfg: &Config,
        editor: Option<&inline_diagnostic::EditorDiagnostic>,
    ) -> String {
        let diagnostic = match editor {
            Some(editor) if self.last_request_key.as_ref() == Some(&editor.key) => {
                format!(
                    "{}
{}",
                    editor.label(),
                    self.diagnostic_text(cfg)
                )
            }
            Some(editor) => {
                let previous = self.diagnostic_text(cfg);
                let current = editor.label();
                tr_format!(
                    "{current}
No matching CodeRelay invocation recorded.

Earlier CodeRelay status
{previous}",
                    "{current}
尚无与本次触发匹配的 CodeRelay 调用记录。

先前的 CodeRelay 状态
{previous}"
                )
            }
            None => self.diagnostic_text(cfg),
        };
        if zh() {
            return format!(
                "启用状态：{}\n服务类型：{}\n服务地址：{}\n模型：{}\n接口类型：{}\n超时：{} 毫秒{}\n\n{}",
                if cfg.enabled {
                    "已启用"
                } else {
                    "已停用"
                },
                cfg.backend.label(),
                cfg.endpoint,
                cfg.model,
                cfg.api.as_str(),
                cfg.timeout_ms,
                self.last_error
                    .as_ref()
                    .map(|error| format!("\n最近错误：{error}"))
                    .unwrap_or_default(),
                diagnostic,
            );
        }
        let trigger = match cfg.trigger {
            config::Trigger::Smart => "smart",
            config::Trigger::LineEnd => "line-end",
            config::Trigger::BeforePunctuation => "before-punctuation",
            config::Trigger::Always => "always",
        };
        let fim = cfg.fim.resolve(&cfg.model).as_str();
        let mut lines = vec![
            format!("Enabled: {}", if cfg.enabled { "yes" } else { "no" }),
            format!("Backend: {}", cfg.backend.label()),
            format!("Endpoint: {}", cfg.endpoint),
            format!("Model: {}", cfg.model),
            format!("API: {}", cfg.api.as_str()),
            format!("Trigger: {trigger}"),
            format!("FIM: {fim}"),
            format!("Context: {} / {} chars", cfg.prefix_chars, cfg.suffix_chars),
            format!(
                "Languages: {}",
                if cfg.languages.is_empty() {
                    "all".to_owned()
                } else {
                    cfg.languages.join(", ")
                }
            ),
            format!("Timeout: {} ms", cfg.timeout_ms),
        ];
        if let Some(error) = &self.last_error {
            lines.push(format!("Last error: {error}"));
        }
        lines.push(diagnostic);
        lines.join("\n")
    }
}

impl AiCompletion {
    fn request_text(
        &mut self,
        cfg: &Config,
        system: &str,
        user: &str,
        progress_title: &str,
    ) -> Result<String, Error> {
        let report = |failure: Failure| Error::Invalid(failure.hint(cfg));
        self.check_rate_limit(cfg).map_err(report)?;
        let prefer_chat = self
            .chat_route_until
            .is_some_and(|until| Instant::now() < until);
        let (kind, response) = send(
            cfg,
            prefer_chat,
            |kind| backend::instruction_request(cfg, system, user, kind),
            || Some(host::begin_task(progress_title, false)),
            |request| fetch(cfg, request),
        )
        .map_err(report)?;
        let response = response.map_err(|error| {
            Failure::from_error(error, cfg)
                .map(report)
                .unwrap_or(Error::Cancelled)
        })?;
        if response.status != 200 {
            self.observe_rate_limit(cfg, &response);
            return Err(report(Failure::from_response(&response, cfg)));
        }
        backend::complete_response_text(&response.text(), kind).map_err(report)
    }

    fn generate_fix(
        &mut self,
        cfg: &Config,
        doc: &Document,
        action: &CodeAction,
    ) -> Result<CodeAction, Error> {
        if !cfg.enabled || !prompt::eligible(doc, cfg) {
            return Err(Error::Invalid(
                tr(
                    "CodeRelay is disabled for this file.",
                    "此文件已禁用 CodeRelay。",
                )
                .into(),
            ));
        }
        let stale = || {
            Error::Invalid(
                tr(
                    "Reopen the lightbulb to fix the current code.",
                    "请重新打开灯泡菜单，修复当前代码。",
                )
                .into(),
            )
        };
        let line = quickfix::target_line(action).ok_or_else(stale)?;
        let fix =
            quickfix::prepare(doc, action, self.problems.on_line(doc, line)).ok_or_else(stale)?;
        let text = self.request_text(
            cfg,
            &fix.system,
            &fix.user,
            tr("CodeRelay: generating fix", "CodeRelay：正在生成修复"),
        )?;
        fix.resolve(doc, &text).ok_or_else(|| Error::Invalid(tr("The model returned edits that could not be verified against the selected code.", "模型返回的修改与选中代码无法核对，本次修复未应用。").into()))
    }
}

impl Providers for AiCompletion {
    fn code_actions(&mut self, doc: &Document, selection: Range) -> Vec<CodeAction> {
        let cfg = self.config();
        if !cfg.enabled || !prompt::eligible(doc, &cfg) {
            return Vec::new();
        }
        let diagnostics = self.problems.on_line(doc, selection.start.line);
        quickfix::offer(doc, selection, diagnostics)
    }

    fn resolve_code_action(
        &mut self,
        doc: &Document,
        action: CodeAction,
    ) -> Result<CodeAction, Error> {
        let cfg = self.config();
        self.generate_fix(&cfg, doc, &action)
    }

    fn inline_completion(&mut self, doc: &Document, at: Position) -> Option<InlineSuggestion> {
        self.last_request_key = host::setting(inline_diagnostic::REQUEST_SETTING)
            .as_deref()
            .and_then(inline_diagnostic::RequestKey::parse);
        if !self.logged_call {
            self.logged_call = true;
            host::log(
                LogLevel::Info,
                &format!(
                    "OpenIDEA CodeRelay: provider called for {} at {}:{}",
                    doc.path, at.line, at.character
                ),
            );
        }
        let cfg = self.config();
        if !cfg.enabled {
            self.record_completion(CompletionOutcome::Disabled, &cfg);
            return None;
        }
        if self.rate_limit_remaining(&cfg).is_some() {
            self.record_completion(CompletionOutcome::RateLimitCooldown, &cfg);
            return None;
        }
        if self.retry_after.is_some_and(|at| Instant::now() < at) {
            self.record_completion(CompletionOutcome::RetryCooldown, &cfg);
            return None;
        }
        let mut prompt = match prompt::build(doc, at, &cfg) {
            Ok(prompt) => prompt,
            Err(reason) => {
                let outcome = CompletionOutcome::Skipped(reason);
                if !self.logged_skip {
                    self.logged_skip = true;
                    host::log(
                        LogLevel::Info,
                        &format!("OpenIDEA CodeRelay: {}", outcome.label()),
                    );
                }
                self.record_completion(outcome, &cfg);
                return None;
            }
        };
        prompt.related_snippets = self.related.snippets(doc, at, &cfg);
        let key = context_key(&cfg, &prompt);
        if let Some(entry) = &self.cached
            && entry.key == key
            && (entry.text.is_some() || entry.received.elapsed() < EMPTY_COMPLETION_TTL)
        {
            let cached = entry.text.clone();
            let outcome = if cached.is_some() {
                CompletionOutcome::CachedSuggestion
            } else {
                CompletionOutcome::CachedEmpty
            };
            self.record_completion(outcome, &cfg);
            return cached.map(|insert_text| InlineSuggestion {
                insert_text,
                replace: None,
            });
        }

        let result = self.send(&cfg, &prompt, true);
        match result {
            Ok(CompletionResponse::Text(raw)) => {
                let text = raw.and_then(|raw| postprocess::clean(&raw, &prompt, cfg.max_lines));
                self.cached = Some(CachedCompletion {
                    key,
                    text: text.clone(),
                    received: Instant::now(),
                });
                let outcome = if text.is_some() {
                    CompletionOutcome::Suggestion
                } else {
                    CompletionOutcome::Empty
                };
                self.success(&cfg, outcome);
                if !self.logged_result {
                    self.logged_result = true;
                    let message = match &text {
                        Some(text) => format!(
                            "OpenIDEA CodeRelay: suggestion ({} chars)",
                            text.chars().count()
                        ),
                        None => "OpenIDEA CodeRelay: the model returned no suggestion".into(),
                    };
                    host::log(LogLevel::Info, &message);
                }
                text.map(|insert_text| InlineSuggestion {
                    insert_text,
                    replace: None,
                })
            }
            Ok(CompletionResponse::Cancelled) => {
                self.last_completion = CompletionOutcome::Cancelled;
                self.refresh_status_with(&cfg);
                None
            }
            Ok(CompletionResponse::Failed(failure)) => {
                self.cached = None;
                self.report_completion_failure(failure, &cfg);
                None
            }
            Err(failure) => {
                self.report_completion_failure(failure, &cfg);
                None
            }
        }
    }
}

impl Plugin for AiCompletion {
    fn activate(&mut self, ctx: &Context) -> Result<(), Error> {
        let _ = host::subscribe(EventKind::SettingsChanged);
        let focused = host::subscribe(EventKind::EditorFocused).is_ok();
        self.related_events = self.problems.subscribe(ctx) && focused;
        let cfg = self.config();
        host::log(
            LogLevel::Info,
            &format!(
                "OpenIDEA CodeRelay: active (enabled={}, backend={}, model={}, trigger={:?})",
                cfg.enabled,
                cfg.backend.label(),
                cfg.model,
                cfg.trigger
            ),
        );
        self.refresh_status_with(&cfg);
        Ok(())
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        self.problems.handle_events(events, ctx);
        if self.recent_sources.as_ref().is_some_and(|recent| {
            events.iter().any(
                |event| matches!(event, Event::ProjectClosed(root) if root == &recent.project_root),
            )
        }) {
            self.recent_sources = None;
        }
        if events
            .iter()
            .any(|event| matches!(event, Event::EditorFocused(_)))
        {
            host::refresh_view("ask");
            host::refresh_view("preview");
        }
        let settings_changed = events
            .iter()
            .any(|event| matches!(event, Event::Other { kind, .. } if kind == "settings-changed"));
        if settings_changed {
            self.related = related::RelatedCache::default();
            self.invalidate();
            self.refresh_status();
        }
        let cfg = self.config();
        self.track_recent_change(events, ctx, &cfg);
        self.related
            .handle_events(events, ctx, &cfg, self.related_events);
        if cfg.enabled
            && self.last_error_kind.is_some()
            && events.iter().any(|event| matches!(event, Event::Scheduled))
            && self.rate_limit_remaining(&cfg).is_none()
            && self.retry_after.is_none_or(|at| Instant::now() >= at)
        {
            let _ = self.test_connection(&cfg, false);
        }
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "recent-sources" | "clear-recent-sources" => {
                let root = ctx.project().and_then(|project| project.root().ok());
                let recent = self
                    .recent_sources
                    .as_ref()
                    .filter(|recent| Some(&recent.project_root) == root.as_ref());
                let message = match recent {
                    Some(_) if id == "clear-recent-sources" => {
                        self.recent_sources = None;
                        tr(
                            "Recent source filenames cleared.",
                            "已清除最近的来源文件名。",
                        )
                        .into()
                    }
                    Some(recent) if !recent.names.is_empty() => format!(
                        "{}\n{}",
                        tr(
                            "Files used in the last confirmed inline request",
                            "最近一次已确认的行内补全请求使用的文件"
                        ),
                        recent.names.join("\n")
                    ),
                    _ => tr(
                        "No recent source filenames for this project.",
                        "当前项目暂无最近的来源文件名。",
                    )
                    .into(),
                };
                Ok(Some(message))
            }
            "toggle" => {
                let cfg = self.config();
                let next = cfg.set_enabled(!cfg.enabled)?;
                let message = if next.enabled {
                    tr("OpenIDEA CodeRelay is on.", "OpenIDEA CodeRelay 已启用。")
                } else {
                    tr("OpenIDEA CodeRelay is off.", "OpenIDEA CodeRelay 已停用。")
                };
                host::log(LogLevel::Info, &format!("OpenIDEA CodeRelay: {message}"));
                self.related = related::RelatedCache::default();
                self.recent_sources = None;
                self.cfg = Some(Rc::new(next));
                self.last_error = None;
                self.last_error_kind = None;
                self.cached = None;
                self.retry_after = None;
                self.last_completion = CompletionOutcome::Pending;
                self.last_request_ms = None;
                self.last_request_key = None;
                self.refresh_status();
                host::notify(NotificationLevel::Info, "OpenIDEA CodeRelay", message);
                Ok(Some(message.to_owned()))
            }
            "test" => {
                let cfg = self.config();
                self.retry_after = None;
                self.cached = None;
                self.test_connection(&cfg, true).map(Some)
            }
            "select-model" => {
                let cfg = self.config();
                self.select_model(&cfg)
            }
            "status" => {
                let cfg = self.config();
                let editor = arg.and_then(inline_diagnostic::EditorDiagnostic::parse);
                let message = self.status_text_with_editor(&cfg, editor.as_ref());
                self.notify_output(NotificationLevel::Info, &message);
                Ok(Some(message))
            }
            "setup" => {
                let cfg = self.config();
                let message = if zh() {
                    format!(
                        "在设置中启用编辑器的行内补全，然后打开「插件 → OpenIDEA CodeRelay」。填写服务地址和模型，应用设置并授权域名。使用自定义服务时，到 CodeRelay 侧栏的设置标签为当前 HTTPS 地址保存密钥；服务不要求鉴权时，在插件设置中选择无密钥。\n\n当前：{} · {}\n{}",
                        cfg.backend.label(),
                        cfg.model,
                        cfg.endpoint
                    )
                } else {
                    format!(
                        "1. Open Settings › Editor › General › Inline Completion and enable it.\n\
                     2. Open Settings › Plugins › OpenIDEA CodeRelay.\n\
                     3. Choose the backend: Ollama, OpenAI or Custom.\n\
                     4. Ollama: `ollama serve` and `ollama pull {}`.\n\
                     5. Set the endpoint and model, then apply the value to approve the host.\n\
                     6. In the CodeRelay sidebar Settings, save a key for the current custom HTTPS address. If the service does not require authentication, select No key in plugin settings.\n\
                     7. Enter your model ID in Settings. Or choose “Switch model” from the AI status menu.\n\
                     8. Run “OpenIDEA CodeRelay: Test Connection”.\n\n\
                     Current: {} · {}\n{}",
                        cfg.model,
                        cfg.backend.label(),
                        cfg.model,
                        cfg.endpoint
                    )
                };
                self.notify_output(NotificationLevel::Info, &message);
                Ok(Some(message))
            }
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }
}

fn short_model(model: &str) -> String {
    let mut short: String = model.chars().take(20).collect();
    if model.chars().count() > 20 {
        short.push('…');
    }
    short
}

register_plugin!(AiCompletion, providers, views);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::HttpResponse;
    use openidea_plugin::host::storage;
    use openidea_plugin::mock::MockHost;

    fn doc(text: &str) -> Document {
        Document {
            path: "/p/a.rs".into(),
            language: "rust".into(),
            version: 1,
            text: text.into(),
        }
    }

    fn host(capabilities: &[&str]) -> MockHost {
        let mut caps: Vec<&str> = capabilities.to_vec();
        if !caps.contains(&"storage") {
            caps.push("storage");
        }
        let host = MockHost::install().with_capabilities(&caps);
        host.set_setting("backend", "\"ollama\"");
        host.set_setting("endpoint", "\"http://localhost:11434\"");
        host.set_setting("model", "\"qwen2.5-coder:1.5b\"");
        host.set_setting("trigger", "\"before-punctuation\"");
        host.set_setting("fim", "\"none\"");
        host.set_setting("maxTokens", "64");
        host.set_setting("maxLines", "2");
        host.set_setting("timeoutMs", "4000");
        host.set_setting("skipGlobs", "[]");
        host
    }

    #[test]
    fn typescript_object_continues_on_an_indented_line_without_a_comment() {
        let host = host(&["events", "net:localhost"]);
        host.set_setting("api", "\"chat\"");
        host.set_setting("trigger", "\"smart\"");
        host.on_fetch(|req| {
            let body: serde_json::Value = serde_json::from_slice(req.body.as_ref().unwrap()).unwrap();
            let context = body["messages"][1]["content"].as_str().unwrap();
            assert!(context.contains("sibling entry"));
            assert!(context.contains("    <CURSOR>\r\n};"));
            Ok(HttpResponse { status: 200, headers: vec![], body: serde_json::json!({"choices":[{"message":{"content":"\n    japanese: \"ja\",\n};"}}]}).to_string().into_bytes() })
        });
        let doc = Document {
            path: "/p/languages.ts".into(),
            language: "typescript".into(),
            version: 2,
            text: "const aliases = {\r\n    english: \"en\",\r\n    \r\n};".into(),
        };
        let suggestion = AiCompletion::default()
            .inline_completion(&doc, Position::new(2, 4))
            .unwrap();
        assert_eq!(suggestion.insert_text, "japanese: \"ja\",");
    }

    #[test]
    fn related_tab_edit_close_and_opt_out_change_the_next_inline_request() {
        for api in ["chat", "completions"] {
            let host = host(&["events", "net:localhost", "project.read"]);
            host.set_project_root(Some("/p"));
            let sources = |plugin: &mut AiCompletion| {
                plugin
                    .run_command("recent-sources", &host.invocation(), None)
                    .unwrap()
                    .unwrap()
            };
            host.set_setting("api", &serde_json::json!(api).to_string());
            host.on_fetch(|_| {
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: br#"{"choices":[{"text":"", "message":{"content":""}}]}"#.to_vec(),
                })
            });
            let page = Document {
                path: "/p/Page.tsx".into(),
                language: "typescriptreact".into(),
                version: 1,
                text: "import { getUser } from './api';\ngetUser(".into(),
            };
            let mut api_doc = Document {
                path: "/p/api.ts".into(),
                language: "typescript".into(),
                version: 1,
                text: "export function getUser(oldId: number) {}".into(),
            };
            let css = Document {
                path: "/p/style.css".into(),
                language: "css".into(),
                version: 1,
                text: ".unrelated_sidebar { color: red; }".into(),
            };
            let mut plugin = AiCompletion::default();
            let cfg = plugin.config();
            let complete = |plugin: &mut AiCompletion| {
                assert!(
                    plugin
                        .inline_completion(&page, Position::new(1, 8))
                        .is_none()
                );
                let requests = host.requests();
                String::from_utf8(requests.last().unwrap().body.clone().unwrap()).unwrap()
            };
            plugin.related.set_open_documents(
                "/p",
                &[page.clone(), api_doc.clone(), css.clone()],
                &cfg,
            );
            let empty = sources(&mut plugin);
            let initial = complete(&mut plugin);
            assert_eq!(
                sources(&mut plugin).lines().skip(1).collect::<Vec<_>>(),
                ["Page.tsx", "api.ts"]
            );
            host.set_project_root(Some("/other"));
            assert_eq!(sources(&mut plugin), empty);
            plugin
                .run_command("clear-recent-sources", &host.invocation(), None)
                .unwrap();
            host.set_project_root(Some("/p"));
            assert!(sources(&mut plugin).ends_with("api.ts"));
            plugin
                .run_command("clear-recent-sources", &host.invocation(), None)
                .unwrap();
            assert!(initial.contains("oldId"));
            assert!(!initial.contains("unrelated_sidebar"));
            complete(&mut plugin);
            assert_eq!(host.requests().len(), 1);
            assert_eq!(sources(&mut plugin), empty);
            api_doc.version += 1;
            api_doc.text = api_doc.text.replace("oldId", "userName");
            plugin.related.set_open_documents(
                "/p",
                &[page.clone(), api_doc.clone(), css.clone()],
                &cfg,
            );
            let edited = complete(&mut plugin);
            assert!(edited.contains("userName") && !edited.contains("oldId"));
            plugin
                .related
                .set_open_documents("/p", &[page.clone(), css.clone()], &cfg);
            let local_only = complete(&mut plugin);
            assert!(!local_only.contains("userName"));
            plugin
                .related
                .set_open_documents("/p", &[page.clone(), api_doc, css], &cfg);
            host.set_setting("relatedTabs", "false");
            plugin.handle_events(
                &[Event::Other {
                    kind: "settings-changed".into(),
                    data: "{}".into(),
                }],
                &host.invocation(),
            );
            assert_eq!(sources(&mut plugin), empty);
            assert_eq!(complete(&mut plugin), local_only);
            assert_eq!(
                sources(&mut plugin).lines().skip(1).collect::<Vec<_>>(),
                ["Page.tsx"]
            );
            assert_eq!(host.requests().len(), 4);
        }
    }

    #[test]
    fn lightbulb_defers_the_model_and_returns_one_file_edit_batch() {
        use openidea_plugin::views::{ViewEvent, Views};
        let host = host(&[
            "events",
            "editor.read",
            "editor.write",
            "project.read",
            "net:localhost",
        ]);
        let old = r#"<a href="/test" aria-current="page">测试</a>"#;
        let new = r#"<Link href="/test" aria-current="page">测试</Link>"#;
        let header = "import React from 'react';";
        let mut document = Document {
            path: "/project/Page.tsx".into(),
            language: "typescriptreact".into(),
            version: 0,
            text: format!("{header}\nexport const nav = <>\n<a href=\"/\">首页</a>\n{old}\n</>;\n"),
        };
        host.open_editor(
            &document.path,
            &document.language,
            &document.text,
            &[(3, 4, 3, 4)],
        );
        document.version = host.editor_version();
        let mut plugin = AiCompletion::default();
        plugin.activate(&host.context("test")).unwrap();
        let mut problem = openidea_plugin::Diagnostic::new(
            Range::new(Position::new(3, 0), Position::new(3, 9)),
            openidea_plugin::Severity::Warning,
            "Use next/link for internal pages.",
        );
        problem.code = Some("@next/next/no-html-link-for-pages".into());
        openidea_plugin::host::publish_diagnostics(&document.path, &[problem]).unwrap();
        plugin.handle_events(
            &[Event::Other {
                kind: "problems-changed".into(),
                data: "{}".into(),
            }],
            &host.invocation(),
        );
        let selection = Range {
            start: Position::new(3, 4),
            end: Position::new(3, 4),
        };
        let action = plugin.code_actions(&document, selection).pop().unwrap();
        assert_eq!(action.title, quickfix::DIAGNOSTIC_TITLE);
        assert!(action.edits.is_empty());
        let mut changed = document.clone();
        changed.version += 1;
        assert!(
            plugin
                .resolve_code_action(&changed, action.clone())
                .is_err()
        );
        assert!(host.requests().is_empty());
        host.on_fetch(move |_| {
            let edits = serde_json::json!({"edits":[{"old":old,"new":new},{"old":header,"new":format!("{header}\nimport Link from 'next/link';")}]});
            Ok(HttpResponse { status: 200, headers: vec![], body: serde_json::to_vec(&serde_json::json!({"choices":[{"text":edits.to_string(),"finish_reason":"stop"}]})).unwrap() })
        });
        let resolved = plugin.resolve_code_action(&document, action).unwrap();
        assert_eq!(resolved.edits.len(), 1);
        assert_eq!(resolved.edits[0].0, document.path);
        assert_eq!(resolved.edits[0].1.len(), 2);
        assert_eq!(host.requests().len(), 1);
        assert!(host.tasks()[0].ended);

        let ctx = host.invocation();
        for id in ["generate", "discard", "generate"] {
            plugin.render("preview", None, &ctx).unwrap();
            plugin
                .handle("preview", ViewEvent::Button(id.into()), &ctx)
                .unwrap();
            assert_eq!(host.editor_text(), document.text);
        }
        plugin
            .handle("preview", ViewEvent::Button("apply".into()), &ctx)
            .unwrap();
        assert_eq!(
            host.editor_text(),
            document
                .text
                .replace(old, new)
                .replace(header, &format!("{header}\nimport Link from 'next/link';"))
        );
        assert_eq!(host.requests().len(), 3);
    }

    #[test]
    fn lightbulb_respects_file_filters_cancellation_and_endpoint_cooldown() {
        let host = host(&["net:localhost"]);
        host.set_setting("skipGlobs", r#"["*.key"]"#);
        let mut plugin = AiCompletion::default();
        let mut document = doc("const n = 1");
        let at = Position::new(0, 1);
        let selection = Range::new(at, at);
        document.path = "/project/private.key".into();
        assert!(plugin.code_actions(&document, selection).is_empty());
        document.path = "/project/index.ts".into();
        let action = plugin.code_actions(&document, selection).pop().unwrap();
        host.on_fetch(|_| Err(Error::Cancelled));
        assert!(matches!(
            plugin.resolve_code_action(&document, action.clone()),
            Err(Error::Cancelled)
        ));
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 429,
                headers: vec![],
                body: vec![],
            })
        });
        assert!(
            plugin
                .resolve_code_action(&document, action.clone())
                .is_err()
        );
        assert!(plugin.resolve_code_action(&document, action).is_err());
        assert_eq!(host.requests().len(), 2);
        assert!(host.tasks().iter().all(|task| task.ended));
    }

    #[test]
    fn tsx_comment_on_the_previous_line_returns_a_single_multiline_insertion() {
        let host = MockHost::install().with_capabilities(&["events", "storage", "net:localhost"]);
        let component = "export default function Page() {
  return (
    <main>
      你好
    </main>
  );
}";
        host.on_fetch(move |request| {
            let body: serde_json::Value =
                serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body["max_tokens"], 192);
            assert!(
                body["prompt"]
                    .as_str()
                    .unwrap()
                    .contains("// 写一个简单的页面")
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: serde_json::to_vec(&serde_json::json!({"choices": [{"text": format!("

{component}")}]}))
                .unwrap(),
            })
        });
        let document = Document {
            path: "/project/Page.tsx".into(),
            language: "typescriptreact".into(),
            version: 1,
            text: "// 写一个简单的页面

"
            .into(),
        };
        let mut plugin = AiCompletion::default();
        let suggestion = plugin
            .inline_completion(&document, Position::new(2, 0))
            .unwrap();
        assert!(suggestion.replace.is_none());
        assert_eq!(
            format!("{}{}", document.text, suggestion.insert_text),
            format!(
                "// 写一个简单的页面

{component}"
            )
        );
        assert_eq!(host.tasks().len(), 1);
        assert!(host.tasks()[0].ended);
        assert!(host.status_items()[STATUS_ID].text.ends_with("ready"));
    }

    #[test]
    fn strips_an_echoed_suffix_and_keeps_the_suggestion() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|request| {
            let body: serde_json::Value =
                serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
            assert_eq!(body["suffix"], "\n}\n");
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"a + b\n}"}]}"#.to_vec(),
            })
        });
        let suggestion = AiCompletion::default()
            .inline_completion(
                &doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n"),
                Position::new(1, 4),
            )
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
        assert_eq!(
            host.requests()[0].url,
            "http://localhost:11434/v1/completions"
        );
    }

    #[test]
    fn toggle_is_kept_in_storage() {
        let host = host(&["events", "storage"]);
        let mut plugin = AiCompletion::default();
        plugin
            .run_command("toggle", &host.invocation(), None)
            .unwrap();
        assert_eq!(storage::get("enabled").unwrap().as_deref(), Some("false"));
        assert_eq!(
            host.status_items()[STATUS_ID].text,
            "AI: qwen2.5-coder:1.5b · off"
        );
        let suggestion = plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        assert!(suggestion.is_none());

        plugin
            .run_command("toggle", &host.invocation(), None)
            .unwrap();
        assert_eq!(storage::get("enabled").unwrap().as_deref(), Some("true"));
        assert!(host.status_items()[STATUS_ID].text.starts_with("AI: "));
        assert_ne!(
            host.status_items()[STATUS_ID].text,
            "AI: qwen2.5-coder:1.5b · off"
        );
    }

    #[test]
    fn a_missing_model_is_explained_once() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 404,
                headers: vec![],
                body: br#"{"error":"model 'qwen2.5-coder:1.5b' not found"}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_none()
        );
        assert!(
            plugin
                .last_error
                .as_deref()
                .unwrap()
                .contains("ollama pull")
        );
        assert_eq!(plugin.last_error_kind, Some(FailureKind::ModelMissing));
        assert!(
            plugin
                .inline_completion(&doc("let y = "), Position::new(0, 8))
                .is_none()
        );
        assert!(
            plugin
                .last_error
                .as_deref()
                .unwrap()
                .contains("ollama pull")
        );
    }

    #[test]
    fn openai_key_stays_at_openai() {
        let host = host(&["events", "net:api.openai.com", "net:localhost", "secrets"]);
        host.set_secret("api-key", "sk-test");
        host.set_setting("backend", "\"openai\"");
        host.set_setting("endpoint", "\"https://api.openai.com\"");
        host.set_setting("model", "\"gpt-3.5-turbo-instruct\"");
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_some()
        );
        assert!(
            host.requests()[0]
                .headers
                .contains(&("Authorization".into(), "Bearer sk-test".into()))
        );

        host.set_setting("backend", "\"custom\"");
        host.set_setting("customAuth", r#""no-key""#);
        host.set_setting("endpoint", "\"https://localhost:9999\"");
        plugin.invalidate();
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let _ = plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        let sent = &host.requests()[1];
        assert!(!sent.headers.iter().any(|(name, _)| name == "Authorization"));
    }

    #[test]
    fn status_text_names_the_backend_and_model() {
        let _host = host(&["events", "storage"]);
        let plugin = AiCompletion::default();
        let cfg = Config::load();
        let text = plugin.status_text(&cfg);
        assert!(text.contains("Backend: Ollama"));
        assert!(text.contains("qwen2.5-coder:1.5b"));
        assert!(text.contains("API: auto"));
        assert!(text.contains("Languages: all"));
    }

    #[test]
    fn recent_sources_require_a_confirmed_inline_request() {
        let denied = host(&["project.read"]);
        denied.set_project_root(Some("/p"));
        let mut plugin = AiCompletion::default();
        let document = doc("let private_value = ");
        let at = Position::new(0, 20);
        assert!(plugin.inline_completion(&document, at).is_none());
        assert!(denied.requests().is_empty());
        assert!(plugin.recent_sources.is_none());
        drop(denied);

        let host = host(&["net:localhost", "project.read"]);
        host.set_project_root(Some("/p"));
        host.set_locale("zh-CN");
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 503,
                headers: vec![],
                body: b"private response".to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let _ = plugin.run_command("test", &host.invocation(), None);
        assert_eq!(host.requests().len(), 1);
        assert!(plugin.recent_sources.is_none());
        assert!(plugin.inline_completion(&document, at).is_none());
        assert_eq!(host.requests().len(), 2);
        let text = plugin
            .run_command("recent-sources", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert_eq!(text, "最近一次已确认的行内补全请求使用的文件\na.rs");
        plugin.handle_events(&[Event::ProjectClosed("/p".into())], &host.invocation());
        assert!(plugin.recent_sources.is_none());
    }

    #[test]
    fn retrying_an_empty_blank_line_can_get_a_suggestion_without_typing() {
        let host = host(&["events", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        let doc = doc("fn run() {\n    \n}");
        let at = Position::new(1, 4);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":""}]}"#.to_vec(),
            })
        });
        assert!(plugin.inline_completion(&doc, at).is_none());
        assert!(plugin.inline_completion(&doc, at).is_none());
        assert_eq!(host.requests().len(), 1);
        plugin.cached.as_mut().unwrap().received -= EMPTY_COMPLETION_TTL;
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"work();"}]}"#.to_vec(),
            })
        });
        assert_eq!(
            plugin.inline_completion(&doc, at).unwrap().insert_text,
            "work();"
        );
        plugin.cached.as_mut().unwrap().received -= EMPTY_COMPLETION_TTL;
        assert_eq!(
            plugin.inline_completion(&doc, at).unwrap().insert_text,
            "work();"
        );
        assert_eq!(host.requests().len(), 2);
    }

    #[test]
    fn an_identical_context_is_served_from_the_cache() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let first = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        let second = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        assert_eq!(first.insert_text, "x");
        assert_eq!(second.insert_text, "x");
        assert_eq!(host.requests().len(), 1, "the second call used the cache");
        let tasks = host.tasks();
        assert_eq!(tasks.len(), 1);
        assert!(tasks[0].ended);
        assert!(tasks[0].title.contains("qwen2.5-coder:1.5b"));
    }

    #[test]
    fn a_custom_server_falls_back_to_chat_completions() {
        let host = host(&["events", "net:localhost"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("customAuth", r#""no-key""#);
        host.set_setting("endpoint", "\"https://localhost:9999\"");
        host.set_setting("model", "\"gpt-4o-mini\"");
        host.on_fetch(|request| {
            if request.url.ends_with("/v1/completions") {
                Ok(HttpResponse {
                    status: 404,
                    headers: vec![],
                    body: b"{}".to_vec(),
                })
            } else {
                assert!(request.url.ends_with("/v1/chat/completions"));
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: br#"{"choices":[{"message":{"content":"a + b"}}]}"#.to_vec(),
                })
            }
        });
        let mut plugin = AiCompletion::default();
        let suggestion = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
        assert_eq!(host.tasks().len(), 1, "fallback continues the same task");
        assert!(host.tasks()[0].ended);
        assert_eq!(host.requests().len(), 2);
        assert!(host.requests()[1].url.ends_with("/v1/chat/completions"));
        assert!(
            plugin
                .inline_completion(&doc("let y = "), Position::new(0, 8))
                .is_some()
        );
        assert_eq!(host.requests().len(), 3);
        assert!(host.requests()[2].url.ends_with("/v1/chat/completions"));
        plugin.invalidate();
        assert!(
            plugin
                .inline_completion(&doc("let z = "), Position::new(0, 8))
                .is_some()
        );
        assert_eq!(host.requests().len(), 5);
    }

    #[test]
    fn lists_models_for_the_picker() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|request| {
            assert!(request.url.ends_with("/api/tags"));
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"models":[{"name":"qwen2.5-coder:1.5b"},{"name":"codellama:7b"}]}"#
                    .to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let cfg = Config::load();
        let models = plugin.available_models(&cfg).unwrap();
        assert_eq!(models, vec!["codellama:7b", "qwen2.5-coder:1.5b"]);
    }

    #[test]
    fn lists_openai_models_with_the_openai_key() {
        let host = host(&["events", "net:api.openai.com", "secrets"]);
        host.set_secret("api-key", "sk-test");
        host.set_setting("backend", "\"openai\"");
        host.set_setting("endpoint", "\"https://api.openai.com\"");
        host.set_setting("model", "\"gpt-3.5-turbo-instruct\"");
        host.on_fetch(|request| {
            assert!(request.url.ends_with("/v1/models"));
            assert!(
                request
                    .headers
                    .contains(&("Authorization".into(), "Bearer sk-test".into()))
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"data":[{"id":"gpt-4o-mini"},{"id":"gpt-3.5-turbo-instruct"}]}"#
                    .to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let cfg = Config::load();
        let models = plugin.available_models(&cfg).unwrap();
        assert_eq!(models, vec!["gpt-3.5-turbo-instruct", "gpt-4o-mini"]);
    }

    #[test]
    fn switching_models_updates_status_storage_and_the_next_request() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|request| {
            let body = if request.url.ends_with("/api/tags") {
                br#"{"models":[{"name":"alpha"},{"name":"beta"}]}"#.to_vec()
            } else {
                let payload: serde_json::Value =
                    serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
                serde_json::to_vec(&serde_json::json!({"choices": [{"text": payload["model"]}]}))
                    .unwrap()
            };
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body,
            })
        });
        let mut plugin = AiCompletion::default();
        plugin.refresh_status();
        assert!(
            host.status_menu(STATUS_ID)
                .contains(&StatusMenuEntry::action("Switch model", "select-model"))
        );
        for model in ["alpha", "beta"] {
            host.answer_next_prompt(Some(&[model]));
            plugin
                .run_command("select-model", &host.invocation(), None)
                .unwrap();
            assert_eq!(Config::load().model, model);
            assert_eq!(
                host.refreshed_views().last().map(String::as_str),
                Some("settings")
            );
            assert_eq!(host.status_items()[STATUS_ID].text, format!("AI: {model}"));
            let suggestion = plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .unwrap();
            assert_eq!(suggestion.insert_text, model);
        }
        host.answer_next_prompt(None);
        plugin
            .run_command("select-model", &host.invocation(), None)
            .unwrap();
        assert_eq!(plugin.config().model, "beta");
        assert_eq!(Config::load().model, "beta");
        host.set_setting("backend", "\"custom\"");
        assert_eq!(Config::load().model, "qwen2.5-coder:1.5b");
        host.set_setting("backend", "\"ollama\"");
        host.set_setting("endpoint", "\"http://localhost:9999\"");
        assert_eq!(Config::load().model, "qwen2.5-coder:1.5b");
        host.set_setting("endpoint", "\"http://localhost:11434\"");
        host.set_setting("model", "\"manual-model\"");
        assert_eq!(Config::load().model, "manual-model");
    }

    #[test]
    fn sidebar_settings_follow_changes_made_in_native_preferences() {
        use openidea_plugin::views::Views;
        let host = host(&["events"]);
        let mut plugin = AiCompletion::default();
        let ctx = host.invocation();
        assert!(plugin.render("settings", None, &ctx).is_ok());
        host.set_setting("model", "\"new-model\"");
        plugin.handle_events(
            &[Event::Other {
                kind: "settings-changed".into(),
                data: "{}".into(),
            }],
            &ctx,
        );
        let view = plugin.render("settings", None, &ctx).unwrap();
        assert!(format!("{:?}", view.body).contains("new-model"));
        assert!(host.status_items()[STATUS_ID].text.contains("new-model"));
        assert!(host.refreshed_views().iter().any(|id| id == "settings"));
        assert!(host.requests().is_empty());
    }

    #[test]
    fn status_menu_follows_the_ide_locale() {
        let host = host(&["events", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        plugin.last_error_kind = Some(FailureKind::Other);
        host.set_locale("zh-CN");
        plugin.refresh_status();
        assert_eq!(
            host.status_items()[STATUS_ID].text,
            "AI：qwen2.5-coder:1.5b · 错误"
        );
        host.set_locale("en-US");
        plugin.refresh_status();
        assert_eq!(
            host.status_items()[STATUS_ID].text,
            "AI: qwen2.5-coder:1.5b · error"
        );
    }

    #[test]
    fn custom_requests_use_only_the_current_endpoints_key() {
        let host = host(&["net:localhost", "secrets", "storage"]);
        host.set_setting("backend", r#""custom""#);
        let a = "https://localhost:9999/gateway-a";
        let b = "https://localhost:9999/gateway-b";
        let select = |url: &str| {
            host.set_setting("endpoint", &serde_json::json!(url).to_string());
            Config::load()
        };
        host.set_setting("customKeyDestination", &serde_json::json!(a).to_string());
        host::storage::set("custom-key-base-url-v2", a).unwrap();
        host.set_secret("custom-api-key", "legacy-fixture");
        host.set_secret("api-key", "openai-fixture");
        host.on_fetch(|req| {
            let (status, body): (u16, &[u8]) = if req.url.ends_with("/v1/models") {
                (200, br#"{"data":[{"id":"relay"}]}"#)
            } else if req.url.ends_with("/v1/chat/completions") {
                (200, br#"{"choices":[{"message":{"content":"example"}}]}"#)
            } else {
                (404, b"{}")
            };
            Ok(HttpResponse {
                status,
                headers: vec![],
                body: body.to_vec(),
            })
        });
        let blocked = |cfg: &Config| {
            let mut plugin = AiCompletion::default();
            let before = host.requests().len();
            assert!(plugin.available_models(cfg).is_err());
            assert!(plugin.send(cfg, &backend::test_prompt(), false).is_err());
            assert_eq!(host.requests().len(), before);
        };
        let uses = |cfg: &Config, base: &str, key: &str| {
            let mut plugin = AiCompletion::default();
            let before = host.requests().len();
            assert_eq!(plugin.available_models(cfg).unwrap(), ["relay"]);
            assert!(matches!(
                plugin.send(cfg, &backend::test_prompt(), false),
                Ok(CompletionResponse::Text(Some(_)))
            ));
            let requests = host.requests();
            assert_eq!(requests.len(), before + 3);
            for (req, route) in
                requests[before..]
                    .iter()
                    .zip(["models", "completions", "chat/completions"])
            {
                assert_eq!(req.url, format!("{base}/v1/{route}"));
                assert!(
                    req.headers
                        .contains(&("Authorization".into(), format!("Bearer {key}")))
                );
            }
        };
        let cfg = select(a);
        blocked(&cfg);
        let slot_a = backend::CustomKeyEndpoint::for_config(&cfg).unwrap().slot();
        host.set_secret(&slot_a, "fixture-a");
        uses(&cfg, a, "fixture-a");
        let cfg = select(b);
        blocked(&cfg);
        let slot_b = backend::CustomKeyEndpoint::for_config(&cfg).unwrap().slot();
        host.set_secret(&slot_b, "fixture-b");
        uses(&cfg, b, "fixture-b");
        uses(
            &select("HTTPS://LOCALHOST:9999/gateway-a/v1/chat/completions/"),
            a,
            "fixture-a",
        );
        blocked(&select("https://localhost:9998/gateway-a"));
        host.declare_secret(&slot_a);
        host::secret_delete(&slot_a).unwrap();
        blocked(&select(a));
        uses(&select(b), b, "fixture-b");
        // A stored key is unavailable after the user revokes Secrets permission.
        let before = host.requests().len();
        let host = host.with_capabilities(&["net:localhost", "storage"]);
        let cfg = Config::load();
        let mut plugin = AiCompletion::default();
        assert!(plugin.available_models(&cfg).is_err());
        assert!(plugin.send(&cfg, &backend::test_prompt(), false).is_err());
        assert_eq!(host.requests().len(), before);
    }

    #[test]
    fn configured_relay_tests_and_returns_an_inline_suggestion() {
        let host = host(&["events", "net:localhost", "secrets"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("api", "\"chat\"");
        host.set_setting("endpoint", "\"https://localhost:9999/v1\"");
        host.set_setting("model", "\"relay-model\"");
        let slot = backend::CustomKeyEndpoint::for_config(&Config::load())
            .unwrap()
            .slot();
        host.set_secret(&slot, "fixture-key");
        host.on_fetch(|request| {
            assert_eq!(request.url, "https://localhost:9999/v1/chat/completions");
            assert!(
                request
                    .headers
                    .contains(&("Authorization".into(), "Bearer fixture-key".into()))
            );
            let payload: serde_json::Value =
                serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(payload["model"], "relay-model");
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"message":{"content":"42;"}}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let result = plugin
            .run_command("test", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(result.starts_with("Connected. Suggestion:"));
        let suggestion = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        assert_eq!(suggestion.insert_text, "42;");
        assert_eq!(host.requests().len(), 2);
        assert!(
            host.status_items()[STATUS_ID]
                .tooltip
                .as_deref()
                .unwrap()
                .contains("Last inline request:")
        );
    }

    #[test]
    fn test_connection_notifies_with_the_result() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        plugin
            .run_command("test", &host.invocation(), None)
            .unwrap();
        assert!(
            host.notifications_with_actions()
                .iter()
                .any(|n| n.notification.body.contains("Connected. Suggestion: x"))
        );
        let status = host.status_items();
        assert!(
            status[STATUS_ID]
                .tooltip
                .as_deref()
                .unwrap_or_default()
                .contains("Last test")
        );
    }

    #[test]
    fn inline_timeouts_and_recovery_stay_quiet_but_manual_tests_notify() {
        let host = host(&["events", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        host.on_fetch(|_| Err(Error::Failed("request timed out".into())));
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_none()
        );
        assert!(host.tasks()[0].ended);
        assert!(!host.status_items()[STATUS_ID].text.contains("requesting"));
        assert!(host.notifications_with_actions().is_empty());
        assert!(
            host.status_items()[STATUS_ID]
                .tooltip
                .as_deref()
                .unwrap()
                .contains("Last inline completion: Timed out")
        );

        plugin
            .run_command("test", &host.invocation(), None)
            .unwrap();
        assert_eq!(host.notifications_with_actions().len(), 1);

        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"42"}]}"#.to_vec(),
            })
        });
        assert!(
            plugin
                .inline_completion(&doc("let y = "), Position::new(0, 8))
                .is_some()
        );
        assert_eq!(host.notifications_with_actions().len(), 1);
        assert!(
            host.notifications()
                .iter()
                .all(|n| !n.body.contains("responding again"))
        );
    }

    #[test]
    fn inline_rate_limits_stay_quiet_and_pause_requests_until_retry_after() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 429,
                headers: vec![("Retry-After".into(), "120".into())],
                body: b"{}".to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let at = Position::new(0, 8);
        assert!(plugin.inline_completion(&doc("let x = "), at).is_none());
        assert!(host.notifications_with_actions().is_empty());

        let cfg = plugin.config();
        assert!(plugin.rate_limit_remaining(&cfg).unwrap() > Duration::from_secs(60));
        assert!(plugin.status_text(&cfg).contains("Try again in "));
        assert!(
            plugin
                .status_text(&cfg)
                .contains("Last inline completion: Service returned HTTP 429")
        );
        assert!(plugin.inline_completion(&doc("let y = "), at).is_none());
        assert!(
            plugin
                .status_text(&cfg)
                .contains("Last inline completion: Skipped during rate-limit cooldown")
        );
        let test = plugin
            .run_command("test", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(test.contains("HTTP 429"));
        assert_eq!(host.notifications_with_actions().len(), 1);
        assert_eq!(host.requests().len(), 1);

        plugin.rate_limit_until.as_mut().unwrap().1 = Instant::now();
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"42"}]}"#.to_vec(),
            })
        });
        assert!(plugin.inline_completion(&doc("let z = "), at).is_some());
        assert_eq!(host.requests().len(), 2);
        assert_eq!(host.notifications_with_actions().len(), 1);
        assert!(plugin.rate_limit_remaining(&cfg).is_none());
        assert_eq!(plugin.last_error_kind, None);
    }

    #[test]
    fn editor_status_matches_both_window_and_request_and_handles_legacy_hosts() {
        let host = host(&["events", "net:localhost"]);
        host.set_locale("en-US");
        let mut plugin = AiCompletion::default();
        host.set_setting(
            inline_diagnostic::REQUEST_SETTING,
            r#"{"window":"a","request":7}"#,
        );
        plugin.inline_completion(&doc("let x = y"), Position::new(0, 5));
        let status = |plugin: &mut AiCompletion, window: &str, request: u64| {
            let arg = serde_json::json!({"inlineCompletion": {
                "window": window, "request": request, "trigger": "enter", "phase": "empty", "waitMs": 500
            }}).to_string();
            plugin
                .run_command("status", &host.invocation(), Some(&arg))
                .unwrap()
                .unwrap()
        };
        let matched = status(&mut plugin, "a", 7);
        assert!(matched.contains("Editor: Enter"));
        assert!(matched.contains("wait: 500 ms"));
        assert!(matched.contains("Skipped by trigger"));
        assert!(!matched.contains("No matching CodeRelay"));
        assert!(status(&mut plugin, "b", 7).contains("No matching CodeRelay"));
        assert!(status(&mut plugin, "a", 8).contains("No matching CodeRelay"));
        host.set_setting(inline_diagnostic::REQUEST_SETTING, "null");
        plugin.inline_completion(&doc("let x = y"), Position::new(0, 5));
        assert!(status(&mut plugin, "a", 7).contains("No matching CodeRelay"));
        assert!(!status(&mut plugin, "", 7).contains("Editor: Enter"));
    }

    #[test]
    fn completion_diagnostics_are_independent_of_connection_tests() {
        let host = host(&["events", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        host.on_fetch(|_| Err(Error::Failed("request timed out".into())));
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_none()
        );
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        plugin
            .run_command("test", &host.invocation(), None)
            .unwrap();
        let status = host.status_items();
        let tooltip = status[STATUS_ID].tooltip.as_deref().unwrap();
        assert!(!status[STATUS_ID].text.contains("timed out"));
        assert!(plugin.last_error.is_none());
        assert!(tooltip.contains("Last test: Connected"));
        assert!(tooltip.contains("Last inline completion: Timed out"));
        assert!(tooltip.contains("Last inline request:"));
        assert_eq!(host.requests().len(), 2);
        host.set_locale("zh-CN");
        let status = plugin
            .run_command("status", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(status.contains("最近行内补全：请求超时"));
    }

    #[test]
    fn scheduled_recovery_waits_for_rate_limit_then_stops_after_empty_success() {
        let host = host(&["events", "net:localhost"]);
        let mut plugin = AiCompletion::default();
        let tick = |plugin: &mut AiCompletion| {
            plugin.handle_events(&[Event::Scheduled], &host.invocation())
        };
        tick(&mut plugin);
        assert!(host.requests().is_empty());
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 429,
                headers: vec![("Retry-After".into(), "120".into())],
                body: vec![],
            })
        });
        plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        tick(&mut plugin);
        assert_eq!(host.requests().len(), 1);
        assert!(host.status_items()[STATUS_ID].text.contains("rate limited"));
        plugin.rate_limit_until.as_mut().unwrap().1 = Instant::now();
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":""}]}"#.to_vec(),
            })
        });
        tick(&mut plugin);
        tick(&mut plugin);
        assert_eq!(host.requests().len(), 2);
        assert!(!host.status_items()[STATUS_ID].text.contains("rate limited"));
        assert!(plugin.last_error_kind.is_none());
        assert!(host.notifications_with_actions().is_empty());
    }

    #[test]
    fn completion_diagnostics_distinguish_skipped_empty_and_suggestion() {
        let host = host(&["events", "net:localhost"]);
        host.set_setting("skipGlobs", r#"[".env.*"]"#);
        let mut plugin = AiCompletion::default();
        plugin.refresh_status();
        let tooltip = || host.status_items()[STATUS_ID].tooltip.clone().unwrap();
        assert!(tooltip().contains("Waiting for the editor"));
        let mut env = doc("");
        env.path = "/project/.env.development".into();
        assert!(
            plugin
                .inline_completion(&env, Position::new(0, 0))
                .is_none()
        );
        assert!(tooltip().contains("File excluded by .env.*"));
        assert!(
            plugin
                .inline_completion(&doc("let x = y"), Position::new(0, 5))
                .is_none()
        );
        assert!(tooltip().contains("Skipped by trigger"));
        assert!(host.requests().is_empty());

        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":""}]}"#.to_vec(),
            })
        });
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_none()
        );
        assert!(tooltip().contains("Model returned no usable suggestion"));
        assert!(tooltip().contains("Last inline request:"));
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_none()
        );
        assert!(tooltip().contains("No suggestion (cached)"));
        assert!(!tooltip().contains("Last inline request:"));
        assert_eq!(host.requests().len(), 1);
        assert!(
            host.status_items()[STATUS_ID]
                .text
                .ends_with("no suggestion")
        );

        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"42;"}]}"#.to_vec(),
            })
        });
        assert!(
            plugin
                .inline_completion(&doc("let y = "), Position::new(0, 8))
                .is_some()
        );
        assert!(tooltip().contains("Suggestion returned"));
        assert!(
            plugin
                .inline_completion(&doc("let y = "), Position::new(0, 8))
                .is_some()
        );
        assert!(tooltip().contains("Suggestion from cache"));
        assert!(!tooltip().contains("Last inline request:"));
        assert_eq!(host.requests().len(), 2);

        host.on_fetch(|_| Err(Error::Cancelled));
        assert!(
            plugin
                .inline_completion(&doc("let z = "), Position::new(0, 8))
                .is_none()
        );
        assert!(tooltip().contains("Last inline completion: Request cancelled"));
        assert!(tooltip().contains("Last inline request:"));
        assert!(host.status_items()[STATUS_ID].text.ends_with("cancelled"));
        plugin.inline_completion(&doc("let n = "), Position::new(0, 8));
        assert!(host.status_items()[STATUS_ID].text.ends_with("cancelled"));
        assert!(
            plugin
                .inline_completion(&env, Position::new(0, 0))
                .is_none()
        );
        assert!(tooltip().contains("File excluded by .env.*"));
        assert!(!tooltip().contains("Last inline request:"));
        assert!(host.tasks().iter().all(|task| task.ended));
        assert!(host.notifications_with_actions().is_empty());
    }

    #[test]
    fn reports_once_and_sets_the_status_bar() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 404,
                headers: vec![],
                body: br#"{"error":"model 'qwen2.5-coder:1.5b' not found"}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        let status = host.status_items();
        assert_eq!(status[STATUS_ID].text, "AI: qwen2.5-coder:1.5b · error");
        assert_eq!(host.notifications_with_actions().len(), 1);

        plugin.retry_after = None;
        plugin.inline_completion(&doc("let y = "), Position::new(0, 8));
        assert_eq!(
            host.notifications_with_actions().len(),
            1,
            "the same failure kind is not announced twice"
        );
    }
}
