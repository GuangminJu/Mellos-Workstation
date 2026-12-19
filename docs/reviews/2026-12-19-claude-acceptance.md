# Mellos Workstation 验收报告（Claude，2026-12-19）

验收对象：`main` 分支 `40df9e1`，共 11 个提交，约 5.7 万行（9 个 Rust crate 加 `apps/desktop`）。验收依据是 `docs/plans/2026-12-19-mellos-workstation-architecture.md`（下称"总纲"）和用户的工程原则。

## 结论

**不通过。** 构建、测试、界面都达到了很高的完成度，但总纲第二节第 5 条"不可绕过的最终闸门"这一核心承诺不成立：一个模块负责人可以通过命令行越界写入、自己提交、或者给自己签发豁免，最后都能通过 Scope Gate。会话恢复对三家 agent 都不可用。agent 和 BOSS 之间的权限隔离，同一个 Windows 用户就能绕过。

## 已跑过的检查

| 检查 | 结果 |
| --- | --- |
| `cargo test --workspace` | 116 个测试全部通过 |
| `cargo clippy --workspace --all-targets` | 无警告 |
| `pnpm exec tsc --noEmit` / `pnpm test` / `pnpm build` | 通过（17 个测试）；主包 804 kB，超过 vite 默认 500 kB 的提示线 |
| 启动 `mellosd` 加 vite，浏览器打开 | 后台进程只监听 127.0.0.1，前端能连上；浏览器模式下没有密钥，显示 UNAUTHORIZED，这是预期行为 |
| `?preview=1` 预览界面 | 完整，美观 |
| Tauri 外壳 | 未构建（本机没有 tauri CLI，构建耗时较长），未实测 |

下面的问题由三个独立的只读审查找出。标"已核实"的，是我亲自对照代码确认过的。

## 一、根因：拦的是工具调用，不是结果

现在的边界检查判断的是"agent 说它要用什么工具写哪个路径"，以及"工作区里现在有哪些未提交的改动"。但边界真正要保证的是：**从这个会话开始，到交付为止，仓库里有哪些东西被改了，这些改动是否都在该节点的权限之内。** 只要检查的对象不是"相对于基线的全部结果"，命令行、自己提交、git 出错这几条路就都会绕过去。逐条补洞治不了这个问题，要换检查的对象。

### 严重

1. **git 出错时关卡放行**（已核实，`crates/mellos-daemon/src/git_ops.rs:120-128`）。
   - `git status` 无法启动或返回非零时，函数返回空列表，`evaluate_scope_gate` 对空列表判定通过。
   - 场景：daemon 的 PATH 里找不到 git，或仓库被锁住。此后所有工单交付都会直接通过。

2. **agent 自己用命令行提交，就能绕过关卡**（已核实）。
   - 关卡只读工作区的 `git status`（`git_ops.rs:121`）。
   - `git commit` 只在暂停或急停状态下才会被拦（`agent_bridge.rs:498-507`）。
   - 场景：`git commit -am x` 之后工作区是干净的，关卡看到 0 个文件，判定通过。

3. **节点正常运行时，命令行写入完全不检查**（已核实，`agent_bridge.rs:189-216`、`455-496`）。
   - 命令行只拦 push、`reset --hard`、`clean -f`、`rm -rf` 这类命令。
   - 场景：`echo x > ../b/f.rs` 被放行。
   - 总纲说的 L2 文件监听其实不存在：`branch_watcher.rs` 只监听 `.git/HEAD` 和 `.mellos`。

4. **agent 能给自己签发豁免、修改自己的节点模式**（已核实）。
   - 命令行可以写 `.mellos/waivers.toml` 或 `node.toml`。
   - daemon 会热重载这些文件，并直接信任磁盘上的豁免单（`orchestrator.rs:606-615`），没有任何 BOSS 签名。
   - 关卡的改动列表本身也把 `.mellos/*` 排除掉了（`RelFilePath` 拒绝这类路径）。

5. **会话恢复对三家 agent 都不可用**（已核实，`session_lifecycle.rs:985-996`）。
   - 会话 id 是 Mellos 自己生成的 `sess_…`，下次唤醒时原样传给 `claude --resume`、`codex resume`、`agy --conversation`。
   - 三家 agent 都不认识这个 id，而且没有任何地方读取 agent 真实的会话 id。
   - 场景：节点一旦进入休眠，之后每次打开都失败，节点被标为崩溃，但接口仍然返回 `resumed_dormant`。

