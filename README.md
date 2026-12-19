# Mellos Workstation

“目录即组织”的 AI 工程指挥室：把文件系统目录树映射为权责分明的研发团队，每个受管目录有自己的 Agent 负责人（`agy` / `codex` / `claude` / 任意 `generic` CLI），你作为 BOSS 通过脉搏目录树、心声、冲突对照卡与右键秒进活对话全程在场裁决。

- 设计总纲：[docs/plans/2026-12-19-mellos-workstation-architecture.md](docs/plans/2026-12-19-mellos-workstation-architecture.md)
- 线上协议（前后端与 CLI 的单一契约）：[docs/plans/wire-protocol.md](docs/plans/wire-protocol.md)
- 最初的愿景：[docs/2026-12-19-idea-brief.md](docs/2026-12-19-idea-brief.md)

## 平台

目前只支持 Windows：终端基于 Win32 ConPTY + Job Object，默认语音为 WinRT `SpeechSynthesizer`，右键菜单注册在 HKCU。

## 仓库结构

依赖单向流动：`core ← {store, pty, adapters, voice, metrics, win-shell} ← daemon`。`cli` 和桌面壳不链接 `daemon`，只经线上协议与它通信；三者对“守护进程在哪”的判断共用 `core` 里的同一份定义。

| 路径 | 职责 |
| :--- | :--- |
| `crates/mellos-core` | 纯函数领域核心（零 I/O）：目录模式、归属溯源、Scope Gate、脉搏冒泡、工单迁移 |
| `crates/mellos-store` | SQLite WAL 持久化，按聚合分仓 |
| `crates/mellos-pty` | ConPTY 会话、Job Object、环形缓冲、输入注入 |
| `crates/mellos-adapters` | `agy` / `codex` / `claude` / `generic` 启动与续聊适配 |
| `crates/mellos-voice` | WinRT TTS、外部 HTTP TTS/ASR、播报队列、PTT 路由 |
| `crates/mellos-metrics` | tree-sitter 扫描、Git 热点、反 Demo 审查 |
| `crates/mellos-win-shell` | 免管理员右键菜单、IDE 外部工具片段、窗口聚焦 |
| `crates/mellos-daemon` | `mellosd`：仅监听 127.0.0.1 的 HTTP/WS 守护进程与编排器 |
| `crates/mellos-cli` | `mellos`：单二进制 CLI |
| `apps/desktop` | React 19 + TypeScript + xterm.js 前端，`src-tauri/` 为 Tauri v2 薄壳 |
| `.mellos/` | 本仓库用 Mellos 自己治理自己的章程与节点配置 |

## 构建与检查

需要 Rust（edition 2024）、Node.js 与 pnpm。

```powershell
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
```

前端（在 `apps/desktop` 下）：

```powershell
pnpm install
pnpm typecheck
pnpm test
pnpm build
```

桌面壳 `apps/desktop/src-tauri` 是独立于根 workspace 的 crate，用 Tauri CLI（`cargo install tauri-cli`）在 `apps/desktop` 下运行 `cargo tauri dev`。启动时它会自动拉起同目录的 `mellosd`。

## 安装

```powershell
.\scripts\install.ps1
```

脚本以 release 模式编译 `mellos.exe`、`mellosd.exe`、`mellos-desktop.exe`，一起放进 `%LOCALAPPDATA%\Programs\Mellos Workstation`，并注册资源管理器右键菜单“Open in Mellos Workstation”（Windows 11 上在“显示更多选项”里）。三个程序必须在同一目录：`mellos open` 靠同目录的 `mellos-desktop.exe` 打开界面，后者靠同目录的 `mellosd.exe` 拉起守护进程。更新时重新运行脚本，它会先停掉正在运行的守护进程和桌面端。

## 使用

```powershell
mellos init .               # 在仓库根生成最小可用的 .mellos/ 治理文件
mellos daemon start         # 确保本机 mellosd 在运行
mellos daemon stop          # 停掉 mellosd 和全部 Agent，释放工作区目录
mellos open <path>          # 打开或附着到管辖 <path> 的目录负责人的活对话
mellos tools                # 列出全部治理工具及其 JSON Schema
mellos shell-install        # 注册资源管理器右键菜单（HKCU，免管理员）
```

每个子命令的参数见 `mellos <command> --help`。`thought`、`status`、`dir`、`order`、`waiver`、`topology`、`build`、`tool` 是给受管 Agent 用的，需要守护进程签发的 `MELLOS_TOKEN`，人直接运行会报错。

## 谁管哪些文件

只有一条规则，对所有节点一样：**一个文件归离它最近的那个受管目录的 Agent，只有它能改。** 所以有子节点的目录（`manager`）照样管自己目录里不属于任何子节点的文件，比如根目录的构建脚本；子节点目录里的文件归子节点，上级要改就发工单。`manager` 与 `leaf` 不是存下来的模式，只是有没有子单元：普通目录的模式都是 `unit`，有子单元时它就是 manager，没有就是 leaf。子单元由本单元自己或它的直属上级创建。`contract`（改动要审批）、`frozen`（只读）、`sandbox`（隔离试验）是在这条规则之上声明的限制。

## 语言

界面支持中文和 English，在顶栏右侧切换；第一次打开时跟随系统语言。选定的语言保存在本机，每个 agent 启动时都会被告知，用这门语言写回复、想法、工单和交接说明（代码、标识符和提交信息保持项目原有写法）。已经在运行的 agent 在下次启动时才会知道新的语言。

## 我对项目的了解程度

顶栏中间可以选你对当前项目代码的了解程度（0% 到 100%，按项目保存）。每个 agent 启动时会被告知这个数字：了解越少，agent 越要自己在章程和规范内决定技术细节，事后用大白话说明对产品的影响；需要你拿主意时，只讲产品会有什么不同、有哪些选择、各自的代价，不出现文件名和函数名。0% 时不会让你在实现方案之间做选择。

## 后台运行

关掉主窗口只是把它隐藏：`mellosd` 和 Agent 继续在后台工作，并且占用着工作区目录（Windows 下无法移动、改名或删除）。系统托盘里的 Mellos 图标表示它还在运行，左键点击回到窗口，右键菜单里的“Quit and stop all agents”会停掉 `mellosd` 和全部 Agent 并释放目录；命令行等价于 `mellos daemon stop`。

## 信任模型

用之前请先知道这三点：

- **Agent 默认关闭权限确认。** `claude` 以 `--permission-mode bypassPermissions` 启动，`agy` 以 `--dangerously-skip-permissions` 启动，`codex` 以 `--dangerously-bypass-approvals-and-sandbox` 启动。它们能以你的身份读写这台机器上你能读写的一切。
- **治理防失误，不防被劫持的 Agent。** 目录模式、Scope Gate、工单和裁决是为了让配合但会犯错的 Agent 不越界、不悄悄降低质量。Agent 和你是同一个操作系统用户，被提示注入的 Agent 可以读到 `%LOCALAPPDATA%\mellos\daemon.key` 并冒用 BOSS 的裁决接口。不要让 Agent 处理你不信任的内容。
- **急停不会挂起进程。** 它要求每个 Agent 停手，暂存 Agent 之间的消息并阻断工单完结；Agent 进程仍在运行，你可以继续和它对话。

想收紧某个节点，在它的 `.mellos/node.toml` 里设 `git_mode = "per_node_worktree"`（独立工作树），或 `agent_sandbox = true`（启用 `codex` / `agy` 自带的沙盒；`claude` 没有目录沙盒，设了会拒绝启动）。

## 许可证

[MIT](LICENSE)
