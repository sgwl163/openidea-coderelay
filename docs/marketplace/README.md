# OpenIDEA 插件中心提交草稿

这里的两份 TOML 来自已经发布的 v0.1.7 安装包，不包含私钥。本目录仅供准备上架，不会自动向社区注册表提交。

## 提交前检查

1. 向维护者确认能否登记 `localdev`。若可用，保留现有插件 ID `localdev.relay-completion`。若必须改前缀，先修改插件 ID 和签名时的发布者，再用新的 GitHub 发行附件重新生成这两份 TOML；不能只改注册表条目。
2. 已从 GitHub Release 下载 v0.1.7 附件，确认 SHA-256 与登记条目一致，并通过 OpenIDEA v0.1.63 官方 CLI 的 `openidea-plugin check`（退出码 0；WASM 插件 API 1.18）。这不代表已通过注册表 CI 或完成 IDE 内安装测试。若更换提交审核的版本，需重新验包并更新附件直链和 SHA-256。
3. 核对 [v0.1.7 对应的源码](https://github.com/sgwl163/openidea-coderelay/tree/v0.1.7)及许可，并确保源码仓库的 README 向审核者逐项解释插件的权限用途。可参考下方说明；如当前工作区与发行内容不同，以实际提交审核的安装包为准。
4. Fork [OpenIDEA 社区插件注册表](https://github.com/l0ng-ai/openidea-plugins)，将本目录下的 `publishers/` 和 `plugins/` 两份文件放在 Fork 的对应目录，再开 PR。不要提交本说明或私钥。待审核通过、索引同步后，在 IDE 插件市场刷新并验证安装。

## 权限说明草稿

- `events`：监听编辑器与设置事件，触发行内补全并更新插件状态。
- `storage`：保存插件状态和模型选择等本地设置。
- `net:localhost`：连接本机 Ollama；`net:api.openai.com`：连接 OpenAI 官方 API；`net:setting:endpoint` 和 `net.http:setting:endpoint`：访问用户配置的兼容服务，后者用于 HTTP 端点。
- `secrets`：访问用户保存的 API 密钥，用于对应服务的认证。
- `project.read` 和 `editor.read`：读取项目或当前编辑器信息，用于补全上下文以及将诊断与当前文档版本匹配。
- `editor.write`：在用户检查预览并确认后应用代码修改。
- `ide.commands`（高风险、可选）：上架候选 v0.1.7 仅在用户点击 CodeRelay 侧栏的“打开设置”时调用 `file.settings`，参数固定为 CodeRelay 的原生设置页。OpenIDEA 将这项权限标为高风险，是因为它在平台层可调用更广泛的 IDE 命令，但本发行版不会用它运行终端、启动程序或执行其他 IDE 命令。不授权也可使用补全和修复，只需通过 **设置 → 插件 → OpenIDEA CodeRelay** 手动打开设置。

## 签名变更

v0.1.7 使用新发布者密钥。旧私钥已丢失，不能为新钥背书。本次草稿只登记实际签发 v0.1.7 的公钥；若维护者需要处理旧公钥的吊销，先在上架沟通中说明，不自行将旧钥加入信任列表。既有用户从旧签名版本更新时应核对发行说明并确认签名者变更。
