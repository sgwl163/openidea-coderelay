# Add OpenIDEA CodeRelay 0.1.7

## Summary

Adds the first community-registry listing for OpenIDEA CodeRelay, an AI inline-completion and code-fix plugin for Ollama, OpenAI, and compatible endpoints.

[Source at the release tag](https://github.com/sgwl163/openidea-coderelay/tree/v0.1.7) · [GitHub release](https://github.com/sgwl163/openidea-coderelay/releases/tag/v0.1.7) · [Signed package](https://github.com/sgwl163/openidea-coderelay/releases/download/v0.1.7/localdev.relay-completion-0.1.7.oiplugin)

## Files

- `publishers/localdev.toml` registers the `localdev` publisher, owner `sgwl163`, and the public signing key used for the release.
- `plugins/localdev.relay-completion.toml` lists release `0.1.7`, its package URL, and SHA-256.

## Verification

Downloaded the published release asset and verified its SHA-256 against the listing. Checked the `.oiplugin` with the official OpenIDEA `openidea-plugin check` CLI v0.1.63; it passed, and the CLI recognized the WASM component as plugin API 1.18.

The release preserves the installed plugin ID `localdev.relay-completion`. It is signed with a new publisher key because the previous private key was lost; it cannot endorse the replacement key. The public key in `publishers/localdev.toml` matches the v0.1.7 package. Users updating from an earlier signer will be asked to confirm the signer change.

## Permission notes

- Networking is used to contact local Ollama, the OpenAI API, or a user-configured compatible endpoint. The optional HTTP grant is for custom endpoints that do not use TLS; API keys are stored in the host keychain and used only for their intended service.
- Editor and project read grants let the plugin match diagnostics to the current document. The editor write grant is for applying changes the user confirms in the preview. Required event and storage grants track editor and settings changes and retain local plugin preferences.

Although the host classifies `ide.commands` as high risk, this release invokes only the fixed `file.settings` command when the user clicks **Open settings** in the plugin sidebar. It does not use this capability to launch programs or run other IDE commands. Without this optional capability, the user can still use completion and code fixes and can open the plugin settings manually from **Settings → Plugins → OpenIDEA CodeRelay**.

Please confirm that `localdev` is an acceptable publisher prefix for this community listing. If the prefix needs to change, the plugin ID, package signature, and release asset will need to be updated together.

🤖 Generated with [BaoCode](https://baocode.dev)