6. **agent 能拿到 BOSS 权限**。
   - `daemon.key` 只对当前 Windows 用户可读写，而所有 agent 都以这个用户身份运行。设置权限的 `icacls` 调用，结果也被 `let _` 丢掉了（已核实，`runtime_files.rs:312-316`）。
   - 场景：agent 执行 `type %LOCALAPPDATA%\mellos\daemon.key`，再带上 `X-Mellos-Key` 请求头，就能批准豁免、解除急停、批准删除目录。
   - 另外，`mellos open` 和 `mellos attach` 用的就是 BOSS 客户端（`daemon_client.rs:286-287`）。
   - 这与总纲第 49 行、第 262 行"绝无可能伪造 BOSS"的说法相矛盾。

### 高

7. **钩子在几种情况下会放行**。agy 的钩子是 fail-open，钩子出错就等于放行：
   - 输入的 JSON 解析不了时按允许处理（`hook_cmd.rs:42-43`、`agent_bridge.rs:216`）；
   - `DaemonRuntimePaths` 出错时以 exit 1 退出、没有任何输出（`lib.rs:196-201`）；
   - 钩子内部 panic。

   对比：连不上 daemon 时正确地拒绝了（已核实，`hook_cmd.rs:200-214`）。

8. **会改文件、但取不到路径的工具被放行**。节点正常运行时，路径为空的写入类工具会放过，比如 Codex 的 `apply_patch` 把路径写在补丁正文里、`notebook_path` 也不在识别范围内（`agent_bridge.rs:189`）。

9. **关卡解析 git 输出有两个漏洞**（已核实，`git_ops.rs:137-141`）：
   - 重命名只检查目标路径：`git mv b/x a/x` 实际删除了 b 的文件，但这一侧没被检查；
   - 非 ASCII 文件名被 `core.quotePath` 转义后，解析不出合法路径，被静默跳过。比如写 `src/b/文件.rs` 不会被检查。

   应改用 `-z` 输出，并同时检查重命名的两侧。

10. **解除急停会把软暂停一起清掉**（`boss_actions.rs:987-993`）。急停期间每个节点的状态被覆盖成急停，解除时统一恢复为开放，原来因为红灯而暂停、还在等裁决的节点也就被放开了。

11. **Codex 和 agy 收不到宪章简报**（`session_lifecycle.rs:760`）。编译好的宪章只通过 Claude 的 `--append-system-prompt` 送进去。也就是说，三家里有两家拿不到治理规则，而且没有任何提示。

12. **Codex 在隔离的 `CODEX_HOME` 里处于未登录状态**（`adapter.rs:341`、`codex.rs:240`）。另外，`codex.ps1` 的处理分支在实际运行中走不到，PATH 上命中的是 `codex.cmd`，提示词里如果有 `&`、`|`、`"` 会被 `cmd.exe` 拆错（推断）。

13. **治理记录有两个真相源**：
    - 豁免单同时存在 SQLite 和 `waivers.toml` 里。每次批准都用 SQLite 的内容覆盖整个文件，手写的豁免单会被删掉（`approval_governance.rs:172`）。
    - 裁决同时写进 SQLite 和 `DECISIONS.md`。文件读失败时被当成空文件，然后整个重写（`workspace_loader.rs:438`），写入错误也被丢弃（`thought_governance.rs:1111`）。

    这违背了"一个功能只用一种机制"。

### 中

14. 符号链接和 junction 没有解析（总纲第七节第 1 条承诺会解析）。路径匹配区分大小写，在 Windows 上，换个大小写读沙盒文件就能绕过读隔离。
15. 沙盒引用检查只覆盖 C++；include 审计出错时用 `unwrap_or_default` 吞掉了（`work_order_governance.rs:713-718`）。
16. Job Object 是在子进程启动之后才绑定的，这个窗口期里派生的孙进程不受"关闭时一并结束"的约束（`spawn.rs:301`）。
17. 界面消费终端输出太慢时，`Lagged` 被忽略（`ws_handlers.rs:174`），终端画面会悄悄错乱，没有重新同步。
18. 已退出的会话一直留在 PTY 注册表里，每个占 512 KB，直到 daemon 重启。
19. 被静默吞掉的错误：
    - `agents.toml` 写错时，所有自定义 agent 都消失；
    - 语音配置无效时，悄悄换成默认配置（已核实，`orchestrator.rs:923-939`）；
    - TTS 启动失败、配置重载失败、会话持久化失败都被丢弃；
    - `getrandom` 失败时，随机部分变成全零（`id_gen.rs:36`）。

