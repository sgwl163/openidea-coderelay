# Changelog

## 0.1.8 (candidate)

- Store custom HTTPS API keys in separate host-managed entries scoped to each
  normalized endpoint. Missing endpoint keys fail closed; legacy shared keys are
  not migrated or used. Re-enter keys for each custom service.
- Add an explicit no-key mode for custom services that do not require
  authentication.
- Require OpenIDEA plugin API 1.26 or newer for per-endpoint secret groups.
- Known limitation: the host controls redirects and API 1.26 cannot disable
  same-origin redirects per request. Configure the final, non-redirecting URL;
  path-level isolation across redirects is not guaranteed.

## 0.3.0

- Renamed to **AI Code Completion** for the public marketplace.
- First public signed release.
- `trigger = always` now also completes inside a word.
- The status bar tooltip keeps the last Test Connection result.
- Results and errors are shown as IDE notifications; the separate output panel
  was removed.

## 0.2.0

- Settings page: backend, endpoint, model, API mode, trigger, FIM format,
  token/line limits, timeout, prefix/suffix context, language filter and skip
  globs.
- Status bar item with enable/disable, test connection, model listing and a
  status report; shown at startup.
- Actionable, throttled error notifications (Ollama offline, missing model,
  denied host, 401/403, 429, timeout, context length).
- Test, status and setup results are shown as IDE notifications; per-call
  details stay in the plugin log.
- Custom OpenAI-compatible endpoints, approved through the `endpoint` setting.
- `/v1/chat/completions` fallback and automatic chat for modern OpenAI models.
- One-entry response cache and a short retry cooldown after failures.
- Model listing from Ollama `/api/tags` and OpenAI-compatible `/v1/models`.
- Suffix-echo removal, continuation-line indentation, code-fence stripping.
- Secret/generated-file skip list, separate OpenAI and custom API keys.
- Russian UI catalog for manifest and settings text.
- Verified with `openidea-plugin check` (component API 1.18) and packed as a
  signed `.oiplugin`.
