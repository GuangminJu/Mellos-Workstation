先说明一下：按你的要求，本次全程只读，没有修改或创建任何文件（包括没有生成 `/plan` 的 plan artifact），也没有运行任何 shell 命令。

已读完 [2026-12-19-idea-brief.md](file:///C:/Users/14293/Desktop/Mellos%20Workstation/docs/2026-12-19-idea-brief.md) 与 [2026-12-19-agy-view.md](file:///C:/Users/14293/Desktop/Mellos%20Workstation/docs/reviews/2026-12-19-agy-view.md)。下面给出 **Mellos Workstation** 的完整设计方案。你让我按自己的判断定，因此所有关键技术取舍我都直接给出了**明确拍板**（并写明理由、代价与回退口）；凡涉及外部 CLI 版本差异或未在本机实测的细节，均已标明 **【待本机核实】**。

---

## 一、核心定位与设计原则

### 1. 这个软件到底是什么
Mellos Workstation 不是“多开终端的皮肤”，而是一个 **Agent 无关的模块级工程治理与指挥平台**：
- **核心护城河**：以仓库内纯文本为真相源的**治理与协作协议**（领地边界、宪章记忆、结构化拒单、分级仲裁、豁免单、质量门禁）。
- **核心界面**：保留各家 Agent 原生 CLI 体验的 **`xterm.js` 终端**，叠加轻量的**图形指挥层**（总览、顾虑、工单、裁决收件箱、质量趋势）。

### 2. “模块负责人可以是任何 Agent”带来的架构升维
这条新要求非常关键，它直接改变了三个底层设计：
1. **不能把边界安全押在单一 Agent 的 hook 上**：有的 Agent 支持 `PreToolUse` 拦截，有的 `fail-open`，有的干脆没有 hook。因此必须改为**三道防线 + 能力分级徽章**。
2. **记忆与身份必须彻底脱离 Agent 会话**：把记忆落在 `<module>/.mellos/` 下，让 `auth` 模块今天由 Claude Code 管、明天无缝换成 `agy` 或 Codex 接班。
3. **获得一个额外红利——跨厂商制衡**：允许 `claude` 写模块代码、`agy` 或 `codex` 以只读模式做 diff 软评审或低风险仲裁，天然削弱单一模型的盲区和自我合理化倾向。

### 3. 六条硬性设计原则
1. **控制面与终端面分离**：绝不往 PTY 模拟敲键盘传话，绝不靠正则刮 `xterm.js` ANSI 屏幕猜状态。
2. **协议与 UI 解耦**：所有治理规则入 Git、所有运行态进独立 Daemon；即使关掉 GUI，靠 `mellos` CLI 与 `mellosd` 依然完整可用。
3. **按需唤醒、默认克制**：显式声明受管模块（建议 3–7 个），休眠模块不占 PTY 和 WebGL；只有真正需要人拍板的事才打断你。
4. **纯函数核心 + 边界强校验**：路径归属、依赖白名单、升级触发条件、状态机迁移全部收敛到无 I/O 的核心库，外部配置与 hook 载荷在入口处一次性校验为合法类型。
5. **不可绕过的最终闸门**：不管 Agent 能力强弱，代码合入/提交前必过 `Scope Gate`。
6. **对裸跑零污染**：用户平时在普通终端直接运行 `agy` / `claude` / `codex` 时，Mellos 必须完全透明放行，不破坏原有配置。

---

## 二、整体架构（四层解耦）

```mermaid
flowchart TB
    subgraph P4["第四层：指挥室前端 (React/TS + xterm.js，套 Tauri v2 壳)"]
        UI_Dash["总览图 Dashboard"]
        UI_Focus["焦点工作台 Focus (WebGL 池化)"]
        UI_Triage["裁决收件箱 Triage"]
    end

    subgraph P2["第二层：本地控制面 Daemon (mellosd，独立常驻进程)"]
        API["本地 HTTP/JSON + WS 服务 (127.0.0.1)"]
        Core["mellos-core (纯函数策略/状态机/路径判定)"]
        PTY["PTY 管理器 (portable-pty + Job Object + 环形缓冲)"]
        DB["SQLite (WAL): 工单/顾虑/事件/指标快照"]
        Watch["FS Watcher + Git Scope Gate"]
        Metrics["质量采集器 (tree-sitter + 插件 + 软评审)"]
    end

    subgraph P3["第三层：Agent 适配层 (AgentAdapter + mellos CLI 桥)"]
        Bridge["mellos CLI (单二进制: hook / mcp / status / request)"]
        A1["agy"]
        A2["claude"]
        A3["codex"]
        A4["generic (任意 CLI 兜底)"]
    end

    subgraph P1["第一层：仓库内治理层 (Git 真相源)"]
        WS[".mellos/workspace.toml / waivers.toml"]
        ADR[".mellos/decisions/*.md"]
        MOD["各模块/.mellos/CHARTER.md / DECISIONS.md"]
    end

    UI_Focus <-->|"二进制 WebSocket (PTY 流)"| API
    UI_Dash <-->|"HTTP + 事件 WS"| API
    UI_Triage <-->|"HTTP + 事件 WS"| API

    API --> Core
    API --> PTY
    API --> DB
    Watch --> Core
    Watch --> DB
    Metrics --> DB

    PTY -->|"ConPTY + MELLOS_TOKEN"| A1
    PTY -->|"ConPTY + MELLOS_TOKEN"| A2
    PTY -->|"ConPTY + MELLOS_TOKEN"| A3
    PTY -->|"ConPTY + MELLOS_TOKEN"| A4

    A1 & A2 & A3 -->|"Hook stdin / MCP stdio"| Bridge
    A4 -.->|"Shell 调用子命令"| Bridge
    Bridge <-->|"localhost HTTP/Named Pipe (Bearer Token)"| API

    Core -->|"读取/校验"| WS
    Core -->|"读取/写入 ADR"| ADR
    Core -->|"注入会话简报"| MOD
```

### 技术栈拍板

| 组件 | 拍板选型 | 选择理由 | 代价与回退口 |
| :--- | :--- | :--- | :--- |
| **Daemon (`mellosd`) + 桥接 CLI (`mellos`)** | **Rust**（`tokio`、`axum`、`portable-pty`、`rusqlite`、`notify`、`tree-sitter`） | 1. `PreToolUse` 每次工具调用都触发，Rust 单二进制启动只需毫秒级，无 Node/Python 运行时依赖，避开 Windows `cmd.exe` 执行 `.sh` 坑；2. 原生调 Win32 Job Object 与 ConPTY；3. 内存极低，把 RAM 留给同时跑的 5–8 个 Agent；4. 与 `tree-sitter` 指标采集天然同栈。 | 相比全 TS 栈开发节奏略慢。Phase 0 验证期若未装 Rust，可用 100 行 Node/Python 先跑通 hook 原型。 |
| **前端 UI** | **React + TypeScript + `xterm.js`** | 生态最成熟，复杂状态面板与依赖图好写；`xterm.js` 是已拍板组件。 | — |
| **桌面壳** | **Tauri v2**（极薄包装层） | 复用 Windows WebView2（Chromium 内核），包体约 10–15 MB、闲置内存约 40–80 MB，避开 Electron + `node-pty` 的 ABI 重编译与 ASAR 解包坑 [1][2]。 | **关键设计**：PTY 字节流直连 `mellosd` 的本地 WebSocket，**不走 Tauri IPC**。因此开发期可直接在浏览器打开；若未来 WebView2 遇到不可解的 IME/WebGL 怪癖，把薄壳换成 Electron 只需约 1 天。 |
| **运行态存储** | **SQLite（WAL 模式）** | 高频工单/事件/指标不能刷爆 Git 历史；放在 `%LOCALAPPDATA%\mellos\workspaces\<repo-hash>\`，保持项目仓库 100% 干净。 | — |

---

## 三、仓库内数据模型（Git 真相源）

```text
<repo>/
├── .mellos/
│   ├── workspace.toml          # 受管模块清单、依赖白名单、边界与升级策略
│   ├── conventions.md          # 可选：全局工程原则（可直接引用你的 Mellos Coding 规范）
│   ├── waivers.toml            # 生效中的豁免单（带到期日，必须人批，可审计）
│   └── decisions/              # 仅存重大 ADR 与人类仲裁记录（Markdown）
│       └── 2026-12-20-001.md
├── crates/
│   ├── mellos-core/
│   │   └── .mellos/
│   │       ├── CHARTER.md      # 职责、非职责、对外契约、红线
│   │       └── DECISIONS.md    # 模块级重要取舍
│   └── ...
```

*(全局个人偏好与自定义 Agent 模板放在 `%USERPROFILE%\.mellos\agents.toml`，不强制入库。)*

### `workspace.toml` 示例

```toml
schema_version = 1
name = "mellos-workstation"

[git]
mode = "single_worktree"        # "single_worktree" | "worktree"（Phase 2 起并发/无 hook 推荐 worktree）
auto_push = false               # 永远禁止自动 push，仅本地提交

[governance]
max_request_rounds = 3          # 跨模块工单来回上限，超过自动冻结升级
unowned_policy = "pm_only"      # "pm_only" | "escalate"
auto_wake_on_request = false    # 默认半自动，避免静默唤醒烧配额
shared_paths = ["shared/**"]    # 共享目录默认严格升级

[pm]
agent = "agy"                   # 任意已注册 adapter 名
writable_globs = ["Cargo.toml", "package.json", "docs/**", ".mellos/workspace.toml"]

[[modules]]
id = "core"
path = "crates/mellos-core"
agent = "claude"
allowed_deps = []               # 允许依赖的其他受管模块 ID
public_api_globs = ["crates/mellos-core/src/lib.rs"]

[[modules]]
id = "daemon"
path = "crates/mellos-daemon"
agent = "codex"
allowed_deps = ["core"]

[[modules]]
id = "ui"
path = "apps/desktop"
agent = "agy"
allowed_deps = []               # 通过协议通信，不直接 import Rust crate
```

**入口校验（Boundary Parsing）**：加载 `workspace.toml` 时拒绝以下非法配置——模块路径重叠（除非显式声明子模块覆盖）、`pm.writable_globs` 意外覆盖受管模块、`allowed_deps` 指向不存在的模块、`id` 重名。

---

## 四、Agent 无关适配层（`AgentAdapter`）

### 1. 能力声明模型（Capability-Driven）
每个 Adapter 不靠主流程里散落的 `if agent == "agy"`，而是声明一份结构化能力矩阵：

| 能力项 | 说明 |
| :--- | :--- |
| `hooks` | 支持哪些事件（`SessionStart` / `PreToolUse` / `PostToolUse` / `Stop` / `PermissionRequest`），以及 `PreToolUse` 的拒绝语义（`exit0_json` vs `exit2`） |
| `mcp` | `stdio` / `streamable_http` / `none` |
| `config_injection` | 是否支持按会话注入临时配置（CLI 参数或独立 env home），避免改动仓库共享文件 |
| `resume` | 是否支持按 `session_id` 恢复会话 |
| `headless` | 是否支持非交互 JSON 输出（用于后台软评审、摘要、低风险仲裁建议） |
| `acp` | 是否支持 Agent Client Protocol（JSON-RPC over stdio，可用于可选结构化后台任务）[3] |
| `instruction_inject` | 启动记忆注入通道：CLI flag / `SessionStart` hook stdout / `AGENTS.md` 约定文件 / 仅生成简报文件路径 |

### 2. 四个内置 Adapter 对比

| Adapter | 交互运行 | Hook 机制 | MCP 接入 | 恢复 / 后台 | 特别注意事项 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`agy`** | PTY 跑 `agy` | `.agents/hooks.json` 或插件/全局 hooks [4] | `mcp_config.json` / MCP 配置 [4] | `--conversation <id>`；`-p --output-format json` / `agy acp` [3][5] | 1. 用户/工作区 `PreToolUse` 为 **fail-open**：崩溃或非零退出会放行，拒绝**必须** `exit 0` 且 stdout 输出 `{"decision":"deny","reason":"..."}` [4]；2. Windows 下 hook 经 `cmd.exe` 执行，不可直接跑 `.sh` [4]；3. `agy` 1.6.0 与文档中 Windows sandbox 的具体可用性、是否支持按会话 `--mcp-config` **【待本机核实】**。 |
| **`claude`** | PTY 跑 `claude` | `settings.json` hooks（`SessionStart`/`PreToolUse`/`PostToolUse`/`Stop`）[6] | `--mcp-config <file>` [6] | `--resume <id>`；`-p --output-format json` | `PreToolUse` 可通过退出码 `2` 或 JSON 决定拦截 [6]；支持 `--append-system-prompt` 注入角色与宪章摘要 [6]；`--settings` 与 `permissions` 精确组合 **【待本机核实】**。 |
| **`codex`** | PTY 跑 `codex` | `hooks.json` / `[hooks]`（支持 `PreToolUse`/`PostToolUse`/`Stop` 等）[7][8] | `config.toml` 中配置 `[mcp_servers.<name>]`（`stdio` 或 HTTP）[8] | `codex resume`；`codex exec --json` [7] | 1. 项目级或修改后的 `hooks.json` 有 **hook trust 机制**，需先在 `/hooks` 信任 [8]；2. 支持 `CODEX_HOME` 隔离配置目录 [8][9]，但如何安全复用登录凭据、以及 `[mcp_servers]` vs `[mcp.servers]` 写法与 Windows sandbox 参数 **【待本机核实】**。 |
| **`generic`** | PTY 跑任意用户命令 | 无（`none`） | 可选（若支持则连 `mellos mcp`），否则用 **`mellos` CLI 子命令** | 可选 | 任何新出的 CLI Agent（如 OpenCode、Aider、自研脚本）都可在 1 分钟内通过 `~/.mellos/agents.toml` 接入。状态由 FS Watcher + 进程存活 + PTY 活跃时间降级推断，边界由 L3 Scope Gate 兜底。 |

*(注：即便某个 Agent 原生不支持 MCP，只要它能执行终端命令，就可以直接调 `mellos request open`、`mellos concern raise`、`mellos status set` 参与完整治理。)*

### 3. Per-Session 身份认证与“零污染”配置注入
`mellosd` 启动每个模块会话时，生成一次性随机 **Bearer Token**（内存中绑定 `workspace_id`、`module_id`、`role`、`session_id`、`worktree_path`），注入子进程环境变量：
- `MELLOS_MODULE_ID`
- `MELLOS_SESSION_ID`
- `MELLOS_DAEMON_URL`（如 `http://127.0.0.1:<ephemeral_port>`）
- `MELLOS_TOKEN`

**两个关键收益**：
1. **防身份伪造**：`mellos hook`、`mellos mcp`、`mellos` CLI 全部凭 `MELLOS_TOKEN` 向 `mellosd` 鉴权，Agent 无法冒充其他模块发工单或改状态。
2. **多 Agent 并发不打架**：
   - 优先使用**临时运行时配置**（写入 `%LOCALAPPDATA%\mellos\runtime\<session_id>\`），通过 CLI flag / 环境变量传入（如 Claude 的 `--settings`/`--mcp-config`、Codex 的隔离 `CODEX_HOME`）。
   - 对于仅支持读取工作区共享配置文件的 Agent（如若 `agy` 不支持会话级 hook flag），写入**一份与具体模块无关的静态分发配置**，统一调用 `mellos hook --agent agy`。`mellos hook` 根据环境变量动态路由；**若 `MELLOS_TOKEN` 不存在（即你在普通终端裸跑），`mellos hook` 立即返回 `allow` 退出**，完全不打扰日常使用。

---

## 五、分级目录边界强制与 Git 策略

既然模块负责人可以是任意 Agent，甚至支持 `PreToolUse` 的 Agent 也可能通过 `python -c "..."` 间接写文件，**绝对不能把安全寄托在单一手段上**。采用**三道防线**：

### 1. 三道防线（Defense-in-Depth）
- **L1 · 事前拦截（Native Hook + 原生沙箱）**
  - 文件写工具（`write_file` / `edit_file` / `Write` / `Edit` / `apply_patch`）：`mellos hook` 对路径做规范化（`canonicalize` + 解析 symlink / NTFS junction，防 `..\` 逃逸），向 `mellosd` 校验是否在 `owned_paths` 内且不在 `.git/` 或其他模块内。
  - **把“拒绝”变成“协作引导”**：越界被拦时，拒绝信息直接写明目标路径归谁管，并附上现成的 `mellos_open_request` 提示，减少 Agent 盲目重试。
  - Shell 工具：拦截明显破坏性 Git 命令（`git commit`、`git push`、`git reset --hard`、`git checkout`）与明显的越界重定向；放行只读 Git 命令（`status`/`diff`/`log`）。同时在 Agent 支持 Windows 原生沙箱时开启写作用域限制。
  - *坦诚边界*：静态解析任意 Shell/脚本**不可能** 100% 拦住间接写入，因此 L1 是**早发现、早引导**，不是唯一防线。
- **L2 · 事中感知与隔离（FS Watcher + Worktree）**
  - `mellosd` 持续监听文件变更；在单工作树模式下发现越界改动立即标红并生成 `BoundaryViolation` 事件；在 `worktree` 模式下，该模块的改动物理隔离在独立目录，**不会污染主工作树或其他模块**。
- **L3 · 事后硬闸门（Scope Gate — 100% 不可绕过）**
  - **任何模块改动要提交或合入主分支，必须经过 `mellosd` 的 Scope Gate**：读取 `git diff --name-only`，只要存在任何不在该模块 `owned_paths` 内的文件（且无有效 Waiver），**直接拒绝**，并把越界文件清单退回给模块负责人或升级到人类 Triage。

### 2. UI 边界执行等级徽章（拒绝虚假安全感）
每张模块卡片直接显示当前真实防护等级：
- `Strict`：Worktree 隔离 + 原生沙箱 + `PreToolUse` + Scope Gate
- `Guarded`：`PreToolUse` + Scope Gate
- `Audited`：仅 Scope Gate + FS Watcher（如无 hook 的 `generic` Agent）

### 3. Git 并发与提交流程拍板
- **Phase 0–1（单工作树）**：目录写锁 + 串行按路径提交（`git add -- <owned_paths>`），降低大项目构建缓存复制成本，先跑通核心流程。
- **Phase 2 起（按需 Per-Module `git worktree`）**：当两个模块并发修改、或启用了无 hook 的 `generic` Agent 时，自动在 `%LOCALAPPDATA%\mellos\worktrees\<repo-hash>\<module>` 创建隔离 worktree（保留 `single_worktree` 选项给 C++ 等重型构建项目）。
- **提交权收口**：模块负责人只改本模块代码，不直接提交到主分支；通过 Scope Gate 后，由你（或 PM 发起、你确认）生成干净的本地语义化 commit。**绝不自动 `git push` 或改写历史。**
- **兼容你在 IDE 里手改代码**：每次模块会话启动时，自动计算 `git diff <last_seen_commit>..HEAD -- <module>` 摘要写入会话简报，让模块负责人自然感知外部改动。

---

## 六、治理与协作协议（状态机与工具集）

### 1. 跨模块工单状态机

```mermaid
stateDiagram-v2
    [*] --> Open : open_request
    Open --> Accepted : respond(accept)
    Open --> Rejected : respond(reject)
    Open --> Countered : respond(counter, round+1)
    Countered --> Accepted : respond(accept)
    Countered --> Rejected : respond(reject)
    Countered --> Countered : respond(counter, round+1)
    Countered --> Escalated : round >= max_rounds
    Rejected --> Escalated : escalate
    Open --> Escalated : 命中硬升级触发器
    Escalated --> Resolved : 人类/仲裁裁决并落 ADR
    Accepted --> Resolved : 交付并关闭
    Open --> Withdrawn : 发起方撤回
```

**反扯皮硬约束**：调用 `respond(reject)` 时，**必须**同时填写 `violated_rule`（违反了 `CHARTER.md` 哪条）、`alternative`（可行替代方案）、`tradeoff`（代价）；缺任一字段直接返回 schema 错误，拒绝生效。

### 2. 其他核心实体状态
- **模块运行态**：`Dormant` / `Starting` / `Idle` / `Working` / `NeedsApproval` / `WaitingOnPeer` / `Blocked` / `Errored`（互斥枚举）。
- **顾虑（`Concern`）**：级别 `info` / `warning` / `blocker`；**只有 `blocker` 进 Triage 收件箱**，其余静默聚合在卡片和右栏，避免通知轰炸。
- **豁免单（`Waiver`）**：包含 `module_id`、`rule`、`reason`、`expires_at`（日期或里程碑）、`approved_by`（**必须为 `human`**）；写入 `.mellos/waivers.toml`，到期自动在 Dashboard 和 Triage 亮红灯。

### 3. 硬性自动升级触发器（任何 Agent 不可吞掉）
`mellos-core` 用确定性规则检查，命中以下任一条直接进人类 Triage：
1. 工单协商达到 `max_rounds`；
2. 新增跨模块依赖边（不在 `allowed_deps`）或新增第三方依赖；
3. 修改 `public_api_globs` 或持久化 schema；
4. 修改 `shared_paths`、`.mellos/workspace.toml` 或任意 `CHARTER.md`；
5. 申请豁免单或豁免单到期未还；
6. 发生 `BoundaryViolation` 或 Scope Gate 拦截；
7. 质量硬指标触发红线退化（如新增循环依赖）。

### 4. 跨模块交付（不碰 PTY）与“换班不失忆”
- **收到新工单时**：
  - 若对方 `Dormant`：UI 卡片亮未读徽章，默认等你点“唤醒并处理”（按模块可改为 `auto_wake = true`）；唤醒时把待办工单摘要注入启动简报。
  - 若对方 `Idle`/`Working`：工单入库 + UI 角标；在支持 hook 的 Agent 下一次 `PostToolUse` 或 `Stop` 时，附带一行极短提示（`[mellos] 收到来自 auth 的工单 #12，请在方便时调用 mellos_list_inbox`）；不支持 hook 的 `generic` Agent 则在 UI 提供一键复制提示词按钮。
- **换班不失忆（Session Rotation）**：随时可点击“归档并新开会话”或“切换该模块 Agent”。新会话自动注入简报：`CHARTER.md` + `DECISIONS.md` 最近条目 + 活跃 `CONCERNS` + 待办 `Inbox` + 外部 `git diff` 摘要。

### 5. 极简 9 个工具（MCP 与 `mellos` CLI 同构）
1. `mellos_report_status(summary, state_hint?)`
2. `mellos_raise_concern(severity, title, detail, files?)`
3. `mellos_resolve_concern(concern_id, resolution)`
4. `mellos_open_request(to_module, title, intent, acceptance_criteria)`
5. `mellos_respond_request(request_id, action, reason, violated_rule?, alternative?, tradeoff?)`
6. `mellos_list_inbox(filter?)`
7. `mellos_escalate(request_id?, summary, options[])`
8. `mellos_request_waiver(rule, reason, expires_at, scope_files?)`
9. `mellos_get_module_context(module_id?)`

---

## 七、质量量化与防刷分（双轨制）

**不设单一总分**（防止 Agent 为了刷分强行拆碎函数、堆砌废话注释——古德哈特定律），只看 **具体违规项 + 本次 diff delta + 趋势红线**。

1. **组织健康指标（Phase 2 免费获得）**：模块间工单频次（高频交互边直接暴露**康威定律边界划错**）、拒单率、升级率、越界拦截次数、逾期 Waiver 数。
2. **确定性硬指标（Phase 3a，基于 `tree-sitter` + `git`）**：单文件行数、单函数行数、最大嵌套深度、圈复杂度近似值、`TODO`/`FIXME`/`HACK`/`DEMO` 增量，以及 **Git 变更热点 × 复杂度**（优先盯“天天改又很复杂”的文件，借鉴 CodeScene Code Health 闭环思路 [10]）；同时监控**平均函数过短率**防恶意碎片化。
3. **语言插件层（Phase 3b，按需外部命令）**：
   - TS/JS：`tsc --noEmit`、`eslint`
   - Rust：`cargo clippy --message-format=json`、`cargo test`
   - Python：`ruff`、`pytest`
   - C++：检测到 `compile_commands.json` 时接入 `clang-tidy`；否则自动降级为 `tree-sitter` 基础指标，不报错阻塞。
4. **跨模型语义软评审（Phase 3b）**：按 diff 触发，优先选用**与模块负责人不同厂商的只读 Agent**（走 `headless` JSON 或 ACP），对照 `.mellos/conventions.md` 检查 Demo 残留、抽象泄漏、概念漂移。输出仅作为 `info`/`warning` 呈现，绝不自动改代码。

---

## 八、前端 UI 与 `xterm.js` 工程细节

### 1. 只做三个克制视图
- **总览图（Dashboard）**：支持切换 **卡片网格** 与 **模块依赖图**。节点展示：模块名、当前 Agent 徽章、边界等级徽章、状态灯、一句话在干嘛、顾虑计数、待办工单数、质量 delta 箭头；连线反映依赖关系与近期工单热度（非法依赖直接标红）。
- **焦点工作台（Focus）**：
  - 左栏：PM + 活跃/休眠模块列表（点休眠模块先看只读档案，一键唤醒）。
  - 中间：`xterm.js` 原生终端（默认单屏，最多双分屏对比）。底部极简状态条：Agent 标识、Worktree/单树、边界等级、“换班重开”、“切换 Agent”。
  - 右栏（可折叠，4 Tab）：`Charter & 决策` / `顾虑 & 豁免` / `工单收发` / `本次改动 & Scope Gate`。
- **裁决收件箱（Triage）**：只放 4 类必须打断人的事——升级冲突、Waiver 申请/到期、越界/红线告警、等待审批的会话（点击直达对应终端）。

### 2. Windows + `xterm.js` 关键坑处理
- **WebGL 上下文池化**：Chromium 每页通常限制 16 个活跃 WebGL 上下文 [5]，只给**当前可见**终端挂载 `@xterm/addon-webgl`（上限设为 4），切走时卸载 addon，并监听 `onContextLoss` 优雅降级到 DOM 渲染器 [5]。
- **断线重放与 UI 解耦**：`mellosd` 为每个活跃 PTY 维护固定大小环形缓冲（如 512 KB）。前端刷新、热更新或崩溃重开后，重连 WebSocket 先重放快照再接管实时流，Agent 进程不受任何影响。
- **进程树清理与幂等销毁**：每个 PTY 绑定 Windows **Job Object**（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），防止留下僵尸 Agent/MCP/PowerShell 进程；销毁状态机严格加锁幂等。
- **UTF-8 与 Resize**：显式初始化 UTF-8 环境避免中文 IME 乱码 [1]；窗口 resize 做 50 ms debounce 后再转发给 ConPTY。

---

## 九、自身仓库结构（方便 Dogfooding 自己管自己）

```text
Mellos Workstation/
├── .mellos/                    # 用自己管自己！
├── crates/
│   ├── mellos-core/            # 纯函数核心：配置校验、路径边界、状态机、升级规则（零 I/O）
│   ├── mellos-store/           # SQLite WAL 持久化与迁移
│   ├── mellos-adapters/        # agy / claude / codex / generic 适配器
│   ├── mellos-daemon/          # mellosd：HTTP/WS 服务、PTY 管理、Watcher、Scope Gate
│   ├── mellos-cli/             # mellos：hook / mcp / status / request 单二进制
│   └── mellos-metrics/         # tree-sitter 指标、Git 热点、语言插件与软评审
├── apps/
│   └── desktop/                # React/TS + xterm.js + Tauri v2 薄壳
└── docs/
```

---

## 十、分阶段推进路线与验收门禁

### Phase 0：协议验证与本机 CLI 实测（2–3 天，不写 UI）
- **做什么**：
  1. 在本机逐一核实 `agy` 1.6.0 与你已装的其他 Agent（`claude` / `codex`）的真实 `--help`、hook 拒绝语义（重点验证 `agy` fail-open）、MCP 配置与沙箱参数；
  2. 写出最小 `.mellos/` 模板与极简 `PreToolUse` 拦截原型；
  3. 在普通终端用 `PM + 模块 A + 模块 B` 试跑 1 个真实小需求。
- **验收门禁（Go/No-Go）**：确认 hook 能可靠拦截越界写；确认结构化拒单能拦住刻意塞入的 hack 而不陷入死循环；确认裸跑 Agent 零污染。

### Phase 1：垂直切片——Daemon + PTY + 最小前端（1.5–2 周）
- **做什么**：实现 `mellos-core`（配置解析与路径校验）、`mellos-daemon`（`portable-pty` + Job Object + WS 流 + 环形缓冲）、`agy` + `generic` 两个 adapter、最小 **Dashboard + Focus**（先浏览器直连，再套 Tauri v2 壳，含 WebGL 池化）。
- **Day-1 Windows 终端必测项**：微软拼音中文 IME（候选框位置 + 提交不乱码）、`Shift+Enter`、`Ctrl+C`/`Ctrl+V`、选中复制、resize 重绘、**刷新/关闭前端不杀后端 Agent**。
- **验收门禁**：在 Mellos Workstation 自身仓库启动 Dogfooding，稳定同时托管 3 个模块（1–2 个活跃 + 其余休眠）。

### Phase 2：治理闭环 + 多 Agent 补全（2–3 周）
- **做什么**：补齐 `claude` / `codex` adapter；上线 `mellos hook`、`mellos mcp` 与 `mellos` CLI 兜底；落地 SQLite 状态机、工单/结构化拒单/回合上限自动升级、顾虑分级、Waiver、换班不失忆；补齐 L1–L3 边界与 **Scope Gate**；支持按需 `git worktree`；上线 **Focus 右栏 + Triage 收件箱**。
- **验收门禁**：用至少 **2 种不同 Agent** 混编完成 3 个真实跨模块需求：至少实测通过 1 次越界拦截、1 次结构化拒单、1 次升级仲裁、1 次跨 Agent 换班交接。

### Phase 3：质量量化、依赖图与跨模型软评审（先 2 周核心，后持续演进）
- **做什么**：接入 `tree-sitter` + Git 热点确定性指标（delta & 红线）；Dashboard 增加模块依赖关系图（叠加近期工单热度）；接入 Rust + TS 语言插件（用于自身仓库）；接入跨模型只读 diff 软评审；最后按需开启低风险只读仲裁建议 Agent。
- **验收门禁**：连续 1 周日常使用，零静默越界、Triage 无明显通知噪音、至少捕获 1 次肉眼漏掉的质量退化或坏边界。

---

## 十一、下一步前只需你确认的 3 件事

其余决策我都已按上述方案拍板；如果你认可，只需要回复下面 3 点，下一步就可以直接进入 **Phase 0（本机实测与协议原型）**：

1. **是否接受 `Rust (mellosd/mellos) + Tauri v2 + React/TS + xterm.js` 栈？**（以及本机是否愿意/已装 Rust 工具链；如果更偏好全 TypeScript 快速迭代，我可以调整 Daemon 层选型。）
2. **本机目前装了哪些 Agent CLI？**（简报里已确认 `agy` 1.6.0；如果还有 `claude` / `codex` 等，Phase 0 会一并做真实参数核实。）
3. **Phase 0 的试验田**：直接拿 **Mellos Workstation 自身仓库**，还是你手头另一个已有小项目（如 C++ / TS）？

---

### 参考资料
- [1] Tauri v2 + WebView2 + `portable-pty` + `xterm.js` 与 Electron + `node-pty` 对比及 Windows 中文 IME / UTF-8 说明（来自联网检索及 Tauri 官方文档入口：[tauri.app](https://tauri.app/)）
- [2] `xterm.js` 官方文档：[xtermjs.org](https://xtermjs.org/)
- [3] Agent Client Protocol（ACP）开放规范：[agentclientprotocol.com](https://agentclientprotocol.com/)
- [4] Antigravity 官方文档 — `hooks.json`（含 `PreToolUse` fail-open 与 Windows `cmd.exe` 执行说明）、MCP 与权限/沙箱（来自联网检索 `antigravity.google`：[antigravity.google](https://antigravity.google/)，具体 `agy` 1.6.0 行为待本机核实）
- [5] 上次评审记录中的 Antigravity CLI 1.6.0 与 `xterm.js` v6 / WebGL 上下文限制整理：[2026-12-19-agy-view.md](file:///C:/Users/14293/Desktop/Mellos%20Workstation/docs/reviews/2026-12-19-agy-view.md)
- [6] Claude Code CLI 生命周期 hooks（`SessionStart`/`PreToolUse`/`Stop`）、`--mcp-config`、`--resume`、`--append-system-prompt`（来自联网检索 `claude.com` 官方文档与社区资料，具体版本参数待本机核实）
- [7] OpenAI Codex CLI `config.toml`、`sandbox_mode`、`codex exec --json`、`codex resume` 与 hooks 机制（来自联网检索 `openai.com` 及公开资料，具体版本参数待本机核实）
- [8] OpenAI Codex CLI Windows 沙箱、`[mcp_servers]` 配置、`CODEX_HOME` 与项目级 `hooks.json` trust 机制（来自联网检索 `openai.com` 及技术资料，具体语法与行为待本机核实）
- [9] `CODEX_HOME` 环境变量隔离配置说明（来自联网检索 `codex` CLI 使用资料，待本机核实）
- [10] CodeScene Code Health 与变更热点 × 复杂度思路：[codescene.com](https://codescene.com/)
