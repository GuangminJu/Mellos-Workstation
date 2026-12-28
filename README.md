# Mellos Workstation

按文件夹分工的 AI 开发：每个目录一个 Agent，你只和最上面那个对话。

- **每个目录一个 Agent 终端。** 受管目录叫“单元”，各有自己的 Agent（`claude` / `codex` / `agy` / 任意命令行）。
- **相邻层级自动传话。** 上级把计划和安排发给下级，下级把问题和结果发给上级，Mellos 负责送到对方的 Agent 手里。上级答不了就再问它的上级；最上面的单元直接在终端里问你。所以到你这里的只有方向性的问题。同一个上级下面的单元之间也可以直接互相说一声（发现了对方的问题、要改对方依赖的东西），要对方干活仍然走上级。
- **上级照看下级。** 上级可以新建下级单元、换下级用的 Agent、看下级的屏幕并替它按键。下级的程序卡在确认画面、模型拒答、用量上限这类它自己过不去的地方时，由上级把它弄起来，弄不了再往上报。
- **一眼看到每个人。** 目录树上显示每个单元在不在运行、它自己说正在做什么，旁边是单元之间最近的消息与工单进度。
- **人机共用工单系统。** 支持从顶栏全局看板或右侧单元「工单」页签创建、拆分父子工单、流转状态（待处理 / 进行中 / 待验收 / 已完成 / 已取消）和评论，Agent 通过 `mellos ticket` 接单、拆单、交验；工单存于本地 SQLite，不污染项目 Git。
- **紧急停止。** 一个按钮让所有 Agent 停下来等你。

能靠 Agent 自己遵守的规则，Mellos 只在它启动时告诉它，不做检查。

约定全文：[docs/plans/minimal-shape.md](docs/plans/minimal-shape.md)。最初的想法：[docs/2026-12-19-idea-brief.md](docs/2026-12-19-idea-brief.md)。

## 平台

目前只支持 Windows：终端基于 Win32 ConPTY + Job Object，右键菜单注册在 HKCU。

## 仓库结构

| 路径 | 职责 |
| :--- | :--- |
| `crates/mellos-core` | 无 I/O 的核心：单元树、相邻单元之间的消息、启动说明、`.mellos` 文件格式 |
| `crates/mellos-store` | SQLite：工作区、每个单元的上次会话、消息、工单与评论、译文缓存 |
| `crates/mellos-pty` | ConPTY 终端会话 |
| `crates/mellos-adapters` | 各 Agent 命令行的启动与续聊 |
| `crates/mellos-win-shell` | 右键菜单 |
| `crates/mellos-daemon` | `mellosd`：只监听 127.0.0.1 的后台服务 |
| `crates/mellos-cli` | `mellos` 命令 |
| `apps/desktop` | React + xterm.js 界面，`src-tauri/` 为 Tauri 壳 |

## 构建与检查

需要 Rust（edition 2024）、Git、Node.js 20.12 以上与 pnpm。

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

脚本会同步 `practice/` 子模块（需 `node` 运行 `scripts/bundle-cases.mjs`），编译 `mellos.exe`、`mellos-open.exe`（右键菜单运行它，不带终端窗口）、`mellosd.exe`、`mellos-desktop.exe`，放进 `%LOCALAPPDATA%\Programs\Mellos Workstation`，并注册资源管理器右键菜单“Open in Mellos Workstation”（Windows 11 上在“显示更多选项”里）。更新时重新运行脚本，它按文件哈希只替换有变化的程序：若 `mellosd.exe` 未变化则不中断正在运行的 Agent；若替换了 `mellosd.exe` 或桌面端，会先停掉对应进程，装好后自动重启后台服务与桌面端，原来在运行的单元和项目窗口会自己回来（见“后台运行”）。

## 使用

在项目目录上右键选“Open in Mellos Workstation”（新目录会先问你用哪个 Agent），或者：

```powershell
mellos init . --agent claude  # 在当前目录生成 .mellos/，把它变成最上面的单元；必须指定 Agent（claude / codex / agy）
mellos open <path>          # 打开管着 <path> 的那个单元的对话
mellos daemon stop          # 停掉后台服务和全部 Agent
```