### 前端

20. **终端粘贴**绕过了 xterm 的粘贴路径（已核实，`TerminalViewport.tsx:137-146`），没有 bracketed paste。往 Claude 或 Codex 里粘贴多行文字时，每个换行都会被当作回车，提示词会被提前提交。
21. **切换工作区时，某个列表请求失败，就沿用上一个工作区的数据**（已核实，`useLiveWorkstationSession.ts:103-110`）：A 工作区的红灯和工单会显示在 B 工作区下面，没有任何提示。
22. **在两个休眠节点之间切换，终端是一片空白**（`TerminalViewport.tsx:195` 对比 `272`）。PTY 断开后也不会重连。
23. 弹窗标签冲突：非 ASCII 字符都被替换成 `_`，于是 `源码` 和 `文档` 得到同一个标签（`window_launch.rs:104-115`）。
24. 默认的按键说话快捷键 `Alt+Space` 是 Windows 自带的窗口菜单快捷键，全局注册后会把它从所有程序那里抢走。工作区里配置的 `ptt_hotkey` 从来没有被读取。
25. 截图上传失败时，裁决照常发出，但图片丢了，没有任何提示。事件流重连后不补拉断线期间漏掉的事件。

## 二、确认正确的部分

- 纯函数核心 `evaluate_write_access` 和 `TreeTopology::build` 的规则是对的：
  - 先检查暂停和急停；
  - 沙盒双向隔离；
  - 冻结区和契约区需要豁免；
  - manager 不能写下级的子树；
  - id、目录、依赖、glob 都会校验。
- `RelFilePath` 拒绝 `..`、绝对路径、盘符，以及大小写各异的 `.git` 和 `.mellos`。
- daemon 只绑定 127.0.0.1；Origin 白名单严格；WebSocket 票据一次性有效、30 秒过期、日志里脱敏；agent 令牌绑定到工作区、分支、节点、会话，用常数时间比较。
- `open` 的路由逻辑（正在运行、从未启动、非受管目录这几种情况）符合设计。前端关掉后 PTY 继续运行。快照和实时流在同一把锁下订阅，不会丢数据。
- 前端解码器和 `dto.rs` 逐字段一致。预览数据只在 `?preview=1` 时出现。PTY 帧格式、resize 防抖、WebGL 池容量 4 和上下文丢失时的降级、输入法处理都正确。

## 三、超出讨论范围、需要用户确认的部分

以下内容在用户和 Claude 的讨论里没有出现过，是否属于用户本人的要求需要确认：

- 语音（TTS 和按键说话）；
- `fallback_agents` 的 429 故障切换。用户的原则是"不要做不必要的后备机制"；
- 五种节点模式；
- BOSS 身份信封；
- Windows 资源管理器右键菜单；
- 多工作区和分支隔离。

## 四、修复方向（治本）

1. **Scope Gate 改为检查"相对于基线的全部结果"**：
   - 会话开始时记录基线提交；
   - 交付时检查 `git diff --name-status -z <基线>` 再加上工作区和未跟踪文件，重命名的两侧都要检查；
   - git 出错时一律拒绝；
   - `.mellos/` 也纳入检查：治理文件只能由 daemon 根据 BOSS 的操作写入，agent 的任何改动都算越界。

   这样命令行、自己提交、git 出错这几条绕过路径会一起被堵住。前面的钩子拦截可以保留，但它只是提前提醒，不再承担安全承诺。
2. **豁免单只认 BOSS 签发的**：
   - 选定一个真相源。如果是 SQLite，`waivers.toml` 只作为导出的副本；
   - 如果选文件，就必须带上 agent 拿不到的签名。
3. **BOSS 密钥要放在 agent 读不到的地方**：
   - 比如让 agent 以另一个低权限身份运行；
   - 或者 BOSS 的操作必须经过 agent 无法驱动的界面确认。

   做不到之前，总纲里"绝无可能伪造 BOSS"这类说法要删掉。
4. **会话恢复**：从各家 agent 的输出或钩子里读取真实的会话 id；Claude 改用 `--session-id <uuid>` 由 Mellos 指定 id。
5. **宪章简报要通过各家 agent 都有的通道送进去**，比如启动时的第一条提示词，或者 SessionStart 钩子。
