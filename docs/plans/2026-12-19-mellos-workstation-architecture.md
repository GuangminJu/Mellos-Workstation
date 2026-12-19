# Mellos Workstation 完整系统设计总纲（v1.0 终稿）

> **文档定位**：本设计为 **Mellos Workstation** 的唯一权威工程蓝图（取代早期草稿 [2026-12-19-agy-full-plan.md](2026-12-19-agy-full-plan.md)），并与线上协议单一真相源 [wire-protocol.md](wire-protocol.md) 配套使用。覆盖领域模型、磁盘契约、五态目录边界引擎、多 Agent 本机实测适配、右键秒进活对话、红黄脉搏心声与冲突对照卡、轻量语音接口、串行构建归因、安全基线、C++/多语言双轨质量门禁及 Rust + Tauri v2 + React/`xterm.js` 代码边界，目标为**零抛弃代码、克制高 ROI、按图直接施工**。

---

## 一、产品核心定义、已拍板约束与 v1.0 精简/增强基线

### 1. 这个软件是什么
**Mellos Workstation** 是一套面向真实工程开发的 **“目录即组织 + 人类深度在场共创” AI 工程指挥室**：
- **核心哲学**：不做让人无事可做的黑盒全自动代码工厂，而是把文件系统目录树直接映射为权责分明的研发团队，让用户作为 **BOSS / 首席架构师** 始终站在思考、品味与裁决的中心——枯燥实现交给目录负责人，你通过活脉搏树、一句话人话心声、语音播报/口述、3 秒插话与**冲突对照卡**全程参与其中。
- **核心护城河**：
  1. **递归目录组织树（五态模式）**：目录天然等于分工；上层 `Manager` 负责规划边界、显式新建/申请删除子目录、定规矩与验收；下层放权为自由实现 `Leaf`（如 `AGame/Source/GameCore`）后内部子目录不再限制；核心接口区用 `Contract` 严管、只读区用 `Frozen` 冻结、实验原型用 `Sandbox` 物理隔离，杜绝 Demo、混乱与 Hardcode。
  2. **活的脉搏与轻量冲突裁决**：目录节点与祖先路径连线实时呈现绿/黄/红状态；负责人遇到设计犹豫亮 🟡、发现安排越来越不通用或逼近红线时亮 🔴 暂停高风险写入并语音呼唤，你通过**冲突对照卡**并排看清上级工单与下级红灯理由，一句话拍板并自动双端抄送。
  3. **任意位置右键秒进正在工作的对话**：在软件目录树、Windows 文件资源管理器或 IDE 里右键任意文件夹，向上溯源找到归属负责人、识别其绑定的 Agent（`agy` / `codex` / `claude` / `generic`），零重启附着进它**正在工作的对话**。
  4. **严格分层的身份信封与认知同步**：所有输入严格区分 `👑 BOSS`、`🧭 MANAGER`、`🤝 PEER`、`⚙️ SYSTEM`，明确告知 AI 发生了什么；BOSS 越级拍板自动同步抄送直属上级，消除上下级认知分裂，并完整沉淀为**决策因果时间线**。

### 2. 已拍板硬性约束
| 决策项 | 最终拍板 |
| :--- | :--- |
| **软件本体技术栈** | **Rust**（常驻守护进程 `mellosd` + 单二进制 CLI `mellos`）+ **Tauri v2** 极薄壳 + **React 19 / TypeScript / `xterm.js`** |
| **终端组件与竞品** | 采用 `xterm.js` 直连本地二进制 WebSocket（不经 Tauri IPC）；不依赖 Pebrel |
| **Agent 绑定策略** | 彻底 Agent 无关，首批原生适配本机实测的 **`agy` (`1.6.0`)**、**`codex` (`0.159.2`)**、**`claude` (`2.1.312`)**，并支持任意 **`generic`** CLI 接入 |
| **服务工程类型** | 兼顾 **C++ 大型/游戏工程**（UE / CMake 等，默认单工作树 + 严格子树写锁 + 串行 Singleflight 构建）与 **常规多语言工程**（按需每节点 `git worktree`），质量插件按语言挂载 |
| **目录建/删权限** | 新建受管目录由上级显式声明五态之一（`Manager` / `Leaf` / `Contract` / `Frozen` / `Sandbox`）；删除非空或受管目录**一律由 BOSS 确认** |
| **语音能力（薄接口）** | 零模型包体膨胀：默认采用 **Windows 原生 WinRT `SpeechSynthesizer` TTS**，开放热插拔外部 **HTTP TTS / ASR Provider**，并原生兼容 **Windows `Win+H` 语音听写**与可选 PTT 快捷键路由 |
| **本体代码质量规范** | 严格贯彻 **Mellos Coding** 九大设计原则（边界解析、构造即合法、纯函数核心、显式反应无回调地狱、机制内聚、文件单一变更原因、事务性热重载、线程所有权转移、多态/状态分离） |

### 3. v1.0 最终拍板裁剪（6 项去过度工程）与生产加固（10 项高 ROI 增强）

#### 已明确裁剪的 6 项过度设计（严禁回流）
1. **移除“运行期人类编辑实时守卫（Live Human-Edit Guard）”**：完全信任现代 CLI 自带的精确匹配编辑工具；**仅保留休眠冷启动唤醒时的外部 `git diff` 摘要注入**（对比 `last_seen_commit` 与当前工作树）。
2. **移除 Win11 MSIX Sparse Package / COM `IExplorerCommand` DLL**：仅保留免管理员权限的 `HKCU` 注册表右键菜单 + IDE 外部工具一键导出配置片段。
3. **移除内置重型 ONNX / Whisper 离线神经语音模型**：绝不在安装包中捆绑数百 MB 权重；改用极薄 `mellos-voice` 接口（默认 Windows 原生 WinRT TTS + 外部 HTTP TTS/ASR 热插拔 + 兼容 Windows `Win+H` 听写）。
4. **用轻量“冲突对照卡（Conflict Comparison Card）”取代重型多轮三方辩论引擎（Huddle）**：不再维护多轮辩论状态机，改为并排呈现“上级工单 vs 下级红灯理由”+ BOSS 一句话拍板自动双端抄送 + 按需一键开双分屏终端。
5. **移除专用 `transfer_files` 跨目录搬迁协议**：跨目录重构直接通过父节点下发带 `group_id` 的关联工单或 BOSS 审批的 `Waiver` 完成。
6. **移除重型存量仓库 AI 自动扫描向导**：接入存量工程（Brownfield）时直接打开目录初始化最小 `.mellos/`，用户在目录树里**右键任意文件夹**即可标记为 `Manager` / `Leaf` / `Contract` / `Frozen` / `Sandbox`。