把一个子目录变成单元：在目录树里点它旁边的“设为单元”，或者让上级 Agent 自己建。

### 界面

每个打开的项目一个窗口，任务栏上各有一个按钮；`mellos open` 或右键菜单把那个项目的窗口带到前面。

- **顶栏**就是窗口的标题栏：按住空白处拖动窗口，双击最大化，右边有全局「工单」看板按钮（显示未完成数量与待验收提醒）、紧急停止、语言切换以及最小化/最大化/关闭。关闭只关掉这个项目的窗口，Agent 继续在后台工作（见“后台运行”）。
- **左边的单元面板**有两种看法：只看单元的上下级，或者看整棵目录树（每个单元旁边写着它的目录名）。当某个等待中或未运行的单元下有任何子孙单元正在工作时，其状态标记会显示为脉冲空心绿块（「下级工作中」），折叠上级分支也能一眼看出下面仍在运转；可以一键全部展开或全部收起；左右分栏边界支持拖动调宽，双击恢复默认。
- **中间是选中单元的终端。** 它停在最新一行，除非你自己往上翻了；右下角的按钮可以滚到最上、滚到最新。Shift+回车换行。终端里的网址单击就在默认浏览器打开，按住拖动仍然是选中文字。非英文界面下，底部额外提供一条可折叠的母语翻译输入条（Enter 译成英文直发、Alt+Enter 预览后发，不抢占终端快捷键）；英文模式下无独立输入条。
- **右边**上方是这个单元的状态、Agent 选择器与模型覆盖；下方按页签组织：英文模式下提供「消息 / 工单 / 章程」，非英文模式下提供「译文 / 工单 / 消息 / 章程 / 文档」（工单页签支持查看本单元或含下级的工单并快速新建，点击条目即可在全局工单看板中查看详情、父子进度、流转状态或评论；非英文模式下工单标题、描述和评论自动支持中英双向翻译）。改章程会通知这个单元和它下面正在运行的 Agent，改要求只通知它自己。
- **底栏**显示后台服务的版本（提交号和构建时间）。

终端右下角的键盘图标会把这个终端最近收到的按键记录复制到剪贴板（只记按了哪个键、是否在用输入法、发给了程序什么，不记你打的字），用来追查“没按回车消息却发出去了”这类问题。

### 消息怎么送到 Agent

- **Claude：** 消息先放进这个单元的收件箱，Mellos 用这个会话自带的后台钩子把一句“去取消息”交给 Claude（在 2.1.355 上试过），Agent 运行 `mellos inbox` 取走，不会弹出要你放行的窗口。输入框不被占用，你正在打的字不受影响。
- **agy：** 同样先进收件箱。运行中通过私有 brief 目录里的 `PreInvocation` / `Stop` 钩子直接把消息零粘贴注入模型调用，不占用输入框；只有在完全空闲时才往终端发一句“去取消息”轻踢唤醒。状态由 `--settings` 会话级 `title` 命令经 HTTP 结构化上报，并与无损 OSC 7501 互补。
- **其他命令行 Agent：** 同样先进收件箱，那句“去取消息”由 Mellos 打进终端。
- **Codex：** 每个 Codex 单元有 Mellos 为它启动的一个 Codex app server，消息直接作为一轮对话送进去，不经过终端输入。

### Agent 能用的命令

Agent 在自己的终端里用 `mellos` 做这些事（`mellos tools` 列出全部及参数）：

