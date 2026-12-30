# OpenIDEA CodeRelay

OpenIDEA 的 AI 行内代码补全插件，支持 Ollama、OpenAI 以及兼容 OpenAI API 的自定义服务。GitHub 仓库名为 `openidea-coderelay`。插件 ID 为 `localdev.relay-completion`。本项目基于[上游 openidea-ai-completion v0.3.0](https://github.com/DuraCHYo/openidea-ai-completion/tree/v0.3.0)独立派生；上游归属信息见 [NOTICE](NOTICE)。

输入代码时，CodeRelay 会在光标后显示灰色补全建议。遇到报错时，可以请求快速修复，在侧栏预览差异后再应用修改。也可以选中一段代码，在侧栏提问，例如“这个条件在哪些情况下会漏掉空数组？”

点击 OpenIDEA 右下角的 **AI** 状态项，就能切换模型、测试连接或暂时停用补全。

![OpenIDEA CodeRelay 的 AI 状态栏菜单，显示测试连接、切换模型和查看状态等操作](docs/screenshots/coderelay-status-menu.png)

## 功能

- 支持 Ollama、OpenAI 和自定义 OpenAI 兼容端点，可使用 completions 或 chat 接口。
- 在编辑器中显示行内灰字建议，支持多行建议和手动触发。
- 从 AI 状态栏菜单切换模型、测试连接和查看状态。
- 开发版按自定义 HTTPS 服务地址分别保存 API 密钥，并支持文件过滤和请求超时设置。

## 安装与使用

### 安装插件

从 [v0.1.8 发行页](https://github.com/sgwl163/openidea-coderelay/releases/tag/v0.1.8) 下载 `.oiplugin` 安装包。v0.1.8 起，自定义 HTTPS 端点的密钥按规范化服务地址分别保存；升级后需为各自定义服务重新录入密钥。请使用最终且不重定向的 HTTPS 地址：API 1.26 宿主会处理重定向，插件不能阻止同源重定向将认证头转向其他路径。安装签名变更时，请核对发行页公布的发布者公钥。

在 OpenIDEA 中打开 **设置 → 插件 → 从磁盘安装插件**，选择该文件并按提示重启或重新加载插件。安装后确认 **OpenIDEA CodeRelay** 已启用，同时打开编辑器的 **Inline Completion**。

如果要从源码运行开发版，需要 Rust、`wasm32-wasip2` 目标、Git Bash（或等价的 Bash 环境）和 OpenIDEA v0.1.63（插件 API 1.26）或更新的兼容版本。以下命令从仓库根目录运行：

```powershell
rustup target add wasm32-wasip2
cargo install --locked --git https://github.com/l0ng-ai/openidea --tag v0.1.63 ide-host --bin openidea-plugin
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
4. 使用 OpenAI 时，在插件设置中保存 **OpenAI API key**；使用自定义服务时，在 **CodeRelay 侧栏 → 设置** 核对当前 HTTPS 地址，再保存该地址的密钥。仅当服务无需鉴权时，在插件设置中将 **自定义服务鉴权** 设为 `no-key`。
5. `API` 默认使用 `auto`。仅支持 `/v1/completions` 的服务选择 `completions`，仅支持 `/v1/chat/completions` 的服务选择 `chat`。
6. 从状态栏菜单运行 **测试连接**；测试成功后回到编辑器输入代码即可生成行内建议。

### 触发方式和快捷键

默认 `When to suggest` 为 `smart`，会在行尾、空白边界、常见分隔符，以及右侧是空白或闭合标点的位置请求建议。也可以选择 `line-end`（只在行尾）、`before-punctuation`（行尾或闭合标点前）或 `always`（不限位置）。除 `always` 外，光标位于单词中间时不会请求建议。

**自动补全的等待时间**由 IDE 控制。在 **设置 → 编辑器 → 常规 → Inline Completion** 中勾选 **Show only when typing pauses for** 可调整等待时间（初始值 500 毫秒）。在 OpenIDEA v0.1.55 中，未勾选时使用 75 毫秒。连续输入或删除会重新计时，停顿后只针对最后的光标位置请求一次。[查看 v0.1.55 的行内补全设置定义](https://github.com/l0ng-ai/openidea/blob/ba880dac06a921162ae71c0f402c3655096bb1c2/src/features/settings/pages/editor/general.tsx#L877-L909)

**手动补全**可在键位设置中搜索 `Call Inline Completion`。OpenIDEA 0.1.58 的 IntelliJ Windows 默认键位为 `Alt+\`。手动命令立即发起请求，显示建议仍需等待服务响应。对 v0.1.55 编辑器调度代码的模拟时钟测试验证了默认和自定义等待时间，以及等待期间手动触发的行为：手动命令会立即发出，之前已排定的自动请求仍可能随后发出并取消尚未完成的请求。插件 API 1.18 只传入文档和光标位置，两种触发方式共用上述位置规则。

OpenIDEA v0.1.55 和 v0.1.58 的原版编辑器都会漏掉普通 Enter 的自动请求。在缩进后的空行可按 `Alt+\` 手动触发。要让 Enter 自动触发，需要在对应版本的 **OpenIDEA 源码根目录**应用补丁并重新构建 IDE。仅重新安装 CodeRelay 插件不会改变编辑器的触发条件。两个版本共用同一份 [换行触发补丁](patches/openidea-enter-inline.patch)，让 Enter 和括号间的自动缩进沿用打字停顿计时，手动触发或离开编辑器会取消排队的请求。模型返回空建议后，插件会在同一位置合并 2 秒内的重复请求；之后再次触发可重新请求。

如果没有建议，打开 **AI → 查看状态**，查看最近一次行内补全。文件过滤会显示命中的规则，例如 `.env.*`；语言限制、光标位置、冷却、超时和模型返回空结果也各有提示。缓存命中会注明是否有可用建议。只有尝试访问服务的调用才显示本次请求耗时，超时也会保留耗时。原版 IDE 上的这条记录来自插件收到的最近一次调用。

要在 v0.1.58 的「查看状态」中看到 Enter、编辑或手动触发、编辑器等待时间及灰字显示结果，请依次应用[换行触发补丁](patches/openidea-enter-inline.patch)、[Windows 手动补全补丁](patches/openidea-0158-manual-inline.patch)和[触发诊断补丁](patches/openidea-0158-inline-diagnostics.patch)，然后构建 IDE。Windows 手动补全补丁也会让 `Alt+\` 在没有建议时显示编辑器提示。编辑器与插件的结果按同一请求关联。

## 右侧 CodeRelay 工具窗口

点击 OpenIDEA 右侧工具栏的插件图标（提示文字为 **CodeRelay**）即可打开窗口。三个标签共用同一个入口：

- **CodeRelay**：向当前配置的模型提问。
- **预览**：检查生成的代码修改，确认后再应用。将修改写回编辑器需要可选权限 `editor.write`。
- **设置**：查看当前模型、服务地址和密钥状态。自定义服务在此按地址保存、替换或删除密钥；OpenAI 的独立密钥仍在原生插件设置中管理；Ollama 不显示密钥入口。**行内补全设置**可以直接打开 IDE 的打字停顿选项。

**高风险权限 `ide.commands`** 只用于响应你在 CodeRelay 侧栏点击的设置按钮，调用 IDE 的 `file.settings` 命令打开插件或行内补全设置页；插件不会借此运行终端、启动程序或执行其他 IDE 命令。OpenIDEA 将此权限标为高风险，是因为该权限在平台层允许调用更广泛的 IDE 命令。拒绝授权后，补全、模型请求和代码修复仍可用；设置页可通过 **设置 → 插件 → OpenIDEA CodeRelay** 手动打开。

在侧栏设置中点击**补全来源**，可以查看当前项目最近一次收到服务响应的行内请求所用的文件名，当前文件排在最前。重复命中缓存时会保留同一条记录。查看来源需要 `project.read` 权限。

### 下一处修改建议

修改函数签名后，打开 **预览 → 下一处修改建议**。例如，给 `loadUser` 增加参数，再把光标移到同一文件的其他行，插件仍会使用刚修改的签名查找调用点。主动选中的文本优先；如果没有有效的编辑记录，则使用光标所在行。每次预览一个目标行的修改前后差异。点击**跳转到此处**定位目标，确认后点击**应用**，也可直接丢弃建议。

点击生成时，配置的服务会收到改动处的代码、标识符，以及候选用法的文件名、行号和代码。候选来自当前文件和符合相关标签页设置的已打开文件。应用前会核对目标文件版本与文本，跨文件建议还会核对来源文件。若代码已变化，请重新生成。

## 快速修复

将光标放在问题处或选中代码，打开编辑器的快速修复菜单（IntelliJ 键位为 `Alt+Enter`）。

- **用 CodeRelay 修复此问题**：使用当前文件版本中与目标位置匹配的诊断信息。
- **用 CodeRelay 修复此处代码**：根据选区和附近上下文生成修复。没有选区时使用光标所在行。

CodeRelay 在本地列出操作。选择修复后，插件才会把目标代码、附近上下文和匹配到的诊断信息发送到配置的服务。OpenIDEA 将修复应用到当前文件，可用编辑器的**撤销**（Windows 默认 `Ctrl+Z`）恢复。若生成期间代码发生变动并提示冲突，请重新打开菜单，针对最新内容生成修复。

诊断修复需要在插件权限中同时允许 `project.read` 和 `editor.read`，以便读取问题并核对文档版本。缺少任一权限或没有匹配的诊断时，仍可使用上下文修复和行内补全。两种修复均遵守语言和文件过滤设置。

## 配置自定义服务

1. 将 `Backend` 设为 `custom`，填写 Base URL，应用设置并授权目标域名。
2. 默认使用 `api-key` 模式：打开 **CodeRelay 侧栏 → 设置**，核对显示的规范化 HTTPS 地址，为该地址保存密钥。没有对应密钥时不发送请求。HTTP 仅在明确选择 `no-key` 后可用。
3. 根据服务支持情况选择 `API` 模式：`Auto`、`Completions` 或 `Chat`。仅提供 `/v1/chat/completions` 的服务请选择 `Chat`。
4. 从 AI 状态栏菜单切换模型；也可在插件设置的 `Model` 字段指定模型 ID。
5. 使用 AI 状态栏菜单中的「测试连接」验证配置。

主机名大小写、默认端口、尾斜杠和常见 API 后缀不会创建新条目；不同网关路径或非默认端口使用各自的密钥。请勿在地址中填写用户名、密码、查询参数或片段。旧版共享密钥不会发送或迁移，请逐个地址重新录入；旧条目可在原生插件设置中删除。

## 构建与打包

可运行 `cargo test --locked` 检查代码，运行 `bash ./build.sh` 构建 WebAssembly 插件组件。签名打包步骤和发布注意事项见 [PUBLISHING.md](PUBLISHING.md)。请在仓库之外生成并保管自己的签名密钥，不要使用上游发布者身份或提交密钥。

行内补全会向配置的服务发送当前文件光标附近的文本。默认启用**相关标签页上下文**（`relatedTabs`）：如果其他已打开的文件符合条件，请求还可能包含其中的代码片段。默认每次最多使用 2 个相关文件（`relatedFiles`，范围 0–8），所有相关片段合计最多 2000 个字符（`relatedChars`，范围 0–16000）。使用远程端点时，这些片段也会发往该端点。默认文件过滤规则跳过 `.env`、密钥文件及常见构建目录。只应向受信任的服务发送项目代码。

列出已打开的标签页需要可选权限 `editor.read`，读取项目文件需要可选权限 `project.read`。缺少权限、没有可用片段或读取失败时，行内补全仍可使用当前文件。要只发送当前文件的上下文，可在插件设置中关闭**相关标签页上下文**，或将任一相关上限设为 0。右侧 CodeRelay 的**设置**标签页显示生效的开关和上限，点击**打开设置**即可修改。

OpenIDEA 目前没有向行内补全提供窗口标识。插件会核对活动文件的路径、版本和文本，并在发现归属冲突时只使用当前文件。如果多个窗口打开同一项目，且活动文件和内容完全相同，插件可能无法区分这些窗口的标签页。需要严格隔离时，可关闭**相关标签页上下文**。

请填写不重定向的最终 HTTPS 地址。OpenIDEA API 1.26 由宿主处理重定向，插件只能为初始请求选择匹配的密钥，无法阻止同源重定向把认证头带到另一条路径。不同路径属于不同信任方时，不要依赖此版本隔离重定向；要强制隔离每一跳，需要宿主支持。

## 许可证

本项目采用 [Apache License 2.0](LICENSE)，上游归属与第三方声明见 [NOTICE](NOTICE)。