#### 已纳入 v1.0 必做的 10 项高 ROI 生产能力
1. **串行 / Singleflight 构建与测试执行器 + 编译器错误归属溯源**：`mellosd` 串行化构建/测试任务避免重型构建锁互踩，并用 `resolve_owner` 将编译/测试报错路径精准归因到“本节点自错”或“跨节点/契约破坏”。
2. **多工作区守护进程隔离 + `.git/HEAD` 分支切换监听**：单 `mellosd` 隔离服务多仓库，会话按 **`(workspace_id, branch, node_id)`** 复合键索引，切分支时自动感知并隔离旧分支会话，杜绝跨分支上下文串台。
3. **最大并发活跃 Agent 上限 + 唤醒策略 + 顶栏急停开关（Emergency Brake）**：可配 `max_active_agents` 与唤醒淘汰/排队策略；顶栏常驻醒目急停按钮一键要求全部 Agent 停手、暂存非 BOSS 消息并阻断工单完结（不挂起 Agent 进程，BOSS 仍可与其对话），状态持久化。
4. **优雅交接（`<= 10` 行 `HANDOFF.md`）+ 429/崩溃一键故障切换（Failover Hot-Swap）**：上下文膨胀时一键浓缩 `<= 10` 行交接单清爽重开；遇到限流 `429` 或进程崩溃时一键无缝切到备用 Agent（`fallback_agents`）。
5. **崩溃/重启战场持久化（SQLite WAL）**：断电或重启后完整恢复脉搏树红黄状态、未处理警报、待批事项、工单与各节点可恢复 `session_id`。
6. **轻量关联工单（`group_id`）**：工单增加可选 `group_id` 字段，把一次契约升级及多个下游适配工单轻量串联，无需重型分布式事务。
7. **显式实验沙盒目录模式（`mode = "sandbox"`）**：允许在沙盒目录自由做原型验证，但 `TreeTopology`、写入门禁、`Scope Gate` 与依赖扫描**硬禁止任何正式节点引用或写入沙盒路径**。
8. **简报卡 / BOSS 发言条支持 `Ctrl+V` 截图粘贴**：剪贴板图片保存为 `%LOCALAPPDATA%\mellos\tmp\<workspace_id>\screenshots\` 下的受管临时文件，并统一经 `[IMAGE: <abs_path>]` 随 BOSS 结构化信封投递（兼容全部内置与自定义 Agent）。
9. **决策因果时间线视图（Decision Causal Timeline）**：串联 `黄/红心声 → BOSS 裁决/豁免 → 工单变更 → Git Commit Hash`，全链路可审计。
10. **本地 `mellosd` 安全基线**：严格仅监听 `127.0.0.1` + 严格 `Origin` 白名单防 DNS 重绑定 + 每用户随机 `%LOCALAPPDATA%\mellos\daemon.key`（与 Agent 进程独占 `MELLOS_TOKEN` 彻底物理隔离）。

---

## 二、总体分层架构

```mermaid
flowchart TB
    subgraph L5["第五层：桌面指挥室前端 (React 19 / TS + xterm.js + Tauri v2 极薄壳)"]
        UI_Studio["主工作台 Studio (脉搏树 + 3秒简报/冲突对照卡 + xterm.js + 右侧4Tab)"]
        UI_Topo["全局拓扑与依赖热力图 (含 Sandbox 非法依赖标红)"]
        UI_War["裁决收件箱 War Room (红灯 / 删目录审批 / 豁免 / 门禁报警)"]
        UI_Popup["右键极简浮窗 Quick Popup"]
        UI_Top["顶栏控制条 (工作区/分支 + 参与深度 + 语音/PTT + 急停开关)"]
    end

    subgraph L4["第四层：本地控制面守护进程 (mellosd，Rust 独立常驻，仅 127.0.0.1)"]
        API["本地 HTTP/JSON + WS (X-Mellos-Key / ws-ticket / Origin 白名单 / Bearer MELLOS_TOKEN)"]
        Orch["显式反应编排器 (Direct Reaction Orchestrator + 并发上限 + 急停控制)"]
        PTY["PTY 托管引擎 (ConPTY + Win32 Job Object + 512KB 环形缓冲)"]
        Lock["子树写锁 / Git Worktree 协调器 + Scope Gate + Sandbox 隔离"]
        Build["串行 / Singleflight 构建测试器 + 报错路径归属"]
        Watch["FS Watcher + .git/HEAD 分支切换监听器"]
        Voice["极薄语音接口 (WinRT TTS 默认 + 外部 HTTP TTS/ASR + 播报队列)"]
        Metrics["双轨质量引擎 (tree-sitter + Git 热点 + 语言插件 + 反 Demo 审查)"]
        Store["SQLite WAL 战场持久化 (按 workspace_id + branch + node_id 隔离)"]
    end

    subgraph L3["第三层：桥接与系统外壳 (mellos CLI + Win Shell)"]
        CLI["mellos 单二进制 (open / attach / init / tool / tools / shell-install)"]
        Shell["Windows 集成 (免管理员 HKCU 右键菜单 + IDE 外部工具片段)"]
        Adapters["Agent 适配层 (agy 1.6.0 / codex 0.159.2 / claude 2.1.312 / generic)"]
    end

    subgraph L2["第二层：纯函数领域核心 (mellos-core，零 I/O)"]
        Core["TreeTopology / resolve_owner / 五态权限 / 身份信封 / 脉搏与工单 / 报错归因 / 宪章编译"]
    end

    subgraph L1["第一层：仓库内治理真相源 (纯文本可入 Git)"]
        GitRoot["工程根 .mellos/ (project.toml / STANDARDS.md / waivers.toml / decisions/)"]
        GitNode["各受管目录 .mellos/ (node.toml / CHARTER.md / DECISIONS.md / 可选本地 HANDOFF.md)"]
    end

    UI_Studio <-->|"二进制 WS PTY + 事件 WS"| API
    UI_Topo <-->|"HTTP + 事件 WS"| API
    UI_War <-->|"HTTP + 事件 WS"| API
    UI_Popup <-->|"二进制 WS PTY"| API
    UI_Top <-->|"HTTP + 事件 WS"| API

    Shell -->|"mellos open path"| CLI
    CLI <-->|"127.0.0.1 HTTP (X-Mellos-Key / Bearer MELLOS_TOKEN)"| API
    Adapters -->|"mellos tool (all agents)"| CLI

    API --> Orch
    Orch --> Core
    Orch --> PTY
    Orch --> Lock
    Orch --> Build
    Orch --> Store
    Orch --> Voice
    Watch --> Orch
    Metrics --> Orch
    PTY -->|"ConPTY + MELLOS_TOKEN"| Adapters

    Core -->|"事务性 Verify-Prepare-Commit 加载"| GitRoot
    Core -->|"扫描构建不可变目录树"| GitNode
