# OpenIDEA CodeRelay

OpenIDEA 的 AI 行内代码补全插件，支持 Ollama、OpenAI 以及兼容 OpenAI API 的自定义服务。GitHub 仓库名为 `openidea-coderelay`。插件 ID 为 `localdev.relay-completion`。本项目基于[上游 openidea-ai-completion v0.3.0](https://github.com/DuraCHYo/openidea-ai-completion/tree/v0.3.0)独立派生；上游归属信息见 [NOTICE](NOTICE)。

## 功能

- 支持 Ollama、OpenAI 和自定义 OpenAI 兼容端点，可使用 completions 或 chat 接口。
- 在编辑器中显示行内灰字建议，支持多行建议和手动触发。
- 从 AI 状态栏菜单切换模型、测试连接和查看状态。
- 支持端点授权、API 密钥发送目标确认、文件过滤及请求超时设置。

## 安装与使用

### 安装插件

如果已有签名的 `.oiplugin` 文件，在 OpenIDEA 中打开 **设置 → 插件 → 从磁盘安装插件**，选择该文件并按提示重启或重新加载插件。安装后确认 **OpenIDEA CodeRelay** 已启用，同时打开编辑器的 **Inline Completion**。

如果要从源码运行开发版，需要 Rust、`wasm32-wasip2` 目标、Git Bash（或等价的 Bash 环境）和 OpenIDEA 插件 API 1.18。以下命令从仓库根目录运行：

```powershell
rustup target add wasm32-wasip2
cargo install --locked --git https://github.com/l0ng-ai/openidea --tag v0.1.55 ide-host --bin openidea-plugin
bash ./build.sh
openidea-plugin link
```

`build.sh` 会运行测试、构建 WebAssembly 组件并写入 `dist/plugin.wasm`；`openidea-plugin link` 会把当前项目链接到本机 OpenIDEA，适合开发和调试。重新编译后再次运行构建和链接命令即可更新插件。

### 第一次使用：Ollama

Ollama 是默认后端，不需要 API 密钥。按以下步骤开始：

1. 安装 Ollama 并确保服务正在运行。若 Ollama 尚未启动，可在一个终端运行 `ollama serve`，再在另一个终端下载默认代码模型：
   ```bash
   ollama pull qwen2.5-coder:1.5b
   ```
2. 打开 **设置 → 插件 → OpenIDEA CodeRelay**。`Backend` 保持为 `ollama`；`Endpoint` 留空时使用 `http://localhost:11434`，`Model` 留空时使用 `qwen2.5-coder:1.5b`。
3. 应用设置，并按 OpenIDEA 的提示允许插件访问本地 Ollama 服务。
4. 点击 AI 状态栏中的 **OpenIDEA CodeRelay**，选择 **测试连接**。测试成功后打开代码文件并继续输入。
5. 生成的建议会以灰色文字显示：按 `Tab` 接受整条建议，按 `Ctrl+→` 接受下一个词；也可以使用状态栏菜单中的 **启用/停用**、**切换模型**、**查看状态** 和 **配置指南**。

### 使用 OpenAI 或其他兼容服务

1. 在插件设置中选择 `Backend`：OpenAI 官方接口选择 `openai`，其他 OpenAI 兼容服务选择 `custom`。
2. 填写 `Endpoint` 并应用设置。可以填写服务根地址，也可以粘贴带 `/v1`、`/v1/completions` 或 `/v1/chat/completions` 的地址，插件会自动规范化路径。
3. 填写 `Model`，或从 AI 状态栏菜单选择 **切换模型**。模型选择会保存在当前后端和服务地址下，并在重启后保留。
4. 使用 OpenAI 时，在插件设置中保存 **OpenAI API key**；使用自定义服务时保存 **Custom endpoint API key**。然后从状态栏菜单选择 **授权 API 密钥发送地址**，核对目标地址后确认。更换自定义服务地址后必须重新确认。
5. `API` 默认使用 `auto`。仅支持 `/v1/completions` 的服务选择 `completions`，仅支持 `/v1/chat/completions` 的服务选择 `chat`。
6. 从状态栏菜单运行 **测试连接**；测试成功后回到编辑器输入代码即可生成行内建议。

### 触发方式和快捷键

默认 `When to suggest` 为 `smart`，会在行尾、空白边界、常见分隔符，以及右侧是空白或闭合标点的位置请求建议。也可以选择 `line-end`（只在行尾）、`before-punctuation`（行尾或闭合标点前）或 `always`（不限位置）。除 `always` 外，光标位于单词中间时不会请求建议。

在 OpenIDEA 0.1.58 IntelliJ Windows 键位中，`Alt+\\` 可手动触发行内补全；如果快捷键不同，请在键位设置中搜索 `Call Inline Completion`。如果没有建议，请依次检查插件和 Inline Completion 是否启用、状态栏中的后端和模型是否正确、服务是否已启动且通过 **测试连接**，以及当前文件是否被语言或文件过滤设置跳过。

## 右侧 CodeRelay 工具窗口

点击 OpenIDEA 右侧工具栏的插件图标（提示文字为 **CodeRelay**）即可打开窗口。三个标签共用同一个入口：

- **CodeRelay**：向当前配置的模型提问。
- **预览**：检查生成的代码修改，确认后再应用。将修改写回编辑器需要可选权限 `editor.write`。
- **设置**：查看当前配置。面板中调用 IDE 命令的操作需要可选权限 `ide.commands`。

## 快速修复

将光标放在问题处或选中代码，打开编辑器的快速修复菜单（IntelliJ 键位为 `Alt+Enter`）。

- **用 CodeRelay 修复此问题**：使用当前文件版本中与目标位置匹配的诊断信息。
- **用 CodeRelay 修复此处代码**：根据选区和附近上下文生成修复。没有选区时使用光标所在行。

CodeRelay 在本地列出操作。选择修复后，插件才会把目标代码、附近上下文和匹配到的诊断信息发送到配置的服务。OpenIDEA 将修复应用到当前文件，可用编辑器的**撤销**（Windows 默认 `Ctrl+Z`）恢复。若生成期间代码发生变动并提示冲突，请重新打开菜单，针对最新内容生成修复。

诊断修复需要在插件权限中同时允许 `project.read` 和 `editor.read`，以便读取问题并核对文档版本。缺少任一权限或没有匹配的诊断时，仍可使用上下文修复和行内补全。两种修复均遵守语言和文件过滤设置。

## 配置自定义服务

1. 将 `Backend` 设为 `custom`，填写 Base URL，应用设置并授权目标域名。
2. 如需鉴权，在插件设置中保存 `Custom endpoint API key`，然后从 AI 状态栏菜单核对并授权密钥的 HTTPS 发送目标。更换服务地址后需重新确认。
3. 根据服务支持情况选择 `API` 模式：`Auto`、`Completions` 或 `Chat`。仅提供 `/v1/chat/completions` 的服务请选择 `Chat`。
4. 从 AI 状态栏菜单切换模型；也可在插件设置的 `Model` 字段指定模型 ID。
5. 使用 AI 状态栏菜单中的「测试连接」验证配置。

## 构建与打包

可运行 `cargo test --locked` 检查代码，运行 `bash ./build.sh` 构建 WebAssembly 插件组件。签名打包步骤和发布注意事项见 [PUBLISHING.md](PUBLISHING.md)。请在仓库之外生成并保管自己的签名密钥，不要使用上游发布者身份或提交密钥。

插件会发送当前文件光标附近的文本。默认跳过 `.env`、密钥文件及常见构建目录；不要对不信任的服务启用工作项目补全。建议使用不需要重定向的最终 HTTPS 地址。OpenIDEA 负责处理 HTTP 重定向，插件只能校验初始请求目标。

## 许可证

本项目采用 [Apache License 2.0](LICENSE)，上游归属与第三方声明见 [NOTICE](NOTICE)。