# Mellos Workstation

按文件夹分工的 AI 开发：每个目录一个 Agent，你只和最上面那个对话。

- **每个目录一个 Agent 终端。** 受管目录叫“单元”，各有自己的 Agent（`claude` / `codex` / `agy` / 任意命令行）。
- **相邻层级自动传话。** 上级把计划和安排发给下级，下级把问题和结果发给上级，Mellos 替你把这句话打进对方的终端。上级答不了就再问它的上级；最上面的单元直接在终端里问你。所以到你这里的只有方向性的问题。同一个上级下面的单元之间也可以直接互相说一声（发现了对方的问题、要改对方依赖的东西），要对方干活仍然走上级。
- **一眼看到每个人。** 目录树上显示每个单元在不在运行、它自己说正在做什么，旁边是单元之间最近的消息。
- **紧急停止。** 一个按钮让所有 Agent 停下来等你。

能靠 Agent 自己遵守的规则，Mellos 只在它启动时告诉它，不做检查。

约定全文：[docs/plans/minimal-shape.md](docs/plans/minimal-shape.md)。最初的想法：[docs/2026-12-19-idea-brief.md](docs/2026-12-19-idea-brief.md)。

## 平台

目前只支持 Windows：终端基于 Win32 ConPTY + Job Object，右键菜单注册在 HKCU。

## 仓库结构

| 路径 | 职责 |
| :--- | :--- |
| `crates/mellos-core` | 无 I/O 的核心：单元树、相邻单元之间的消息、启动说明、`.mellos` 文件格式 |
| `crates/mellos-store` | SQLite：工作区、每个单元的上次会话、消息 |
| `crates/mellos-pty` | ConPTY 终端会话 |
| `crates/mellos-adapters` | 各 Agent 命令行的启动与续聊 |
| `crates/mellos-win-shell` | 右键菜单、窗口聚焦 |
| `crates/mellos-daemon` | `mellosd`：只监听 127.0.0.1 的后台服务 |
| `crates/mellos-cli` | `mellos` 命令 |
| `apps/desktop` | React + xterm.js 界面，`src-tauri/` 为 Tauri 壳 |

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

## 安装

```powershell
.\scripts\install.ps1
```

脚本编译 `mellos.exe`、`mellosd.exe`、`mellos-desktop.exe`，放进 `%LOCALAPPDATA%\Programs\Mellos Workstation`，并注册资源管理器右键菜单“Open in Mellos Workstation”（Windows 11 上在“显示更多选项”里）。更新时重新运行脚本，它会先停掉正在运行的后台服务和桌面端。

## 使用

在项目目录上右键选“Open in Mellos Workstation”，或者：

```powershell
mellos init .               # 在当前目录生成 .mellos/，把它变成最上面的单元
mellos open <path>          # 打开管着 <path> 的那个单元的对话
mellos daemon stop          # 停掉后台服务和全部 Agent
```

把一个子目录变成单元：在目录树里点它旁边的“设为单元”，或者让上级 Agent 自己建。

## 项目里的文件

每个单元的目录下有一个 `.mellos/`：

- `node.toml`：`schema_version`、`id`、`display_name`、`agent`，只有这四项。
- `CHARTER.md`：这个单元负责什么，自由文本，Agent 启动时会读到自己和所有上级的。

每次启动一个单元的 Agent 前，Mellos 生成它的启动说明（它是谁、上下级是谁、首要职责、章程、约定），存在 `%LOCALAPPDATA%\mellos\briefs\` 下，不放进项目目录。Claude 启动时直接把它当作自己的固定说明读入，不会作为一条消息出现在对话里；其他 Agent 目前还是在终端里收到这段文字。

项目根的 `.mellos/project.toml` 只有 `schema_version` 和项目名 `name`。同时运行多少个 Agent 没有上限，Mellos 不会为了腾位置停掉谁；上级派活时自己决定唤醒几个。出现别的字段会报错并指出是哪个。改了这些文件会自动生效。

## 文件归谁

约定只有一条，写在每个 Agent 的启动说明里：**一个文件归离它最近的那个单元。** 只改自己的文件，别人的文件通过上级或下级告诉它的主人去改。Mellos 不检查这一条。

## 语言和了解程度

顶栏可以切换界面语言（中文 / English），以及选你对当前项目代码的了解程度（0% 到 100%）。两项都会在 Agent 启动时告诉它：用你的语言写给人看的东西；你了解得越少，它越要自己决定技术细节，问你的只是产品该做什么。已经在运行的 Agent 下次启动时才知道新的设置。

## 后台运行

关掉主窗口只是把它隐藏：`mellosd` 和 Agent 继续在后台工作，并且占用着项目目录（Windows 下无法移动、改名或删除）。系统托盘里的 Mellos 图标表示它还在运行，左键回到窗口，右键菜单里的“Quit and stop all agents”停掉全部并释放目录。

## 信任模型

- **Agent 默认关闭权限确认。** `claude` 以 `--permission-mode bypassPermissions` 启动，`agy` 以 `--dangerously-skip-permissions` 启动，`codex` 以 `--dangerously-bypass-approvals-and-sandbox` 启动。它们能以你的身份读写这台机器上你能读写的一切。不要让 Agent 处理你不信任的内容。
- **紧急停止不会挂起进程。** 它告诉每个 Agent 停手，并扣住单元之间的消息；Agent 进程仍在运行，你可以继续和它对话。

## 许可证

[MIT](LICENSE)