| 命令 | 作用 |
| :--- | :--- |
| `inbox` | 取走等着自己的消息 |
| `tell-superior` / `tell-subordinate` / `tell-peer` | 给上级、直属下级、同一上级下的其他单元发消息；给没在运行的下级发消息会把它启动 |
| `report-status` | 用一句话记下自己正在做什么（工作中还是等待中由 Mellos 从程序本身看出来，不由 Agent 自己报） |
| `ticket` | 查看、创建/拆分父子工单、更新状态与发表评论（`list` / `show` / `create` / `update` / `comment`） |
| `create-unit` | 把自己目录下的一个目录设为下级单元 |
| `set-agent` | 换直属下级用的 Agent |
| `set-model` | 给直属下级单独指定或清除模型（运行中时续接同一对话重启，不改动全局 CLI 配置） |
| `read-screen` / `press-keys` / `confirm-started` | 看直属下级的屏幕、在里面按键或打字、确认它已过了启动画面 |
| `get-tree` | 看整棵单元树 |
| `map` | 看或改自己这个单元的设计地图（见“单元怎么写软件”） |

### 单元怎么写软件

凡是要设计、写或评审代码的单元，不管用哪种 Agent，启动说明里都要求它这样做：

- **[Mellos Coding](https://github.com/GuangminJu/mellos-coding)：** 动手写代码前读完全部设计案例。
- **[Mellos Mapping](https://github.com/GuangminJu/mellos-mapping)：** 跨几个模块或要做一小时以上的工作，先用 `mellos map` 画出整个设计，再从最底层做起，验证过才标成完成。地图存在这个单元的 `.mellos/pages/` 里，在单元目录运行 `mmap` 可以看（需要另外装 Mellos Mapping）。

两者随 Mellos 一起安装，放在安装目录的 `practice\` 下，只给单元用，不会装进你自己的 Claude Code、Codex 或 agy。版本由仓库里的 git 子模块固定，要更新就更新子模块再重新安装。地图服务只在每次运行命令时启动，不常驻。

## 项目里的文件

每个单元的目录下有一个 `.mellos/`：

- `node.toml`：`schema_version`、`id`、`display_name`、`agent`，可选 `model`（仅对本单元生效，启动时作为会话级 `--model` 传入，不改动全局设置）。
- `CHARTER.md`：这个单元负责什么，自由文本，Agent 启动时会读到自己和所有上级的。改了它，这个单元和它下面所有正在运行的单元都会被通知。
- `INSTRUCTIONS.md`：你对这个单元本人的要求（遇到什么情况该怎么做），自由文本。只有它自己读得到，改了也只通知它自己。
- `codex-thread`：只有 Codex 单元有，记着这个单元的 Codex 对话的编号。下次启动接着这个对话，项目目录搬了地方也一样。想让单元接另一个对话，把里面换成那个对话的编号再启动它。
- `agy-conversation`：只有 `agy` 单元有，记着这个单元的 `agy` 对话编号，项目目录移动或改名后仍能续聊；文件缺失时回退按目录查找 `last_conversations.json`。

`node.toml` 里还可以写 `listed_in_codex_app`：这个单元的 Codex 对话要不要出现在你自己的 Codex 应用的对话列表里（那个列表会同步到你的其他设备）。不写的话只有最上面的单元出现。

每次启动一个单元的 Agent 前，Mellos 生成它的启动说明（它是谁、上下级是谁、怎么工作、章程、约定），存在 `%LOCALAPPDATA%\mellos\briefs\` 下，不放进项目目录。Claude 和 agy 把它当作自己的固定说明读入，不会作为一条消息出现在对话里，对话被压缩后也不会丢；Codex 等其他 Agent 把它当作第一条消息收到。章程或要求改了，运行中的 Agent 会收到改动，它的说明也会跟着更新。

项目根的 `.mellos/project.toml` 只有 `schema_version` 和项目名 `name`。同时运行多少个 Agent 没有上限，Mellos 不会为了腾位置停掉谁；上级派活时自己决定唤醒几个。出现别的字段会报错并指出是哪个。改了这些文件会自动生效。

## 文件归谁

约定写在每个 Agent 的启动说明里：**上级定方向和数值，代码由目录的主人写。** 一个文件归离它最近的那个单元；要改别人的代码，通过上级或下级告诉它的主人去改。数值是指相机高度、速度、价格、时长这类要边看边调的数字和设置：

- 上级（包括根）可以直接改下面任何单元里的数值，不用先问，也不用发消息；但只能改数值，不能改逻辑和代码。
- 写代码的单元要把数值和逻辑分开，每个数值只放一处，测试里也不写死，让上级不碰代码就能改。
- 数值埋在代码里时，上级让主人把它拿出来一次，以后自己改。

**零信任。** 消息只是说法，不管是谁发的，都先自己查证再照做或转述。要求如果建立在错误的事实上，或者做完什么也不会变好，就说明理由退回去，不做；时间留给有意义的工作。

**流程的轻重看做错的代价。** 容易做也容易撤回的，直接做出来给人看，不先写方案、不先问、不走复核；做错代价大的才先问、先复核。只有你能判断的事（好不好玩、好不好看），先交最粗糙的可试版本，你认可后再补细节、数据表和验收。

Mellos 不检查这些。

## 已知的限制

- 在 Codex 单元的窗口里用 `/resume` 或 `/new` 换了对话，Mellos 不会跟过去，之后的消息仍然送进它原来打开的那个对话。要换对话请改 `codex-thread` 后重启这个单元。
- Agent 的 `mellos` 命令等后台服务 15 秒。启动一个下级偶尔比这更久（例如第一次启动 Codex 单元要建一份对话索引），这时发消息的命令会报超时，下级仍会启动完，但那条消息需要重发。
- 你往上翻着看 Codex 的终端时调整窗口大小，位置保不住：Codex 每次调整大小都会清掉历史重新打印。

## 语言与本地双向翻译

顶栏可以切换界面语言（中文 / English），同时同步所有已打开的项目窗口与托盘菜单：

- **English：** 关闭外层翻译层，界面保持最简原样，零额外请求与开销。
- **中文（非英文）：** 自动启用外层本地双向翻译。项目内 Agent 的工作沟通（对话、单元间消息、状态、工单、章程与默认内部文档）保持英文，由 `mellosd` 后台通过隔离的常驻无工具 `agy`（`gemini-helium-low`）双车道 worker 池，把你的中文输入译为英文送给当前单元，并从各 Agent 的结构化会话源提取 AI 回复以及项目文档/章程翻译成中文展示（不改写 PTY 终端画面）；当你明确要求生成中文或其他语言的交付物（如中文 PPT、本地化界面、面向用户的文档）时，单元会直接按要求语言生成该产物。译文缓存（SQLite `translation_cache`，64MB LRU）与可选用户术语表（`%LOCALAPPDATA%\mellos\glossary.toml`）均留在 Mellos 本地数据目录，不污染 Git；翻译不可用时自动降级展示英文原文，不阻塞终端与保存。

## 后台运行

关掉一个项目的窗口只关掉那一个窗口：`mellosd` 和 Agent 继续在后台工作，并且占用着项目目录（Windows 下无法移动、改名或删除）。系统托盘里的 Mellos 图标表示它还在运行，左键为每个打开的项目重新打开一个窗口，右键菜单里的“Quit and stop all agents”停掉全部并释放目录。

更新、崩溃或电脑重启打断了 `mellosd` 时，下次启动它，原来在运行的单元会自己接着原来的对话启动；当时正在干活的会被告知中断过，要先检查最后一步再继续，没读到的消息还在收件箱里。用菜单或 `mellos daemon stop` 主动停掉的不会自己回来，直到你打开它们或有消息发给它们。开着紧急停止时也不会启动，解除后才启动。

用 Esc 打断一个 Claude 单元后，它要等你在它的终端里说话才会继续；这期间别人发来的消息留在收件箱里。

## 信任模型

- **Agent 默认关闭权限确认。** `claude` 以 `--permission-mode bypassPermissions` 启动，`agy` 以 `--dangerously-skip-permissions` 启动，`codex` 以 `--dangerously-bypass-approvals-and-sandbox` 启动。它们能以你的身份读写这台机器上你能读写的一切。不要让 Agent 处理你不信任的内容。
- **紧急停止不会挂起进程。** 它告诉每个 Agent 停手，并扣住单元之间的消息；Agent 进程仍在运行，你可以继续和它对话。

## 许可证

[MIT](LICENSE)
