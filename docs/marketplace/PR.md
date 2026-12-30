# Update OpenIDEA CodeRelay listing to 0.1.8

## Summary

Updates the CodeRelay community listing with v0.1.8, which addresses the review finding about shared custom-endpoint credentials. Custom HTTPS API keys now use separate host-managed secret entries scoped to each normalized endpoint; missing keys fail closed, and legacy shared keys are neither used nor migrated. Users upgrading must re-enter keys for each custom service. An explicit no-key mode remains available for services that do not require authentication.

[Source at the release tag](https://github.com/sgwl163/openidea-coderelay/tree/v0.1.8) · [GitHub release](https://github.com/sgwl163/openidea-coderelay/releases/tag/v0.1.8) · [Signed package](https://github.com/sgwl163/openidea-coderelay/releases/download/v0.1.8/localdev.relay-completion-0.1.8.oiplugin)

## Registry update

Keep the existing v0.1.7 version entry and add v0.1.8 to `plugins/localdev.relay-completion.toml` with package SHA-256 `b3115da59bf87e663d2a41d3e4748c8e884e08b3ebc677a28ee7e940b162641f`. The publisher key is unchanged.

## Verification

- `cargo fmt --all -- --check` and `cargo test --locked --quiet` pass (92 tests).
- Built the release WebAssembly component for `wasm32-wasip2`.
- Checked both the source directory and signed `.oiplugin` with the official OpenIDEA CLI v0.1.63. It recognized plugin API 1.26, one secret group and two secrets.
- No live model endpoint or user-saved API credential was used for tests.

## Security and permissions

Custom endpoint keys are stored by normalized HTTPS base URL; distinct gateway paths and non-default ports receive distinct entries. API 1.26 still lets the host follow same-origin redirects, and the plugin cannot disable redirects per request. Configure the final, non-redirecting HTTPS URL; key isolation across paths during same-origin redirects is not guaranteed. This limitation is documented and is the subject of upstream OpenIDEA Issue #14674.

Networking is used for local Ollama, OpenAI, or the user-configured compatible endpoint. Editor/project read grants support completion context and diagnostic matching; `editor.write` applies changes the user confirms in preview. `ide.commands` remains optional and is used only for the fixed settings action when requested by the user.

The package retains plugin ID `localdev.relay-completion` and is signed by the same `localdev` key registered in `publishers/localdev.toml`.
