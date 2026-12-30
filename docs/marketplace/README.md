# OpenIDEA 插件中心提交草稿

这里的两份 TOML 用于社区插件注册表 PR #1203：保留已登记的 v0.1.7，并新增 v0.1.8 候选包记录。签名私钥不在本目录。

## 提交前检查

1. 向维护者确认能否登记 `localdev`。若可用，保留现有插件 ID `localdev.relay-completion`。若必须改前缀，先修改插件 ID 和签名时的发布者，再用新的 GitHub 发行附件重新生成这两份 TOML；不能只改注册表条目。
2. v0.1.8 候选包由 OpenIDEA v0.1.63 官方 CLI 检查通过（WASM 插件 API 1.26）；签名包 SHA-256 为 `b3115da59bf87e663d2a41d3e4748c8e884e08b3ebc677a28ee7e940b162641f`。发行附件上传后再从 GitHub 下载并复核直链和哈希；此项不代表已通过注册表 CI 或 IDE 内安装测试。
3. 核对 [v0.1.8 对应的源码](https://github.com/sgwl163/openidea-coderelay/tree/v0.1.8)及许可，并确保 README 解释权限用途、按地址密钥流程和同源重定向限制。
4. 在现有 PR #1203 中提交清单更新和 v0.1.8 发行链接。不要将本说明或私钥放入注册表。待审核通过、索引同步后，在 IDE 插件市场刷新并验证安装。

## 权限说明草稿

- `events`：监听编辑器与设置事件，触发行内补全并更新插件状态。
- `storage`：保存插件状态和模型选择等本地设置。
- `net:localhost`：连接本机 Ollama；`net:api.openai.com`：连接 OpenAI 官方 API；`net:setting:endpoint` 和 `net.http:setting:endpoint`：访问用户配置的兼容服务，后者用于 HTTP 端点。
- `secrets`：访问用户保存的 API 密钥，用于对应服务的认证。
- `project.read` 和 `editor.read`：读取项目或当前编辑器信息，用于补全上下文以及将诊断与当前文档版本匹配。
- `editor.write`：在用户检查预览并确认后应用代码修改。
- `ide.commands`（高风险、可选）：v0.1.8 仅在用户点击 CodeRelay 侧栏的“打开设置”时调用固定的 `file.settings` 命令。OpenIDEA 将这项权限标为高风险，是因为平台层允许调用更广泛的 IDE 命令；插件不使用它运行终端、启动程序或调用其他 IDE 命令。不授权仍可使用补全和修复，可手动通过 **设置 → 插件 → OpenIDEA CodeRelay** 打开设置。

## 签名变更

v0.1.8 继续使用注册表中已登记的 `localdev` 发布者公钥，与 v0.1.7 保持同一签名者。