```

### 六条不可妥协的架构铁律
1. **结构化治理控制面 + 受控终端信封投递**：绝不靠正则刮 `xterm.js` 屏幕猜状态；所有心声播报、建删目录、工单流转、豁免申请与构建归因一律走 [wire-protocol.md](wire-protocol.md) 的 `mellos tool` 结构化协议（所有 Agent 唯一的上报通道）。向活跃 Agent 终端送入开场简报、BOSS 发言与系统通知时，走**终端信封投递队列**：终端开启括号粘贴（`ESC[?2004h`）且静默 1.5 秒才以一次括号粘贴 + 回车送入；未开启括号粘贴的 CLI 收不到投递，消息留在队列。新会话（`Fresh`）的第一条消息等 BOSS 在该终端敲过一次键再投递——三家 CLI 新会话都可能先出选择画面（信任文件夹等），注入的回车会选中默认项（Claude 的默认是 "No, exit"）。按 PTY 维护 `pause_non_boss` 门控。
2. **守护进程与 GUI 生命解耦 + 战场持久化**：`mellosd` 独立常驻；前端刷新、热更新或关闭窗口时，活跃 Agent 会话零中断并重放 512 KB 屏幕环形缓冲；机器崩溃或重启后，SQLite WAL 完整恢复脉搏树、未决警报、审批队列、急停状态与各分支会话记录。
3. **PTY 字节流直连本地 WebSocket**：前端 `xterm.js` 直接连接 `ws://127.0.0.1:<port>/ws/pty/:pty_id` 二进制帧，**严禁经 Tauri IPC 转发**，降低延迟且随时可在浏览器调试或替换桌面壳。
4. **纯函数领域核 + 显式反应链**：所有规则判定都在无 I/O 的 `mellos-core` 中完成；跨子系统联动由 `mellos-daemon` 编排器按显式调用树顺序驱动（**无全局事件总线回调地狱**）。
5. **不可绕过的基线相对最终闸门**：不管接入的 Agent 是否启用原生沙盒，代码提交或工单完成前 100% 经过**基线相对 `Scope Gate`**（审计自 `base_commit` 以来的工作树变更与非门禁提交、`--no-renames -z` 防漏检、硬阻断 `.mellos/` 受保护配置篡改与 `Sandbox` 违规引用、Git 失败时 fail-closed）。
6. **对裸跑零污染 + 安全最小权限**：不改任何 Agent 客户端的配置、不注入钩子或 MCP；所有 Agent 经环境变量 `MELLOS_TOKEN` 调用 `mellos tool` 上报；同时 `mellosd` 仅绑定 `127.0.0.1`，严格隔离 `X-Mellos-Key` 与 `MELLOS_TOKEN` 路由权限域。

---

## 三、递归目录组织树模型（Directory Tree = Org Chart）

### 1. 五种目录节点模式与权限矩阵

以 `AGame` 工程为例，目录结构直接表达汇报树、边界、自由度与实验隔离：

```text
AGame/                              [Manager]   项目总负责人：规划顶层结构、全局红线、顶层构建
├── Docs/                           [Leaf]      文档负责人（内部自由）
├── ThirdParty/                     [Frozen]    冻结只读区（无 AI，全员禁止修改）
├── Build/                          [Frozen]    构建产物（忽略区，无 AI）
├── Prototypes/                     [Sandbox]   实验沙盒区（允许快速试错，正式节点严禁引用）
└── Source/                         [Manager]   源码架构负责人：拆分子系统、定义契约、验收集成
    ├── Shared/                     [Contract]  公共接口与核心协议区（变更强制审批）
    ├── GameCore/                   [Leaf]      核心玩法负责人（内部完全自由，不再向下拆 AI）
    │   ├── Combat/                 (自由目录：无 .mellos，归 GameCore 全权组织)
    │   ├── Inventory/              (自由目录：归 GameCore 全权组织)
    │   └── Rules/                  (自由目录：归 GameCore 全权组织)
    └── Rendering/                  [Leaf]      渲染负责人（内部完全自由，严禁越界改 GameCore）
```

> **存下来的模式只有四种：`unit` / `contract` / `frozen` / `sandbox`。** `Manager` 与 `Leaf` 不是模式，而是 `unit` 在目录树里的位置：有子单元就是 Manager，没有就是 Leaf，由拓扑推出、从不写进 `node.toml`。下表前两行描述的是同一种 `unit` 在两种位置上的表现；本文其余各处的 `Manager` / `Leaf` / “五态”均按此理解。子单元由本单元自己或它的直属上级（或 BOSS）创建。

| 节点模式 | 独立 AI | 新建子目录规则 | 删除子目录规则 | 代码写权限 | 隔离与依赖硬不变量 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`Manager`** | 有 | 显式声明子目录模式（`Manager` / `Leaf` / `Contract` / `Frozen` / `Sandbox`）与初始宪章 | 空且无受管子节点可直接删；**非空或含受管节点一律弹 BOSS 确认** | 与所有节点同一条规则：**本目录中不属于任何子节点目录的文件全权 R/W**（如根 `CMakeLists.txt`）；子节点目录内的文件归子节点，**硬禁止越级写** | 仅允许在显式声明下扩展受管树 |
| **`Leaf`** | 有 | 本子树内自由增删任意子目录（普通文件系统操作，不创建新 AI） | 本子树内自由重构内部目录，严禁触碰外部 | 同一条规则；因无子节点，即**本子树内全权 R/W**，外部目录只读 | 不再向下拆 AI；`allowed_deps` **禁止包含任何 `Sandbox` 节点** |
| **`Contract`** | 可选（极保守） | 需上级或 BOSS 审批 | **一律由 BOSS 确认** | 每次修改自动触发审批与关联下游通知（建议配 `group_id` 关联工单） | 高严管；严禁引用 `Sandbox` |
| **`Frozen`** | 无 | 禁止 | 禁止 | 全局只读 / 忽略 | 不可有受管子节点 |
| **`Sandbox`** | 可选（默认有） | 内部自由做原型/验证，不创建受管子节点 | 删除非空仍需 BOSS 确认（防止误删实验成果） | 仅本沙盒子树内 R/W，外部只读 | **单向硬隔离**：不允许有受管子节点；`Scope Gate` 与依赖扫描**严格禁止任何正式节点（`Manager`/`Leaf`/`Contract`）引用、include/import 或写入 `Sandbox` 路径**；支持可选 `expires_at` 过期提醒 |

### 2. 零摩擦接管存量仓库与动态生长
- **存量工程接管（无重型 AI 扫描向导）**：打开任意既有仓库时，仅在根目录创建最小 `.mellos/project.toml` 与根 `node.toml`（`mode = "manager"`）。用户在左侧目录树中**右键任意文件夹 → 设为 `Manager` / `Leaf` / `Contract` / `Frozen` / `Sandbox`**，立即走事务性校验并写入对应 `node.toml`。
- **升级分裂（`PromoteLeafToManager`）**：当 `GameCore` 长大到职责分化时，直属上级 `Source`（或 BOSS）把它拆成若干子单元（它因此成为 Manager，无需改写自身模式），并为选定的子目录（如 `Combat/`、`Inventory/`）原子写入各自的 `node.toml`（默认 `mode = "unit"`，可逐个声明为 `contract` 等）与 `CHARTER.md`，历史决策保留在父级。
- **合并回收（`MergeIntoParent`）**：经 BOSS 确认后将过碎子节点撤岗，代码与历史决策并回父节点。

### 3. 仓库内纯文本契约（Git 真相源）

治理真相存放在对应目录 `.mellos/` 下随代码演进；高频运行态与敏感凭据留在 `%LOCALAPPDATA%\mellos\`，绝不污染 Git。

#### 项目根 `AGame/.mellos/project.toml`
```toml
schema_version = 1
name = "AGame"

[git]
default_mode = "single_worktree"     # "single_worktree" | "per_node_worktree"
sparse_worktree = true               # 默认 true：per_node_worktree 用 --cone 稀疏签出，跳过 UE Content/ThirdParty
auto_push = false                    # 硬性约束：永远禁止自动 push 或改写历史

[governance]
max_order_rounds = 3                 # 协商来回上限，超出自动升级亮红
soft_pause_on_red = true             # 红灯警报自动暂停该节点高风险写入
max_recommended_depth = 3            # UI 提示防止官僚层级过深
default_participation = "lead"       # "co_create" | "lead" | "focus"

[concurrency]
max_active_agents = 4                # 同工作区最大同时活跃 Agent 数
wake_policy = "lru_evict"            # "on_demand" | "lru_evict" | "queue" | "reject_when_full"
idle_sleep_minutes = 30              # 空闲自动优雅休眠时间（尚未实现：目前只解析并保存，不会让 Agent 休眠）

[build]
build_cmd = "cmake --build build --config Debug"
test_cmd = "ctest --test-dir build --output-on-failure"
singleflight = true                  # 同一构建/测试请求合并去重，不同任务串行排队

[voice]
enabled = true
announce_policy = "red_and_watched"  # "muted" | "red_only" | "red_and_watched" | "studio_all"
tts_provider = "winrt"               # "winrt"（Windows 原生零膨胀默认） | "http"
asr_provider = "none"                # "none"（配合 Windows Win+H 听写） | "http"
ptt_hotkey = "Alt+Space"

# 可选：启用外部 HTTP TTS/ASR 时配置
# [voice.tts_http]
# endpoint_url = "http://127.0.0.1:8880/v1/audio/speech"
# voice_id = "alloy"
# api_key_env = "MELLOS_TTS_API_KEY"
#
# [voice.asr_http]
# endpoint_url = "http://127.0.0.1:8881/v1/audio/transcriptions"
# model = "whisper-1"
# api_key_env = "MELLOS_ASR_API_KEY"

[metrics]
languages = ["cpp", "rust", "ts"]
cpp_compile_commands = "build/compile_commands.json"
anti_demo_reviewer_agent = "codex"   # 可选：优先采用与写码节点不同厂商的只读模型
```

#### 各受管目录 `<dir>/.mellos/node.toml`
```toml
schema_version = 1
id = "source/game-core"              # 根节点推荐使用 "root" 或工程短名
display_name = "GameCore"
mode = "unit"                        # "unit" | "contract" | "frozen" | "sandbox"
agent = "agy"                        # "agy" | "codex" | "claude" | "generic" | 自定义名
fallback_agents = ["codex", "claude"] # 429/崩溃一键故障切换候选链
git_mode = "inherit"                 # "inherit" | "single_worktree" | "per_node_worktree"
watch_voice = false                  # BOSS 是否对该节点开启黄灯也语音播报
agent_sandbox = false                # 可选：是否启用 Agent 原生沙盒（codex/agy 支持，不支持则拒绝启动）
allowed_deps = ["source/shared"]     # 强校验：禁止引用任何 mode = "sandbox" 节点
public_api_globs = ["Public/**/*.h"]


# 仅 mode = "contract" 时生效：
# allowed_readers = ["source/game-core", "source/rendering"]
# approver = "boss"                  # "parent" | "boss"

# 仅 mode = "sandbox" 时可选：
# expires_at = "2027-01-15T00:00:00Z"
```

#### 质量宪章继承链与交接单
- 根目录 `.mellos/STANDARDS.md` 声明全局工程标准（内置 Mellos Coding 核心原则：构造即合法、边界强解析、纯函数核心、单文件单一职责、严禁 Demo/占位假实现/Hardcode）。
- 各受管目录 `.mellos/CHARTER.md` 声明四段必填内容：**核心使命**、**非职责边界**、**对外契约与核心不变量**、**反腐化与发声红线**（遇到 Hardcode、Demo 敷衍或**同类特例补丁连续出现 ≥ 2 次导致通用性退化**时，必须调用 `share_thought(level="yellow"|"red")` 向 BOSS 坦白）。
- 本地优雅交接单 `<dir>/.mellos/HANDOFF.md`（建议列入 `.gitignore` 并同步存于 SQLite）：严格限制 **`<= 10` 行**（当前目标 / 已完成 / 下一步 / 已知坑点 / 关联工单），在换班重开或切换备用 Agent 时自动编译进启动简报，杜绝上下文腐化。

### 4. 治理权威与显式 BOSS 事务生效（Verify → Prepare → Commit）
- **Waiver 权威源在 SQLite WAL**：所有豁免（`Waiver`）均以 `mellosd` 的 SQLite WAL 为唯一权威真相源；仓库内的 `.mellos/waivers.toml` 仅为 BOSS 审批后的只读导出快照，直接修改磁盘文件不会绕过审批生效。
- **磁盘 `.mellos/` 变更不静默热加载**：FS Watcher 检测到仓库内 `.mellos/` 配置变更时，**绝不静默生效**（防止 Agent 自行修改 `node.toml` 扩大写权限），而是置位 `disk_config_pending` 并广播 `TreeUpdated`，前端展示醒目的 **BOSS Apply** 横幅，仅在 BOSS 显式点击确认（调用 `POST /api/v1/workspaces/:id/reload`）时执行三步事务切换：
  1. **Verify**：边界解析为强类型，校验根节点必为 `unit`、`Contract`/`Frozen`/`Sandbox` 均无受管子节点、所有 `id` 唯一、所有 `allowed_deps` 存在且**不指向 `Sandbox` 节点**；
  2. **Prepare**：构建不可变 `TreeTopology` 新快照与权限集；
  3. **Commit**：无失败原子切换指针并清空 `disk_config_pending`；任一步失败保留旧合法拓扑并在 UI 精准标出出错文件与字段键名。

---

## 四、严格身份信封、冲突裁决同步与因果时间线

### 1. 四类分层身份来源
| 身份等级 | 标识 | 触发渠道 | 权威与 AI 行为契约 |
| :--- | :--- | :--- | :--- |
| **L0 · 最高裁决** | `👑 BOSS` | 右键直连终端、简报卡/冲突对照卡拍板、语音指令、Triage 审批 | 必须 100% 坦诚陈述风险与代价；BOSS 听完风险明确拍板后立即落实并沉淀决策记录 |
| **L1 · 上级委派** | `🧭 MANAGER:<node>` | 仅允许经由 `mellosd` 控制面工单通道 | 负责架构拆解、边界协同与验收；若安排破坏通用性或违背宪章，下级有权**结构化拒单**并亮 🟡/🔴 |
| **L2 · 同级协作** | `🤝 PEER:<node>` | 仅允许经由 `mellosd` 控制面工单通道 | 平等接口请求与协商，抄送共同父节点；无强制命令权 |
| **L3 · 客观系统** | `⚙️ SYSTEM` | 守护进程自动生成 | 启动简报（`session_brief`）/ 恢复增量（`session_resumed`）、冷启动外部 `git diff` 摘要、越界拦截、构建错误归因、Scope Gate 结果、Waiver 到期、切分支通知、急停广播、BOSS 越级抄送 |

### 2. 双凭证路由隔离、安全边界实话实说与自动认知同步
- **双凭证通道隔离与诚实信任边界**：Agent 进程仅接收内存绑定 `(workspace_id, branch, node_id, launch_id)` 的随机 `MELLOS_TOKEN`（`SessionToken` 编译期禁止明文打印与序列化），只能访问 `POST /api/v1/agent/tool/:name`；UI 与管理 CLI 持有 `%LOCALAPPDATA%\mellos\daemon.key`（当前用户 ACL、`X-Mellos-Key`）访问管理接口。该机制严格阻断浏览器/跨源 CSRF 与 Agent 误调 BOSS 接口；同时诚实声明：若未启用独立 OS 沙盒/容器，同操作系统用户下的本地进程在文件系统层面共享用户权限，因此代码写边界的最终防线由 `per_node_worktree` / Agent 原生沙盒 + 不可绕过的 **Scope Gate** 承担。
- **信任模型（2026-12-19 拍板：好用为主，协作模型）**：Agent 被视为会犯错但配合的协作者，治理防的是失误、越界与质量下滑，**不防被劫持的 Agent**。Agent 与 BOSS 同为一个操作系统用户且默认关闭权限确认，能读到 `daemon.key` 的进程就能冒用 BOSS 的裁决接口（批准豁免/删除、解除急停、覆盖构建命令），双凭证隔离挡不住这一点。守护进程只做到最小暴露：`MELLOS_DAEMON_KEY`、`MELLOS_RUNTIME_DIR` 不进入 Agent 环境，Agent 只拿到自己的 `MELLOS_TOKEN` 与 `MELLOS_DAEMON_URL`。需要硬边界时，方向是让 Agent 以独立操作系统身份或容器运行，而不是换一种方式藏密钥。
- **自动补全触发上下文与截图附件**：无论右键目录、简报卡发言还是语音指令，系统自动构造结构化信封（含可选 `Ctrl+V` 截图路径）：
  ```text
  [MELLOS EVENT | WHO: BOSS (brief_card) | TRIGGER: AGame/Source/GameCore/Combat | ACTIVE_ORDER: ord_12]
  [IMAGE: C:/Users/.../AppData/Local/mellos/tmp/ws_agame/screenshots/att_01.png]
  [BOSS]: 先别打装备栏特例补丁了，把通用属性修改器抽干净，我批你多花一轮时间。
  ```
- **BOSS 越级拍板的自动双端抄送**：当你直接对底层 `Leaf` 拍板或通过**冲突对照卡**裁决工单冲突时，`mellosd` 纯函数 `sync_recipients_on_boss_ruling` 自动向直属上级（及关联节点）投递 `⚙️ SYSTEM`（`boss_override_cc`）回执，写入双方 `DECISIONS.md`，消除上下级认知分裂。
- **决策因果时间线（Decision Causal Timeline）**：SQLite `timeline` 表显式记录因果链：`Thought (🟡/🔴) → BOSS Ruling / Conflict Ruling / Waiver / Directory Approval → WorkOrder 更新 → Git Commit Hash`（由 Scope Gate 提交时回填），在右侧栏 `Charter & Decisions` 中随时回溯任何历史设计为何如此拍板。

---

## 五、高参与感体验：脉搏目录树、冲突对照卡、截图粘贴与轻量语音

### 1. 四级脉搏信号与路径冒泡着色
节点通过 `share_thought(level, category, summary, evidence, options?, related_order_id?)` 主动表达真实判断（强制 `<= 140` 字说人话 + 文件/工单证据，严禁吐原始日志）：

| 信号级别 | 节点与路径视觉表现 | 系统动作 | 适用场景 |
| :--- | :--- | :--- | :--- |
| **🟢 正常** | 平静冷色/绿色微光 | 安静推进，不打扰 | 清晰符合宪章的常规开发 |
| **💭 Note** | 不改路径颜色，进右侧心声流 | 静默记录 | 分享关键设计选择，让你感知团队脉动 |
| **🟡 Yellow** | 节点及**整条上级父路径**染琥珀黄 | 默认不锁写入（`CoCreate` 模式可暂等确认）；标星节点可语音提示 | 设计取舍拿不准、需求有模糊、闻到坏味道 |
| **🔴 Red** | 节点及**整条上级父路径**染警示红脉冲 + 简报/冲突卡 + **自动语音播报** | **默认触发 Soft-Pause**（置 `PausedForBoss`、阻塞工单完结/提交，并开启 PTY `pause_non_boss` 暂存非 BOSS 消息；`👑 BOSS` 对话与只读畅通，直到 BOSS 定调） | **严重怀疑安排越来越不通用**、连续打特例补丁、被迫写 Hardcode/Demo、越界、豁免到期 |

> **折叠不漏报**：折叠父目录（如 `Source`）时，其行尾与祖先连线依然实时透出下级冒泡的红/黄点与未处理计数角标。

### 2. 三档参与深度滑块 + 顶栏急停开关（Emergency Brake）
- **`CoCreate`（深度共创）**：重要模块动工前先发 🟡 简报思路，等你顺嘴点拨再写码；
- **`Lead`（带队默认）**：正常推进，🟡 亮线邀请插话，🔴 暂停并语音呼唤拍板；
- **`Focus`（免打扰）**：仅 🔴 和高危审批（删非空目录/豁免）打断并播报；
- **急停开关（Emergency Brake / Pause All）**：顶栏常驻醒目红钮，一键触发全局/当前工作区冻结（阻塞全部工单完结/提交、对每个活 PTY 开启 `pause_non_boss` 暂存所有 `MANAGER`/`PEER` 消息并立刻向活 PTY 下发 `⚙️ SYSTEM:emergency_brake` 停手指令，同时放行 `👑 BOSS` 介入指令），持久化至 SQLite WAL 直至 BOSS 手动解除。

### 3. 三秒简报卡、轻量“冲突对照卡”与 `Ctrl+V` 截图粘贴
选中活跃 🟡/🔴 节点时，终端上方自动展开极简卡片，不逼你翻数百行滚动日志：
- **普通 🟡/🔴 简报卡**：一句话人话直觉 + 证据文件 + 可选方案对比 + 一行 BOSS 回复框（支持 **`Ctrl+V` 粘贴剪贴板截图**并实时预览缩略图）。
- **冲突对照卡（Conflict Comparison Card）**：当红灯关联了上级工单（`related_order_id`）或触发拒单升级时，自动以**左右并排视图**展示：
  - **左侧 · 上级工单**：上级 `Manager` 的工单目标（`intent`）与验收标准（`acceptance_criteria`）；
  - **右侧 · 下级红灯理由**：下级节点触发红灯的原因、违规条款、代码证据与备选建议；
  - **底部 · 1 秒裁决栏**：BOSS 输入一句话裁决（支持 `Ctrl+V` 截图粘贴）并点选动作（`推翻/调整上级工单` / `维持上级要求` / `批准限时豁免` / `转入观察清单`），系统立刻解除 Soft-Pause、更新工单状态、写入双方 `DECISIONS.md` 与因果时间线、并**自动抄送上下级双方**；如需当面细聊，一键点 **Split Terminal（双分屏终端）** 同时打开父子节点 `xterm.js`。

### 4. 极薄双向语音接口（`mellos-voice`，零模型包体膨胀）
放弃笨重的内置 ONNX/Whisper 权重包，保持极简清晰的薄语音抽象：
- **听（TTS 播报队列）**：
  - 仅 `Red`、高危 BOSS 审批及标星关注节点的 `Yellow` 进入串行播报队列（`Green`/`Note` 永远静音），并发自动排队去重合并，单条 `<= 15` 秒且先报模块名（绝不念代码）；
  - **默认引擎**：**Windows 原生 WinRT `SpeechSynthesizer`**（零体积、离线即用、零额外进程依赖）；
  - **热插拔扩展**：支持在设置中一键切换到外部 **HTTP TTS Provider**（兼容 OpenAI Audio Speech / Fish Speech / 本地自建服务，经 `PUT /api/v1/workspaces/:id/voice-config` 事务热切换）。
- **说（语音输入与路由）**：
  - **零成本原生输入**：完全兼容 **Windows 系统自带 `Win+H` 语音听写**，在简报卡、冲突对照卡、BOSS 快捷栏或终端焦点中即按即说；
  - **可选 PTT + 外部 HTTP ASR**：配置外部 HTTP ASR Provider 后，支持全局 PTT 快捷键录音转写并调用 `POST /api/v1/workspaces/:id/voice/ptt-transcript`，默认路由至当前焦点或最近红灯节点（支持口述点名目录路由），统一封装为 `[WHO: BOSS | TRIGGER: VoiceCommand]` 信封。

---

## 六、目录右键直达、多工作区/分支隔离与本机实测 Agent 适配矩阵

### 1. 极简无痛的右键触发入口
- **软件内目录树右键**：打开/聚焦活对话、极简浮窗打开、新建受管子目录、**右键标记节点模式（`Manager`/`Leaf`/`Contract`/`Frozen`/`Sandbox`）**、升级为 `Manager`、优雅交接（`HANDOFF.md`）、切换 Agent、标星语音关注、申请删除目录。
- **Windows 资源管理器右键（免管理员、零 DLL）**：
  - 仅写入干净的 `HKCU\Software\Classes\Directory\shell\MellosOpen` 与 `Directory\Background\shell\MellosOpen`，执行 `mellos.exe open "%V"`（不引入复杂的 MSIX Sparse Package 或 COM DLL，卸载零残留）。
- **IDE 右键集成**：内置导出 VS Code / JetBrains Rider / Visual Studio 外部工具配置片段，一键调用 `mellos.exe open "<dir>" --popup`。

### 2. 多工作区隔离、`.git/HEAD` 分支监听与四态路由
- **复合会话键 `(workspace_id, branch, node_id)`**：
  - 单 `mellosd` 守护进程可同时管理多个仓库，状态完全按 `workspace_id` 隔离；
  - 每个节点的会话映射精确绑定到 `(workspace_id, branch, node_id)`；
  - `mellosd` 持续监听各仓库 `.git/HEAD`（及指向的 ref）：检测到分支切换时广播 `BranchSwitched`，优雅挂起旧分支的活跃 PTY/会话并切换索引到新分支，杜绝 `feature-a` 的对话历史误操作 `main` 代码。
- **最大并发活跃 Agent 与唤醒策略**：
  - 唤醒节点前检查工作区当前活跃数是否达到 `max_active_agents`（默认 `4`）；满额时严格按 `wake_policy` 执行（`lru_evict` 自动给最久未聚焦空闲节点生成 `<= 10` 行 `HANDOFF.md` 后优雅休眠，或 `queue` / `reject_when_full`）。
- **`mellos open <path>` 四态确定性路由**：
  1. **向上溯源**：规范化 `<path>` → 定位所属工作区 → 纯函数 `resolve_owner(tree, rel_path)` 命中归属节点，并保留 `clicked_rel_path` 写入切入事件；
  2. **查 `(workspace_id, branch, node_id)` 运行态**：
     - **态 1 · 正在工作（Live PTY 存活）**：**绝不重启、绝不抢锁**，直接激活主窗或 `--popup` 附着唯一实时 PTY 广播流，重放最近 512 KB 屏幕内容；
     - **态 2 · 休眠（存在同分支历史启动记录）**：在 `per_node_worktree` 或 `single_worktree` 且最近启动分支与当前分支一致时，优先按适配器按目录续聊（`ContinueLastInDir`，如 `claude --continue` / `codex resume --last` / `agy --continue`），若检测到切换了分支则强制 `Fresh` 防止跨分支串台；**续聊不再重复粘贴完整 `SessionBrief`**，仅在外部 `git diff`、`HANDOFF.md` 或宪章摘要确有变化时注入精简 `SYSTEM:session_resumed` 增量提示；
     - **态 3 · 从未启动或跨分支首次启动**：走 `Fresh` 启动新会话，注入完整编译宪章 `SYSTEM:session_brief` 并持久化本次 `launch_id` / `base_commit` / 外部脏文件基线摘要；
     - **态 4 · 陌生非受管目录**：弹出微引导卡——“初始化为 Mellos 工作区”或“仅在此临时启动 AI”。

### 3. 优雅交接（`HANDOFF.md`）与 429/崩溃一键故障切换（Failover Hot-Swap）
- **优雅交接**：当单个对话轮次过长或上下文发散时，点击“优雅交接”触发 `POST /api/v1/workspaces/:id/nodes/:node/handoff`：生成严格 **`<= 10` 行** 的 `HANDOFF.md`（并存 SQLite），干净关闭旧 PTY，立即以全新上下文 + `HANDOFF.md` + `CHARTER.md` 重启，零历史包袱。
- **故障一键热切**：当 `mellosd` 监测到 API `429` 限流、配额耗尽或 PTY 异常崩溃时，推送 `NodeRuntimeChanged(failover_recommended = true)`，前端焦点条亮出“一键切至备用 Agent（如 `codex` / `claude`）”按钮，调用 `/switch-agent` 自动保存交接单、切换适配器并无损续做当前工单。

### 4. 四大内置 Agent 适配矩阵（`mellos-adapters` — 本机实测核验）

能力声明驱动（Capability-Driven），主流程零散落 `if agent == "..."` 硬编码。下表严格区分 **2026-12-19 本机终端实测已验证参数** 与 **降级回退策略**：

| Adapter | 本机实测路径与版本 | 已验证启动 / 恢复 / 治理通道（Route A 最终实现） | 截图附件、沙盒与回退策略 |
| :--- | :--- | :--- | :--- |
| **`agy`** | `%USERPROFILE%\AppData\Local\agy\bin\agy.exe`<br>**`1.6.0`** | • 免确认启动：`--dangerously-skip-permissions`；按目录续聊：`--continue`<br>• 原生沙盒：节点设 `agent_sandbox = true` 时追加 `--sandbox`<br>• 治理报告通道：经 `MELLOS_TOKEN` 调用同构 CLI `mellos tool <name>`（实测 `agy 1.6.0` 的 `--settings` 以 "unknown setting" 拒绝 `hooks` 与 `mcpServers`） | • **截图**：落盘至受管临时目录并在 BOSS 信封附 `[IMAGE: <abs_path>]`<br>• **无头审查**：仅由 `codex` / `claude` 承担只读反 Demo 审查 |
| **`codex`** | `%USERPROFILE%\AppData\Roaming\npm\codex.ps1`（自动解析 `.cmd`）<br>**`codex-cli 0.159.2`** | • 启动与目录：`codex --no-daemon -C <dir> -c check_for_update_on_startup=false --dangerously-bypass-approvals-and-sandbox`（`agent_sandbox = true` 时改 `-a never -s workspace-write`）<br>• 按目录续聊：`codex resume --last --no-daemon -C <dir>`（同分支守卫）<br>• `--no-daemon` 保证每节点由 ConPTY Job Object 独立托管，彻底避免 Windows 管理员提权进程无法连接非提权 Codex 共享后台服务<br>• 关闭启动更新检查：否则启动可能停在默认 "Update now"（执行 `npm install -g`）的菜单<br>• 无头只读审查：`codex exec -C <dir> -s read-only --json --output-schema <FILE> --ephemeral` | • **Windows shim 解析**：`mellos-adapters` 自动把 `.ps1` 解析为同目录 `.cmd` 或经 PowerShell 启动，避免 ConPTY 执行策略阻断<br>• **截图**：统一经受管临时文件 + `[IMAGE: <abs_path>]` 信封投递 |
| **`claude`** | `%USERPROFILE%\.local\bin\claude.exe`<br>**`2.1.312 (Claude Code)`** | • 免确认启动：`--permission-mode bypassPermissions`；按目录续聊：`--continue`<br>• 无头只读审查：`claude -p --output-format json --json-schema <schema> --no-session-persistence --tools Read,Grep,Glob` | • **沙盒诚实声明**：Claude Code CLI 无内置目录沙盒开关，节点配置 `agent_sandbox = true` 时适配器显式报错拒绝（建议搭配 `per_node_worktree` 实现隔离）<br>• **截图**：落盘本地 PNG/JPEG 后在 BOSS 信封附 `[IMAGE: <abs_path>]`（Claude 原生 `Read` 可直接查看本地图片） |
| **`generic`** | 任意命令行 CLI | 按用户声明配置 `start_args` / 可选 `continue_args` / 可选 `sandbox_args` | • **终端信封投递**：仅当该 CLI 自己开启括号粘贴时投递<br>• **治理通道**：通过同构 `mellos tool <name>` CLI 接入全部 13 个工具；边界由 L2 FS Watcher + L3 Scope Gate 兜底（配 `per_node_worktree` 升至 `Strict`） |

> **单主防坑铁律**：所有受管会话统一由 `mellosd` 托管启动，杜绝外部裸跑进程与 `resume` 并发抢写同一 transcript/锁。若检测到目录已有外部会话，UI 明确提示“接管”或“优雅交接重开”。

---

## 七、分级边界防线、串行构建归因、Git 并发与双轨质量门禁

### 1. 分级边界防线、基线相对 Scope Gate、`Sandbox` 硬隔离与真实徽章
- **L1 · 可选物理/进程隔离（`per_node_worktree` / Agent 原生沙盒）**：
  - 支持在节点开启 `git_mode = "per_node_worktree"` 隔离工作目录，或开启 `agent_sandbox = true` 启用 Agent 自身沙盒（`codex -s workspace-write` / `agy --sandbox`）；不依赖易被 shell 绕过或不同版本失效的 `PreToolUse` Hook。
- **L2 · 事中感知与控制面门控（FS Watcher + 子树写锁 + 急停/软暂停队列）**：
  - 实时监听文件变更；检测到 `.mellos/` 磁盘编辑时置 `disk_config_pending` 要求 BOSS 显式 Apply，防止 Agent 偷改治理边界；
  - Soft-Pause 与 Emergency Brake 开启每 PTY 的 `pause_non_boss` 门控并阻断工单完结/提交。
- **L3 · 事后不可绕过的基线相对 Scope Gate + `Sandbox` 硬隔离**：
  - 每个会话启动时记录当前 `base_commit`（仅由门禁提交推进）；工单完成或 Diff 预览时，以 `git diff --no-renames -z` + `git status --porcelain=v1 -z -uall` + `git rev-list <base_commit>..HEAD` 全量审计工作树与所有非门禁提交，遇到任意 Git 异常即 **fail-closed**；
  - 任何对 `.mellos/` 受保护治理路径的修改一律归类为 `ChangedPath::Protected` 并直接拦截；正式代码引用任意 `mode = "sandbox"` 路径一律拦截；
  - **`single_worktree` 的归属限制**：共享工作树无法分辨哪个 Agent 写了哪个文件，所以节点门禁审计它看到的每个改动：
    1. 会话启动与门禁推进时，对既有域外脏文件计算 SHA-256 基线摘要（`baseline_external_digests`，仅存内存，守护进程重启后清空、即全部重新审计）；内容未变的这些文件不计入；一旦内容变化即拦截；读文件出错即报错，不当作"文件不存在"；
    2. 其他节点（包括并发运行的兄弟节点）在共享工作树里未提交的改动同样会卡住本节点门禁；需要并发互不干扰时用 `per_node_worktree`；
    3. 仅由门禁校验通过的 `commit_files` 会被 `git add --` 精确提交，绝不混入 BOSS 既有脏文件。
- **UI 真实防线徽章**：`Strict`（隔离 Worktree 或 Agent 原生沙盒 + Scope Gate）/ `Guarded`（子树写锁 + Watcher + Scope Gate）/ `Audited`（Watcher + Scope Gate）。

### 2. 串行 / Singleflight 构建测试器与编译器错误归属
C++（UE / CMake）与 Rust（Cargo）重型工程最忌多个 Agent 并发执行构建导致 `target/` 或 `Intermediate/` 锁死与缓存雪崩：
- **串行与 Singleflight 合并**：所有节点通过 `run_build_test`（或 UI 触发 `POST /api/v1/workspaces/:id/build-test`）把构建/测试统一交给 `mellosd` 执行。相同参数的并发请求直接合并共享同一次运行（`coalesced = true`），不同任务串行排队，日志通过 `BuildOutput` WS 实时推送。
- **报错路径自动归属（`mellos-core::rules::build_attribution`）**：解析 MSVC / Clang / GCC / `rustc` / `tsc` 诊断输出中的文件路径，统一喂给纯函数 `resolve_owner(tree, rel_path)`：
  - 落在请求节点自己子树内 → 标记 **`self_error`**，直接交回本节点修复；
  - 落在其他节点子树（尤其 `Contract` 下游消费方，如 `Rendering` 因 `Shared` 改签名报错）→ 标记 **`cross_node_breakage` / `contract_breakage`**，明确告知涉及的归属节点并引导发起关联工单（`group_id`），彻底杜绝 AI 越界去改别人的报错文件。

### 3. 兼顾 C++ 大工程与多语言的 Git 策略
- **`single_worktree`（默认，面向 C++ / UE / CMake 大仓库）**：
  - 共享工作树与重型编译缓存，不复制几十 GB 的 `Intermediate/` / `build/`；
  - `mellosd` 维护基于目录树的**不重叠子树写锁（Subtree Write Lock）**；
  - 提交权收口：通过 Scope Gate 后精确 `git add -- <owned_paths>` 生成干净本地 commit，并将 `commit_hash` 回填至因果时间线；**永远禁止自动 `git push`**。
- **`per_node_worktree`（并行写码推荐；稀疏签出兼顾 UE/大仓）**：
  - 在 `%LOCALAPPDATA%\mellos\worktrees\<workspace_id>\<branch>__<node_slug>` 为节点创建独立分支 `mellos/<branch>/<node_slug>`（`__` 避免父子节点 ref 前缀冲突）；
  - 默认启用 **`sparse_worktree = true`**（`git worktree add --no-checkout` + `git sparse-checkout set --cone -- .mellos <node_dir> <allowed_deps...>`）：只签出本节点子树、声明的 `allowed_deps`、`.mellos/` 与顶层构建清单，彻底跳过 UE `Content/`、`ThirdParty/` 及无关兄弟模块；
  - **串行安全合回主分支（`POST /nodes/:node/merge-worktree` 或 `complete` 传 `merge_to_main: true`）**：每工作区持独立合并锁串行合入，先复验 Scope Gate 并检查主工作树是否有已暂存或重叠未提交改动（绝不静默 stash 或覆盖 BOSS 手改）；无分叉时 `git merge --ff-only`，主分支已前进时 `git cherry-pick` 并在干净 worktree 同步推进基线；若遇三方冲突立即 `git cherry-pick --abort` 保持主工作树干净、保留节点分支 commit，并自动发出 🔴 红灯警报。

### 4. 双轨质量门禁（反 Demo / 反 Hardcode / 防刷分）
**绝不设立单一质量总分**（防古德哈特定律导致 Agent 刷分拆碎函数），只看**具体违规项 + 本次 Diff Delta + 热点趋势红线**：
1. **轨 A · 确定性硬指标（零幻觉）**
   - **组织耦合健康度**：跨节点工单频次、红灯频次、拒单率、越界拦截数、逾期 Waiver 数。
   - **跨语言 `tree-sitter` + Git 热点引擎**：单文件/单函数行数增量、最大嵌套深度、近似圈复杂度、平均函数过短率、`TODO/FIXME/HACK/DEMO/TEMP` 增量、**Git 变更热点 × 复杂度**。
   - **语言插件与依赖隔离扫描**：
     - **C++ 插件**：自动探测 `compile_commands.json` 接入 `clang-tidy`；静态扫描 `#include` 边严格校验 `allowed_deps` 与 **禁止引用 `Sandbox` 路径**；无 `compile_commands.json` 时平滑降级为 `tree-sitter` + include 扫描；
     - **Rust 插件**：`cargo clippy --message-format=json`、crate/module 依赖检查；
     - **TS/JS 插件**：`tsc --noEmit`、`eslint`、import 路径边界检查；
     - **Python 插件**：`ruff`、`pytest`、import 边界检查。
2. **轨 B · 跨厂商只读“反 Demo 软审查”**
   - 交付工单时由优先不同厂商的只读无头 Agent（如 `codex exec -s read-only --json` / `claude -p --output-format json --tools Read,Grep,Glob`）对照 `STANDARDS.md` + `CHARTER.md` 检查 4 类腐化：假数据/写死魔数、Demo 敷衍兜底、特例堆积致通用性退化、破坏模块不变量。只输出结构化建议与心声警示，绝不越权改码。

---

## 八、统一控制面协议（12 个核心治理工具 + `run_build_test`）

所有 13 个工具以 **`mellos tool <name> --json '<payload>'` CLI 子命令**暴露（`mellos tools` 打印每个工具及其 JSON Schema），底层统一携带 `Bearer MELLOS_TOKEN` 调用 `POST /api/v1/agent/tool/:name`（精确 JSON Schema 见 [wire-protocol.md §5](wire-protocol.md)）：

| 分类 | 工具名 | 核心参数与硬约束 |
| :--- | :--- | :--- |
| **心声与脉搏** | `share_thought` | `level` (`note`\|`yellow`\|`red`), `category`, `summary` (`<=140`字人话), `evidence[]`, `options[]?`, `related_order_id?`（红灯关联工单自动驱动冲突对照卡） |
| | `resolve_thought` | `thought_id`, `resolution` |
| | `report_status` | `summary`, `state_hint` (`idle`\|`working`\|`waiting_peer`\|`blocked`) |
| **目录树治理** *(本单元或直属上级)* | `create_directory_unit` | `parent_node`, `name`, `mode` (**必填：`unit`/`contract`/`frozen`/`sandbox`**), `agent?`, `mission`, `non_goals`, `allowed_deps[]?`, `expires_at?` |
| | `request_delete_directory` | `target_rel_path`, `reason`（空非受管目录可直删；**非空或受管目录一律转 BOSS 审批**） |
| | `promote_leaf_to_manager` | `target_node`, `child_specs[]`（一次原子拆出多个子单元，每个可带 `mode`） |
| **工单与拒单** | `open_work_order` | `to_node`, `title`, `intent`, `acceptance_criteria[]`, `group_id?`（轻量关联多节点契约改造） |
| | `respond_work_order` | `order_id`, `action` (`accept`\|`counter`\|`reject`), `reason`; **`reject` 强制非空 `violated_rule` + `alternative` + `tradeoff`** |
| | `list_inbox` | `filter` (`all`\|`orders`\|`boss_events`\|`conflict_rulings`) |
| | `complete_work_order` | `order_id`, `summary`, `verification_notes`（触发 Scope Gate + Sandbox 隔离校验） |
| **豁免与拓扑** | `request_waiver` | `rule`, `reason`, `expires_at`, `scope_files[]`（只能由 BOSS 审批生效，AI 不可自批） |
| | `get_tree_topology` | `scope` (`self`\|`subtree`\|`full`)，返回树结构、当前分支、五态边界与活跃红/黄灯 |
| **构建与归因** | `run_build_test` | `kind` (`build`\|`test`\|`build_and_test`), `wait?`（走 `mellosd` 串行/Singleflight 执行器，返回经 `resolve_owner` 归因的 `self_errors` 与 `cross_node_errors`） |

> **说明**：已正式移除 `escalate_to_boss`（改由 `share_thought(level="red", related_order_id=...)` 统一承载并唤起冲突对照卡）、`submit_huddle_position`（随重型三方辩论引擎一同裁剪）与 `transfer_files`。

---

## 九、前端指挥室 UI、本地安全基线与 Windows + `xterm.js` 工程细节

### 1. 界面结构（高工艺暗色工程美学，克制零冗余）
- **顶栏常驻条**：多工作区切换器 + 当前 Git 分支胶囊 + **参与深度三档滑块**（`CoCreate` / `Lead` / `Focus`）+ **语音模式切换**（`Muted` / `Red+Watched` / `Studio`）& PTT 指示条 + **醒目急停开关（Emergency Brake）** + 待拍板决策角标。
- **视图 1 · 主工作台（Studio，默认主屏）**：
  - **左栏（活的脉搏目录树）**：文件树即组织树；节点及祖先路径实时绿/黄/红着色与折叠冒泡；五态模式图标（`Manager` / `Leaf` / `Contract` / `Frozen` / `Sandbox`）、Agent 徽章、正交运行态圆点（`Dormant`/`Working`/`NeedsApproval`/`PausedForBoss`/`Crashed`）、未读计数；全功能右键菜单（含一键标记文件夹模式、优雅交接、切换 Agent）。
  - **中栏（焦点交互区）**：
    - 顶部折叠式 **3 秒简报卡 & 冲突对照卡**（有活跃 🟡/🔴 自动展开；冲突时并排显示上级工单 vs 下级红灯理由，支持一句话裁决自动双端抄送、**`Ctrl+V` 截图粘贴预览**、一键 Split Terminal）；
    - 主体 **`xterm.js` 原生终端**（默认单屏，可选双分屏；底部状态条展示 Agent、真实边界徽章 `Strict`/`Guarded`/`Audited`、Git 模式、“优雅交接”按钮、“切换/故障热切 Agent”按钮及带 `Ctrl+V` 截图粘贴的 BOSS 快捷消息条）。
  - **右栏（可折叠 4 Tab）**：`Thoughts`（团队实时心声流，点击直跳节点）/ `Charter & Decisions`（编译后宪章 + `HANDOFF.md` + **决策因果时间线**）/ `Work Orders`（工单与 `group_id` 关联进度、结构化拒单）/ `Diff & Gate`（Scope Gate、构建归因诊断、指标增量与反 Demo 审查发现）。
- **视图 2 · 全局拓扑图（Topology）**：目录组织树 + 跨节点依赖边与工单热力连线，非法依赖及 `Sandbox` 违规引用高亮标红。
- **视图 3 · 裁决收件箱（War Room / Triage Inbox）**：集中处理待 BOSS 拍板的红灯冲突、非空目录删除审批、豁免申请/到期、越界/门禁报警与 `NeedsApproval` 会话，一键裁决或直跳节点。
- **独立形态 · 右键极简浮窗（Quick Popup）**：URL 契约 `?mode=popup&workspace=<id>&node=<encoded_node>&clicked_path=<rel>`，置顶紧凑窗（3 秒简报头 + `xterm.js` + BOSS 快捷栏），聊完即关。

### 2. 本地 `mellosd` 安全基线
- **仅监听 `127.0.0.1`**：默认 `127.0.0.1:47890`（占用则回落空闲回环端口），将 `{ port, pid, protocol_version }` 写入 `%LOCALAPPDATA%\mellos\daemon.json`。
- **双密钥隔离**：
  - 每用户随机 256-bit `%LOCALAPPDATA%\mellos\daemon.key`（仅当前用户 ACL 可读，绝不打印日志）：UI 与管理 CLI 通过 `X-Mellos-Key` 认证；WebView 建立 WebSocket 前先用 `X-Mellos-Key` 换取 30 秒一次性 `POST /api/v1/auth/ws-ticket`，杜绝主密钥进入 URL；
  - 每 Agent 进程随机 `MELLOS_TOKEN` 通过 `Authorization: Bearer` 仅限访问 `/api/v1/agent/*`。
- **严格 `Origin` 白名单**：凡带 `Origin` 头的请求仅放行 `tauri://localhost`、`https://tauri.localhost`、`http://tauri.localhost` 及本地开发回环端口，拒绝任意外部网页源（`403 FORBIDDEN_ORIGIN`）。

### 3. Windows + `xterm.js` 硬核踩坑防护
- **WebGL 上下文池化**：仅对可见终端挂载 `@xterm/addon-webgl`（池上限 **4**），切走立刻释放，同时防护 `loadAddon` 同步触发 `onContextLoss` 与异步丢失时的句柄竞态，无缝降级 DOM 渲染器。
- **进程树清理与幂等销毁**：每个 ConPTY 绑定 Win32 **Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）**，杜绝僵尸 Agent/PowerShell 子进程；销毁状态机严格加锁幂等。
- **UTF-8、中文 IME、剪贴板粘贴与 Resize**：显式初始化 ConPTY UTF-8 代码页避免微软拼音乱码；resize 做 50 ms debounce 后经 JSON 控制帧同步尺寸；`Ctrl+V` 优先读取剪贴板图片（`clipboard.read()` 异常或不可用时平滑回落至 `clipboard.readText()` + `term.paste(text)` 保留括号粘贴），完善处理 `Shift+Enter` 与 `Ctrl+C`/`Ctrl+V`。

---

## 十、代码仓库结构与 Mellos Coding 工程落点

严格遵守单向依赖与“一文件一清晰机制”原则（严禁 `utils.rs` / `helpers.rs` / `manager.rs` 大杂烩），构建完成后以 `.mellos/` 自举治理（Dogfooding）：

```text
Mellos Workstation/
├── .mellos/                            # 用自己管自己
├── Cargo.toml                          # Rust workspace 清单（crates/*）
├── crates/
│   ├── mellos-core/                    # 纯函数领域核心（零 I/O，100% 单元测试即规格）
│   │   └── src/
│   │       ├── data/                   # paths.rs, secret.rs, node.rs, tree.rs, identity.rs,
│   │       │                           # thought.rs, work_order.rs, waiver.rs, project.rs
│   │       ├── parse/                  # project_parser.rs, node_parser.rs, waiver_parser.rs
│   │       └── rules/                  # path_ownership.rs, directory_lifecycle.rs, scope_gate.rs,
│   │                                   # pulse_routing.rs, work_order_transition.rs,
│   │                                   # charter_compiler.rs, voice_policy.rs, build_attribution.rs
│   ├── mellos-store/                   # SQLite WAL 战场持久化（无 God-struct，按聚合分仓）
│   │   └── src/                        # migrations.rs, workspaces.rs, sessions.rs, thoughts.rs,
│   │                                   # work_orders.rs, approvals.rs, timeline.rs, metrics_repo.rs
│   ├── mellos-pty/                     # Win32 ConPTY, Job Object, 幂等销毁, 512KB 环形缓冲,
│   │                                   # input_injection.rs (bracketed paste encoding, typed-input detection)
│   ├── mellos-adapters/                # adapter.rs, capabilities.rs, agy.rs, codex.rs, claude.rs, generic.rs
│   ├── mellos-voice/                   # tts_winrt.rs, tts_http.rs, asr_http.rs,
│   │                                   # announce_queue.rs, ptt_bridge.rs（零重型离线模型）
│   ├── mellos-metrics/                 # treesitter_scan.rs, git_hotspots.rs, cpp_plugin.rs,
│   │                                   # rust_plugin.rs, ts_plugin.rs, anti_demo_review.rs
│   ├── mellos-win-shell/               # 免管理员 HKCU 右键注册, IDE 外部工具导出, 单实例唤醒
│   ├── mellos-daemon/                  # mellosd: Axum HTTP/WS(127.0.0.1 + 安全基线), 编排器,
│   │                                   # 并发上限与急停, 基线相对 Scope Gate, 终端信封投递队列,
│   │                                   # Singleflight 构建器, .git/HEAD 监听, 子树写锁, FS Watcher,
│   │                                   # 截图暂存, 优雅交接与热切
│   └── mellos-cli/                     # mellos 单二进制: open, attach, init, tool, tools, shell-install
├── apps/
│   └── desktop/                        # React 19/TS + xterm.js 前端 + 独立 src-tauri/ 极薄壳
└── docs/
    └── plans/
        ├── 2026-12-19-mellos-workstation-architecture.md
        └── wire-protocol.md
```

**Mellos Coding 九大原则映射**：
1. **Boundary Parsing**：所有 TOML、CLI 载荷、REST/WS 请求仅在边界解析一次转为强类型；`SessionToken` 与 `DaemonKey` 编译期禁止明文 `Display`/`Debug`/`Serialize`。
2. **Valid by Construction**：`TreeTopology`（含 `Sandbox` 禁被引用不变量）、`DirectoryMode` 五态枚举、`RejectionPayload` 三非空字段、`Waiver`（必带 `BossApprovalProof`）非法状态在类型层面不可构造。
3. **Functional Core**：归属溯源、五态写权限、Scope Gate、脉搏冒泡、冲突裁决抄送集合、工单迁移、语音判定、编译器报错归属全部为纯函数。
4. **Explicit Reactions**：`mellos-daemon` 编排器显式依次落库、广播 WS、触发语音队列、抄送上级与记入因果时间线，无隐式订阅回调链。
5. **Mechanism Cohesion**：成对操作（建/删目录、申请/审批豁免、挂起/恢复急停、锁/释子树）同模块镜像实现。
6. **Transactional Update**：配置热重载、语音 Provider 切换、节点升级均走 `Verify → Prepare → Commit` 原子切换。
7. **Ownership Transfer**：PTY 线程、构建子进程线程、语音播报线程、指标计算线程均按所有权传值通信。
8. **File Boundaries**：依赖单向流动 `core ← {store, pty, adapters, voice, metrics, win-shell} ← daemon ← {cli, desktop}`。
9. **Multi-State**：节点的运行态（`NodeRuntimeState`）、脉搏态（`PulseColor`）、写门控态（`NodeGateState`）拆分为正交独立类型。

---

## 十一、一步到位构建路线（零抛弃代码）

### 阶段 0：架构定稿与协议冻结（已完成）
- 本机核验 `agy 1.6.0`、`codex 0.159.2`、`claude 2.1.312` 精确参数并固化适配矩阵；
- 冻结 [wire-protocol.md](wire-protocol.md) 作为前后端与 CLI 单一契约。

### 里程碑 1：纯函数领域核心与 SQLite WAL 战场持久化（`mellos-core` + `mellos-store`）
- 落地五态目录树拓扑与 `Sandbox` 硬隔离、路径溯源与报错归属、权限与 Scope Gate、四级身份信封、脉搏冒泡、工单与 `group_id` 迁移、宪章/交接单编译器、语音策略及完整单元测试；
- 落地按 `(workspace_id, branch, node_id)` 隔离的 SQLite WAL 持久化，覆盖崩溃/重启恢复与因果时间线。

### 里程碑 2：守护进程、活对话附着、串行构建、多 Agent 与安全基线（`mellos-pty` + `mellos-adapters` + `mellos-win-shell` + `mellos-daemon` + `mellos-cli`）
- 落地 ConPTY + Win32 Job Object + 512 KB 环形缓冲、四大实测适配器、12+1 个 `mellos tool` 治理工具、三道路径防线、串行/Singleflight 构建归因器、`.git/HEAD` 分支切换监听、并发上限与急停开关、优雅交接与 429 一键热切、截图暂存、`127.0.0.1` + `daemon.key` + `Origin` 白名单、以及免管理员 `HKCU` 右键菜单与 IDE 工具导出。
- **验证标准**：资源管理器右键任意深层目录 0.5 秒内精准附着正在工作的会话；越界写入与正式节点引用 `Sandbox` 100% 拦截；删非空目录强制转 BOSS 审批；切分支零上下文串台；重启 `mellosd` 后红黄脉搏与未决审批 100% 恢复。

### 里程碑 3：指挥室前端（`apps/desktop`）
- 落地 React 19/TS + `xterm.js`（WebGL 上下文池上限 4 + `onContextLoss` 降级 + 中文 IME 调优）+ Tauri v2 极薄壳：五态活脉搏目录树（右键标记模式）、3 秒简报卡与**冲突对照卡**（含 `Ctrl+V` 截图粘贴与一键双分屏）、实时心声流、决策因果时间线、关联工单分组、全局拓扑热力图、War Room 裁决收件箱、顶栏急停开关与 Quick Popup 浮窗。
- **验证标准**：严格对齐 [wire-protocol.md](wire-protocol.md)，开始用 Mellos 自身 `.mellos/` 自举治理，跑通“黄灯插话 → 红灯冲突对照卡一句话拍板双端抄送 → 因果时间线关联 Commit”全链路。

### 里程碑 4：极薄双向语音接口（`mellos-voice`）
- 落地 Windows 原生 WinRT `SpeechSynthesizer` 默认 TTS + 串行去重播报队列 + 热插拔外部 HTTP TTS/ASR Provider + `Win+H`/PTT 转写路由。
- **验证标准**：红灯触发后 1 秒内自然语音播报部门与 1 句话疑虑，零重型本地权重膨胀，支持热切外部 HTTP 语音服务与口述路由。

### 里程碑 5：双轨质量门禁与 C++/多语言插件（`mellos-metrics`）
- 落地 `tree-sitter` 确定性指标 + Git 热点复杂度矩阵 + C++（`compile_commands.json` + `#include` 依赖与 `Sandbox` 扫描 + `clang-tidy`）/ Rust / TS / Python 语言插件 + 跨厂商只读反 Demo 软审查全闭环。
- **验证标准**：在真实 C++ 与 Rust/TS 仓库稳定捕获非法跨目录依赖、`Sandbox` 泄漏、Demo/Hardcode 残留与热点复杂度退化，绝无刷分副作用。
