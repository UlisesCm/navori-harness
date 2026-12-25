> [English](architecture.md) | [Español](architecture.es.md) | [简体中文](architecture.zh-CN.md)

# navori 架构 — 工作原理 (v0.13.0)

> 可导航图表：在 GitHub 上，**点击节点**即可跳转到源文件。navori 从唯一事实来源（`navori.config.json`）幂等地重建所选 engine 的资源，不会覆盖你的手动修改。

## CLI 运行方式（0.13）：Rust 二进制与冻结的 TypeScript

- **CLI 是 `navori-rust`**（[crates/navori-cli](../crates/navori-cli)），以 npm 包 `navori` 发布。
  当平台二进制（`navori-<os>-<cpu>`，Windows 为 `@buleex/navori-win32-<cpu>`）对 `--version` 的回答与包版本一致时，其 postinstall 会用它替换
  `navori`、`navori-native-hook` 和 `navori-rust` 这几个 bin
  （[packaging/npm/lib/install.js](../packaging/npm/lib/install.js)）；否则保留 JS bins，由 Node 启动它。
- **冻结的 TypeScript CLI**（其提交固定于 [packaging/legacy.json](../packaging/legacy.json)）
  不再发布：它是 oracle 的参考源，并支撑产物测试套件。没有任何命令委托给它：
  [scripts/js/rust-areas.mjs](../scripts/js/rust-areas.mjs) 中的 `PERMANENT_DELEGATION` 和
  `TRANSITIONAL_DELEGATION.commands` 为空。`TRANSITIONAL_DELEGATION.hooks` 中唯一的条目 `autonomy-guard`
  以原生方式在 shadow 模式下运行。被移植淘汰的命令由 [crates/navori-cli/src/retired.rs](../crates/navori-cli/src/retired.rs)
  响应，其 oracle 用例位于 [scripts/js/test-preservation.config.json](../scripts/js/test-preservation.config.json)
  的 `retiredOracleCases` 中。`NAVORI_TS_CLI` 被静默忽略。
- **未建模的情形会停止。** 二进制未建模的情形以退出码 69 结束，消息指明命令和原因，并写明 `Nothing was written`；
  可能已写入内容时退出码为 72。`WROTE` 只由 `navori_core::fs_write` 设置，且仅当写入了持久内容时才设置：
  已存在的目录，或短暂的 registry 锁不计入。以退出码 69 和特定消息结束的已声明差异有：codex 插件的 hooks；
  navori 不拥有的 codex 插件脚本；`doctor`/`status` 中无效的 `~/.codex/config.toml`；以及 `navori.config.json`
  中的 `__proto__` 键。标题和 workspace 的排序使用 ICU-root 近似（差异 `scan-locale-collation`）。
- **`doctor --json` 为原生实现。** 从不委托给 TypeScript CLI。其报告保留 TS `doctor` 报告的 70 个顶层键，顺序一致；运行在输出第一个字节前即已决定，因此从不输出不完整的文档。拒绝时输出 JSON 正文并以退出码 1 结束：无效配置（`config-invalid`，没有 TS 的 `issues` 数组），以及注册项已渲染的 Codex 仓库中使用相对路径的 `CODEX_HOME`（`codex-home-relative`）。移植版未建模的情形以退出码 69 结束，输出 `{"ok":false,"error":"unmodeled","cause":"<id>"}`，其中 `<id>` 为 [crates/navori-cli/src/cause.rs](../crates/navori-cli/src/cause.rs) 中 kebab-case 形式的 `CauseId`（例如声明了钩子的插件）。`masterPlan` 始终为空数组：不再扫描 v1 注册表，打开的 v1 阶段只会收到 `navori master migrate` 提示。其余情况的退出码为 0、1（`--strict` 且存在漂移）或 2（不健康）。`provenance` 描述正在运行的二进制：`invokedCli`、`resolvedCli` 和 `entrypointSha256` 描述响应的那个文件，`host` 中不含 `node` 或 `bun`。
- **原生钩子。** 为原生实现渲染的钩子以带签名的头部开头：
  `# navori:native-hook v=1 file=sha256:<渲染后的脚本> impl=sha256:<实现>`，其中 `impl` 是该钩子在
  [crates/navori-hooks/src](../crates/navori-hooks/src) 下源码的哈希。随后的 `navori:native-runtime` 块在
  二进制位于 `PATH` 且 `NAVORI_HOOK_IMPL` 不是 `shell` 时运行 `navori-rust hook --via-script "$0"`：
  - 退出码 0、1 或 2 是原生裁决；
  - 3、126 或 127（延后处理或没有二进制）会继续执行下方的 shell 主体，但设置
    `NAVORI_HOOK_IMPL=rust` 时会直接失败；
  - 其他退出码给出该钩子的安全裁决，因此带门控的钩子在崩溃时绝不会放行。

  - **失败关闭。** 未建模的情形或钩子失败时，仅在 Claude Code 的 `default`、`acceptEdits` 和 `auto` 权限模式下询问。
    其他情况（`plan`、`bypassPermissions`、`dontAsk`、无模式或其他 engine）以退出码 2 阻止；建议性钩子以退出码 1 结束。
  - **无法测量的调用采用 shell 的裁决。** 在使用 UTF-8 locale 的 macOS 上，`guard-destructive` 无法测量其个人数据通道。
    此类调用（例如包含 URL 的命令）会用已读取的 payload 运行一次 shell 主体。只有退出码 0 或 2 有效，超时则阻止，
    而 `NAVORI_HOOK_IMPL=rust` 从不启动 shell。
  - **语言。** 会翻译自身消息的 bash 也符合条件。原生诊断信息始终为英文。
    此类主机也会得到原生形式的其他安全失败，其结果可能比 shell 更严格。

  只有 `autonomy-guard` 仍在 `shadow` 中运行，此模式下调用会带上 `--shadow`：由 shell 主体裁决，且不记录任何内容。
  `.navori/state/rust-shadow/` 下的 shadow 日志和 `tools rust-shadow` 已不再存在。`crates/ported.json` 保存每个钩子的模式；`rust-manifest-check.mjs`
  会对照只追加的 `crates/ported-history.jsonl` 中的 `activate` 行，校验每一次 `shadow` → `active`
  的变更。头部和哈希用 `bun run rust:hooks-sync` 重新生成。

## 1. 分层模型 — 内容来源

五层级联（项目的设计决策），每一层都在上一层的基础上组合。`navori.config.json` 是签入仓库的事实来源，体现**第 4 层（Project config）**：声明使用哪个 preset、继承哪个 workspace，以及启用哪些**插件**。插件是 Project config *内部*的 opt-in 扩展，不是单独的一层。第 5 层（Engine adapters）为选定的 engine 渲染资源。CLI 目前包含 Claude Code、Codex、Pi、AGENTS.md、Cursor 和 Copilot 的 adapters；各 adapter 有自己的输出和支持的控制项，因此本文不表示它们具备功能对等性。（在 monorepo 中，`monorepo.workspaces[]` 会在 Project 层内为每个 app 应用覆盖值。）

```mermaid
flowchart TD
    CORE["第 1 层 · Core<br/>基线：agents、skills、managed 区块"]
    PRESET["第 2 层 · Preset（按技术栈）<br/>nextjs / nestjs / medusa / astro / mantine"]
    WS["第 3 层 · Workspace<br/>组织共享默认值（'workspace init'）"]
    PROJ["第 4 层 · Project config<br/>仓库 navori.config.json + opt-in plugins"]
    ENGINE["第 5 层 · Engine adapters<br/>Claude Code · Codex · Pi · AGENTS.md · Cursor · Copilot"]
    OUT["所选 engine 的资源"]

    CORE --> PRESET --> WS --> PROJ --> ENGINE --> OUT

    click CORE "../packages/core/core-assets" "Core 资源"
    click PRESET "../packages/core/core-assets/presets" "Presets"
    click WS "../crates/navori-cli/src/workspace.rs" "Workspace 默认值"
    click PROJ "../crates/navori-core/src/config.rs" "Config schema (serde)"
    click ENGINE "../crates/navori-core/src/render" "Engine adapters"
```

> **Plugins**（engram / gh / acli / tgrep / codegraph / cognitive）在 Project config 层中声明，render 会将它们与 core + preset 一起应用——见下方 pipeline。[packages/plugins/](../packages/plugins)

### Monorepo workspace harness (`monorepo.workspaceHarness`)

`monorepo.workspaceHarness`（`lib/config/schema.ts`）决定 navori 要向每个 workspace 写入多少 harness。整个 monorepo 只有一个取值：

| 取值 | Workspace 会获得什么 |
|---|---|
| `minimal`（默认） | 自己的 context 文件，以及根目录尚未提供的 skills。workspace 中与根目录相同的 skill（规范化比较，不包含 frontmatter 漂移）不会重复。 |
| `full` | 所有内容，与精简前相同。逐字节恢复以前的行为。 |
| `root` | 只有自己的 context 文件（`CLAUDE.md`，Codex 下还有 `AGENTS.md`）。根目录也会写入声明 workspace 的 library 和 preset skills。 |

`root` 适用于总是在仓库根目录启动会话的团队。该决定（`engines/shared/workspace-engine-decision.ts`）在写入前只计算一次，由 `render`、`sync` 和 `doctor` 共用，因此 preview、apply 和诊断都采用同一计划。对于 Claude，`sync` 不会删除（`prune: false`），只有 `render` 会清理。Codex 的 `sync` 根目录目标保留了 Codex 原有的按 marker 清理孤儿文件行为。精简时删除的内容会先备份（`navori backup`）。

`navori doctor` 和过时 harness 诊断（`crates/navori-core/src/diagnose/doctor_assets.rs`）会把 `minimal` 和 `root` 视为精简 harness 模式：模式省略的内容不会被报告为缺失；navori 生成但模式不再写入的残留内容会被报告。在 `full` 下，`doctor` 会添加一条提示：如果会话从根目录启动，workspace 的 hooks、agents、settings 和 `.mcp.json` 不会使用；这不会改变健康判定。

使用 `root` 时的操作警告：

- **设置前先更新 navori。** 旧版 navori 会拒绝 `"root"`，并因此拒绝整个 config（enum 有意保持严格：静默回退到 `minimal` 会在每个 workspace 中重新创建 skills）。编辑 config 前，先更新整个团队、CI 和 agents 使用的全局 CLI。
- **根目录中孤立的 `<slug>-<id>` 目录。** 重命名或删除 workspace 后，根目录此前为它写入的 `<slug>-<id>` 目录不会被发现或删除：清理只依据当前 config，不扫描目录。请手动删除这些目录。

## 2. Render pipeline — `navori render [--apply]`

`render` **默认执行 preview**（不写磁盘）；`--apply` 才会写入。写入是原子的，并且会先备份。`NAVORI_BENCH=1` 会记录每个步骤的耗时。

```mermaid
flowchart TD
    CMD["navori render"]
    READ["readConfig + serde validate<br/>(single-pass)"]
    ENG["renderClaudeEngine()"]
    P1["computeRenderPlan()<br/>CLAUDE.md (core+preset+plugins)"]
    P2["planSettings()<br/>.claude/settings.json"]
    P3["planManagedFile()<br/>agents · skills · quality-gate hook"]
    P4["plugin scripts + sub-block injects<br/>.claude/scripts/, engram→orchestrator.md"]
    GATE{"--apply?"}
    PREVIEW["预览<br/>显示计划，不写入"]
    WRITE["backup → writeFileAtomic (fsync)<br/>逐个处理待写输出"]

    CMD --> READ --> ENG
    ENG --> P1
    ENG --> P2
    ENG --> P3
    ENG --> P4
    P1 --> GATE
    P2 --> GATE
    P3 --> GATE
    P4 --> GATE
    GATE -- "default" --> PREVIEW
    GATE -- "--apply" --> WRITE

    click CMD "../crates/navori-core/src/render/command.rs" "render command"
    click READ "../crates/navori-core/src/config.rs" "readConfig"
    click ENG "../crates/navori-core/src/render/claude.rs" "Claude engine"
    click P1 "../crates/navori-core/src/render/plan.rs" "computeRenderPlan"
    click P2 "../crates/navori-core/src/render/claude_settings.rs" "buildClaudeSettings"
    click P3 "../crates/navori-core/src/render/managed_file.rs" "renderManagedFile"
    click WRITE "../crates/navori-core/src/atomic.rs" "writeFileAtomic"
```

## 3. 命令生命周期 — 如何使用

```mermaid
flowchart LR
    INIT["navori init<br/>检测 stack/preset/plugins"]
    EDIT["编辑 config<br/>add / configure / scan"]
    RENDER["navori render --apply<br/>写入输出"]
    WORK["在仓库中工作"]
    SYNC["navori sync --interactive<br/>按区块解决 drift"]
    INSPECT["doctor · status<br/>检查"]

    INIT --> EDIT --> RENDER --> WORK
    WORK -- "bundle 更新 /<br/>手动修改 = drift" --> SYNC
    SYNC --> WORK
    WORK -.-> INSPECT
    INSPECT -.-> EDIT

    click INIT "../crates/navori-cli/src/init.rs" "init"
    click EDIT "../crates/navori-cli/src/add.rs" "add / configure"
    click RENDER "../crates/navori-core/src/render/command.rs" "render"
    click SYNC "../crates/navori-core/src/sync.rs" "sync"
    click INSPECT "../crates/navori-cli/src/status.rs" "status / doctor"
```

## 4. Master plan — 由 slice 组成的 PLAN.md（v2）

v2 计划是一页 `specs/_plan/PLAN.md`：slice S<n>（actor -> 结果）表加决策 D<n>；`navori master init` 创建它并启用 `harness.masterPlan`。计划是 Markdown prose，按结构验证。

slice 在 `slice/S<n>-…` 分支上构建，或在 PR 标题中标记 `[S<n>]`；`navori master check --incoming <ref> --base <branch>` 是 PR 所带 slice 的 WIP 门禁，读取 `origin/<base>`（`--base` 必填），无 fetch 或浅克隆时按失败处理（在 CI 中请以 `fetch-depth: 0` 检出）；`navori master status`（`--qa`、`--line`、`--json`）从计划和 git 派生状态，只读。

验收属于用户：`navori master accept|reject S<n>|D<n> --approved-by user` 在 `navori/acceptance` 分支记录结论（`reject` 需要 `--notes`，即未完成任务）；`master-accept-confirm` 钩子要求人类确认，并覆盖对该分支的直接写入。agent 无法自我批准。结论中的 `by: "user"` 只是该分支中的纯文本，不是签名：真正的保障是确认钩子加上服务器端对 `navori/acceptance` 的保护。

**v1 已退役。** `navori master` 为原生实现且仅支持 v2。阶段子命令（`mode`、`ux`、`advance`、`part`、`close`、`delivery-*`、`template`）以 1 退出并指向 `navori master migrate`，它可从未关闭的 v1 阶段打印 v2 计划（dry-run）或用 `--write` 写入；v1 文件原样保留在磁盘上。

### 4.1 按 delivery 交付 specs — `navori spec classify` 和 `check`

`navori spec classify <feature>` 会比较任务数和估计 LOC 与 `sdd.deliveries`（`splitMinTasks`、`splitMinLoc`、`maxPrsPerSpec`；默认值为 12、1500、4），以决定 spec 通过一个 PR 交付，还是每个 delivery 一个 PR。`navori spec check` 会验证 `tasks.md`：milestones `M<n>`、标准、`T<n>` 任务对 `R<n>` 的覆盖，以及垂直交付 `E<n>`。每个 PR 只运行一次完整 gate；每个 milestone 的 gate 由 `navori receipt gate` 决定。

## 5. 核心：managed 区块

整个模型围绕生成文件中的 markers 运作。重新生成是幂等的，绝不会覆盖 marker 之外的内容。

```text
<!-- navori:managed id="idioma-rol" hash="a1b2c3" version="0.0.1" source="@navori/core" -->
## Idioma y rol
- Código inglés. Chat español neutro.        <- zona MANAGED (navori la regenera)
<!-- /navori:managed id="idioma-rol" -->

## Mis notas del proyecto                      <- zona USUARIO (navori nunca toca)
- lo que escribas acá sobrevive a todo render
```

- **`hash`** → 检测区块是否被手动编辑（内容 drift）。`sync` 会保留它或以交互方式解决（keep-mine / accept-new）。
- **`version`** → 最近一次修改区块内容（或其 frontmatter）的 navori 版本，而不是最近一次渲染它的版本。使用更新的 CLI 对未变内容重新 render，文件会保持逐字节相同；无版本的区块才会被标记。hash（body 的 sha1）不会改变。`.claude/settings.json` 和 `.mcp.json` 中的 `$navori.version` 遵循同一规则。
- **`harnessVersion`**（`navori.config.json` 可选的顶层键）→ 最近一次实际应用变更的 navori 版本。只有当 `render`/`sync`/`adopt --apply` 写入或删除了内容时才会写入；它不会降低。如果文件不在 navori 写入的规范 JSON 中，则会省略并发出警告。
- **Anti-rollback (#79)** → 每个区块的最低版本 = max（marker 的 `version`、`harnessVersion`）。较旧的 CLI 会跳过（`downgrade-skipped`）它会降级的区块和 JSON；`render --force` 仅在 `settings.json`/`.mcp.json` 中覆盖此保护。整个 apply 不会被拒绝。已接受的缺口：资源从 A→B→A 时，只有在较新 CLI 应用了其他实际变更后才受保护。
- **Marker 之外** → 属于你，不可触碰。这就是护城河：幂等重新生成而不破坏你的工作。参见 [markers.rs](../crates/navori-core/src/markers.rs)。

### 在 `sync` 中解决完整文件

完整的 managed 文件（agent、skill、hook、plugin script、`AGENTS.md` 等）若被手动编辑，只有保留 navori 对应 ID 的 marker 才能解决。此时 engine 会附加 `SkippedFile.resolution`（`absPath`、`basis`、`content`、`chmodExec?`）；它只会在 `user-modified-skipped` 之后计算——也就是 anti-rollback 之后，因此 `downgrade-skipped` 从不会携带该字段——且目标必须是常规文件，不能是 symlink。无 marker 的文件、子区块 skip、settings 和 Pi 都不会附加它；强制 render 结果与文件相同或失败时也不会附加。字段是否存在是唯一的“可解决”标准，输出 JSON 不包含内容。

- **`sync --interactive`**（或存在区块冲突/可解决文件时提供的“逐个解决”选项）会显示每个文件的 diff 并询问 keep/accept。写入前会先收集所有答案；取消不会写入任何内容。
- **写入：**已接受的文件会由 `commitWrites` 写入，正常 apply 前会创建 `<target>:sync` 备份。每次写入前都会重新确认文件仍是常规文件，且仍与展示的 `basis` 相同（TOCTOU）；否则会丢弃该项并发出警告，其他项继续。如果写入失败，之前的文件仍已写入（并打印其备份），后续文件不再尝试，命令以 exit 1 结束。重复运行命令是幂等的。
- **`--accept-new-files`** 会在不询问的情况下接受所有可解决文件。只有带 `--apply` 或 `--yes` 才会写入（否则是 preview）；它可与 `--accept-new` 一起使用，但与 `--keep-mine`（`bulk-flags-conflict`）和 `--interactive`（`bulk-flags-interactive`）一起使用时会被拒绝。若 CLAUDE.md 仍有未回答的区块冲突，`--yes` 仍以 1 退出；单独使用 `--accept-new` 从不会触碰完整文件（CI 语义保持不变，#523）。
- **`sync --json`** 添加 `acceptNewFiles`，并为每个冲突添加 `resolvable`（`bulk` | `none`），绝不会包含 `basis` 或内容。它报告解决后的状态：已解决文件会从 `conflicts[]` 和 `targets[].skipped` 移出，并进入 `written`/`backups`。
- **`resolution` 和 `markerlessResolution`：**保留完整 marker 的文件会有 `resolution`（可批量解决）。完全没有 `navori:managed` 文本的文件（#1242 未接管的 plugin scripts、`foreign` 资源）会有 `markerlessResolution`：只能通过 `--interactive` 替换整个文件，使用新鲜 render（`existingContent` 为 null，#637），给出中性警告，默认选择“保留”，并备份到 `~/.navori/backups`（保留 30 天；`navori backup restore`）。批量 flags（`--accept-new-files`、`--yes`、`--json`、`--dry-run`）从不读取它：`resolvable` 仍为 `none`，JSON 结构不变；没有交互回答时会显示 `sync.markerlessFilesInteractiveOnly`。部分 marker 或注释中的 `navori:managed` 字样都不产生这两个字段：需手动解决、将文件移到一旁，再运行 `navori render --apply`。

参见 [sync.rs](../crates/navori-core/src/sync.rs) 和 [commit.rs](../crates/navori-core/src/commit.rs)。

## 6. Claude Code 权限模式 — 参考表

这是查询参考，不是始终启用的指令：managed 的 `operaciones-seguras` 区块只链接到这里。模式由 host 设置，不由 agent 设置。官方文档：https://code.claude.com/docs/en/permission-modes

| 模式 | 无需询问即可执行 | 对你的影响 |
|---|---|---|
| `default` | 仅读取 | 每次编辑和每条命令都会询问：先批量整理，并在询问前说明理由 |
| `acceptEdits` | 读取、编辑、常见文件系统命令 | 可自由编辑；只读集合以外的 shell 命令仍会询问 |
| `plan` | 读取，以及 classifier 批准的命令 | **你不能写入**：架构分析、`auditor` 和 SDD spec 就是此模式的工作；执行时需离开该模式 |
| `auto` | 所有操作，但要经过 classifier 审查 | 每条 shell 命令都要支付一次 classifier 往返；读取、工作区内编辑和被 `allow` 覆盖的 MCP 调用无需支付，因此一次调用中的 `cmd1 && cmd2` 优于分成两次 |
| `dontAsk` | 仅预先批准的操作 | `Edit`/`Write` 不在 navori 的 `allow` 中，而且该模式会直接拒绝 `AskUserQuestion`：implement/review 循环无法执行。这是 navori 当前不支持的唯一模式——请用 `default`、`acceptEdits`、`plan` 或 `auto` |
| `bypassPermissions` | 所有操作 | 跳过询问，`allow` 规则不再生效；但 `deny` 规则仍会阻止操作，此模式和所有其他模式都一样；hook 也仍会阻止（任何模式下 `exit 2` 都是阻止）。仅用于隔离环境 |

### 6.1 Hook 阻止 — hard / ask / advisory 分类

每个以 `exit 2` 结束的 managed script 都会在 header `# Blocking classification (#1117):` 中声明分类（`hook-claims-vs-scripts.test.ts` 要求如此）。

| 类别 | 含义 | Hooks |
|---|---|---|
| `hard` | 已有判定或隔离措施；没有可批准的操作 | `guard-destructive`（限制、`--no-verify`、向 base force-push、对 root/home/system 使用 `rm`、重写 managed 文件、丢弃仍有未提交工作的整个工作树：`git reset --hard`、`git checkout -f` / `git checkout .`、未带 `--staged` 的 `git restore` 路径、`git clean -f`、PII 外泄通道：发往外部主机且携带 git 邮箱或 `NAVORI_PERSONAL_IDS` 条目的 Bash 请求），被拒绝 plan 的 `plan-gate`，cwd 无效或 gate 失败时的 `quality-gate-pre-commit`，`role-guard`、`implementer-no-markdown`、`subagent-no-background`、`engram-write-guard`、`pii-egress-guard`（WebFetch/WebSearch，仅 Claude） |
| `ask` | 缺少工具，无法判定；由人通过 UI 决定 | 缺少 navori 或没有 `plan` 子命令时的 `plan-gate`；缺少 runner 时的 `quality-gate-pre-commit` |
| `advisory` | `PostToolUse`：`exit 2` 只会到达模型 | `managed-drift-watch` |

阻止消息可直接采取行动：若存在安全路径，`route:` 行会写明做法（例如用字面目录执行 `git -C <dir>`，或拆分命令）。没有安全路径的阻止（对 root 或 home 执行 `rm`、fork bomb、块设备）不会提供 route。

只有当 `navori_can_ask`（[gate-ask.sh](../packages/core/core-assets/hooks/_partials/gate-ask.sh)）允许时才会发出 `ask`：非 Codex script、`jq`、`PreToolUse` payload，并且 `permission_mode` 是 `default`、`acceptEdits` 或 `auto`。`plan` 被排除（它可以在关闭 prompts 时运行）；空值、缺失或未知值也会排除。在 allowlist 之外，gate 会用 `exit 2` 阻止，因此 `ask` 不会静默变成 allow。Codex 忽略 `permissionDecision`：在那里始终是 `exit 2`。确认 hooks（`master-accept`、`comment-draft` 等）在所有模式下都保留 `ask`，其回退行为是允许。

Claude Code 文档中的 host `ask` 契约：

| 模式 | Hook `ask` | `exit 2` | Settings `ask` 规则 |
|---|---|---|---|
| `default`、`acceptEdits`、`plan` | 询问 | 阻止 | 询问 |
| `auto` | 强制显示询问 | 阻止 | 询问 |
| `dontAsk` | 自动拒绝 | 阻止 | 拒绝 |
| `bypassPermissions` | 未记录 | 阻止 | 询问 |
| `-p` | 拒绝 | 阻止 | 拒绝，除非由 permission host 处理 |

`guard-destructive` 不会询问。对变量执行 `rm` 时，它会阻止并在消息中给出字面形式 `rm -rf <absolute path>`，`settings-base.json` 的 `ask` 规则会将其转为原生确认。残余限制：该规则只匹配字面拼写；其他形式仍会被阻止。

PII 外泄（#1445）。“绝不向外部服务发送用户个人数据”这一规则有两个落点，原因是 spec 0039 R28 禁止在 Bash 路径上增加第二个 hook：Bash 的通道位于 `guard-destructive` 内（所有引擎），WebFetch/WebSearch 则由 `pii-egress-guard` 负责（仅 Claude；Codex 的托管网页搜索没有 hook，Pi 也没有该工具）。识别符为 git `user.email` 和以逗号分隔的 `NAVORI_PERSONAL_IDS`（少于 4 个字符的条目会被忽略）；无法解析出任何识别符时不做任何处理。`NAVORI_PERSONAL_IDS`：以逗号分隔的额外个人识别符列表（完整姓名、用户名），PII 外泄规则须将其排除在发往外部主机的请求之外，此外还会读取 git `user.email`（始终读取）。少于 4 个字符的条目会被忽略。请在启动代理的 shell 中设置它。 Claude Code 不会将会话邮箱传递给 hook，因此用户须设置 `NAVORI_PERSONAL_IDS` 以覆盖该邮箱；git `user.email` 会被自动读取。“网络请求至外部主机”指正在执行的 shell 片段运行 curl、wget、http/https/xh/xhs，或内联的 node/bun/deno/python fetch，且目标主机不是 localhost、回环地址或私有网段（10/8、172.16/12、192.168/16）。匹配方式为不区分大小写的字面量，并包含 URL 编码形式。拒绝消息从不回显命令或识别符：它指明规则与来源，建议使用 `navori-agent/1.0`。失败契约：在廉价门控匹配之前，任何错误都放行；匹配之后，任何错误都拒绝（“无法验证”），且该通道在子 shell 中运行，因此绝不会禁用守卫的其他规则。已记录的假阴性：git（push、commit --author）、gh、ssh、scp、rsync、MCP 工具、sh -c、eval、hook 无法看到展开结果的值（`$EMAIL`、`--data @file`、`-K cfg`）、脚本文件。确实需要真实联系邮箱的请求，由用户自行执行。

### 6.2 Codex 说明

- **更精简的 `AGENTS.md`：**Codex 会省略 skills 索引（它会原生列出 skills），将 agent roster 缩成一个分句，并且只在 `orquestacion.md` 中出现一次 `qualityGate.full`。
- **目录过旧时不降低模型档位：**由旧 Codex 客户端写入的目录不会降低已 render 的模型。同系列中版本高于目录的 `previous` 会保留。
- **subagent 的 Engram 写入守卫：**`engram-write-guard` 按角色实施策略。`auditor` 可以读取并保存（`mem_save`）；`implementer`、`reviewer`、`scout` 只能读取；`architect`、`scribe` 无权访问；其他角色只能读取。拒绝访问时以 `exit 2` 退出。缺少 `jq` 或 `node` 时 hook 也会阻止；没有 engram 的仓库中 hook 不生效。

### 6.3 Windows（win32）

- **显式启用与最低版本。** `win32` 必须列在 `project.platforms` 中。当 Windows 主机未列出它，或已列出但缺少 Claude Code 或其版本低于 2.1.295 时，`render --apply`、`init` 和 `sync --apply` 会在任何写入前以 69 退出。
- **Shell 通道。** 命令 hook 通过 Git Bash 运行（`"shell": "bash"`），并设置 `"onFailure": "block"`，因此无法运行的 hook 会阻止该调用。
- **原生 hook 让行（D6）。** 在 Windows 上事实探测关闭，原生 hook 让行，由 shell 守卫 `guard-destructive.sh` 决定。Rust 版本与 shell 版本做一致性测试。
- **盘符路径写法。** `C:\`、`C:/`、`/c/` 和 `\\?\C:\` 在复制目标检查（Windows 主机上）和规则 6b（重定向或 `tee` 写入 managed 路径，项目根为盘符路径时）中被折叠为同一形式，shell 和 Rust 都是如此。规则 6b 也匹配带引号的单反斜杠写法。
- **PowerShell 和 cmd。** PowerShell 工具获得 `ask` 规则。通过 Bash 调用的 `cmd`、`pwsh` 和 `powershell` 会被询问；在 `allow` 会让它们不经询问运行的地方则被拒绝。
- **`.gitattributes` 区块。** 仅在 win32 下渲染；用户的行会保留。移除 win32 时删除该区块的功能尚未实现。
- **已声明的限制。**
  - 规则 `rm_drive` 在 Unix 上也会阻止 `a:` 或 `C:\Windows` 这类 `rm` 目标，因为模式是共用的。
  - 规则 `rm_root` 和 `rm_home` 不覆盖 `C:/` 这类盘符根。要扩大范围，需要同时修改 shell 和 Rust 规则。
  - 规则 6b 的 Rust 分支没有自己的端到端测试。它的折叠针对 hook 的实际 `sed` 行测试；端到端测试仅限 Unix 且需要 `jq`。

## 7. 退役插件

退役插件（`RETIRED_PLUGINS`，位于 [render/plugins.rs](../crates/navori-core/src/render/plugins.rs)）不再有 manifest，因此无法重新 render 它的 scripts 来比较字节。判定来自文件本身以及仍有哪些调用方。策略位于 [render/retirements.rs](../crates/navori-core/src/render/retirements.rs)，由三个删除位置共用：Claude 清理、`.codex/scripts` 清理，以及 `render --prune`。只有 `retiredAssetKeepReason` 返回 `null` 时才会删除路径；否则会保留，render 会显示原因，`doctor` 也会报告。

**归属。** 逐个文件评估（目录会完整遍历；任意位置出现 symlink 都会保留它）。符合以下三种情况之一时，文件归 navori 所有：

- managed marker 完整（hash 已验证，未被更新版本的 navori 封存），且 managed 区块外没有内容；
- 没有 marker，但逐字节等于 #637 之前的 render（旧版指纹，位于 [render/plugin_scripts.rs](../crates/navori-core/src/render/plugin_scripts.rs)）；
- 没有 marker，且注册表条目声明 `deleteForeign`（script marker 出现之前留下的残余文件，不在指纹表中）。

完整 marker 的区块之外如果有内容，则会作为 `modified` 保留。

**引用。** 如果还有其他内容能调用 navori 文件，它就会继续保留：

- `native-hook-declared`：`plugins.<id>.nativeHook: true`；用户手动接线，可能使用任何扫描都不会跟踪的路径。
- `settings-referenced`：本次 render 没有重写的、包含 hooks 的 config（被跳过的 `settings.json` 或 `config.toml`，或 `.claude/settings.local.json`）引用该 script。
- `hook-referenced`：某个 hook source 引用了该 script。

其他保留原因（`foreign`、`newer`、`modified`、`ephemeral`、`symlink`）位于 [render/removable.rs](../crates/navori-core/src/render/removable.rs) 的 `KeepReason` 中。查找方式是匹配基础文件名的子字符串，因此比较保守：注释中提到 script 也会使其保留。

**读取的 hook sources。** [render/hook_sources.rs](../crates/navori-core/src/render/hook_sources.rs) 中的 `read_hook_sources` 会在每次 render 中惰性运行一次：

- git 解析出的 hooks 目录（遵守 `core.hooksPath`，不包含 `.sample` 文件）和 `.husky/**`；
- lefthook configs（根目录和 `.config/` 下的 `lefthook*` 与 `.lefthook/`）、`.pre-commit-config.yaml`、`.overcommit.yml`、`package.json`、`Makefile` 和 `.github/workflows/*.yml|yaml`；
- 一层委托：如果仓库内的相对路径指向 hook entry，也会读取该路径。

**不会发现：**两层或更多层委托、运行时拼接的路径、仓库外的调用方（IDE tasks、其他 CI），以及 lefthook 的 `extends` 或 `remotes`。

**退役区块。** 退役插件的 managed 区块和子区块会从 `CLAUDE.md` 与 skills 文件中移除，并由守卫保护（#1273）：手动编辑的区块标记为 `retired-kept`；由更新版 navori 封存的区块标记为 `downgrade-skipped`。两者都不算冲突。

**`doctor`。** [diagnose/health.rs](../crates/navori-core/src/diagnose/health.rs) 中的 `scanRetiredPluginLeftovers` 会报告 config 仍声明的退役 ID、磁盘上的退役 scripts 及其保留原因（如果下一次 `render --apply` 会删除则没有原因）、仍存在的退役区块，以及 hook sources 中的引用；当 script 不存在时设置 `scriptMissing`。这些仅是警告：不会进入 `computeHealthVerdict`，因此不会改变 `ok`、exit 2 或 `--strict`。

## 关键文件

| 组件 | 文件 |
|---|---|
| Config + schema (serde) | [config.rs](../crates/navori-core/src/config.rs) |
| Render plan (CLAUDE.md) | [render/plan.rs](../crates/navori-core/src/render/plan.rs) |
| Managed markers (inject/diff/hash) | [markers.rs](../crates/navori-core/src/markers.rs) |
| Claude engine | [render/claude.rs](../crates/navori-core/src/render/claude.rs) |
| Settings deep merge | [render/claude_settings.rs](../crates/navori-core/src/render/claude_settings.rs) |
| Agent/skill/hook render | [render/managed_file.rs](../crates/navori-core/src/render/managed_file.rs) |
| Presets / Plugins | [render/presets.rs](../crates/navori-core/src/render/presets.rs) · [render/plugins.rs](../crates/navori-core/src/render/plugins.rs) |
| Health check (doctor/status) | [diagnose/health.rs](../crates/navori-core/src/diagnose/health.rs) |
| Stack detection | [diagnose/detect.rs](../crates/navori-core/src/diagnose/detect.rs) |
| Commands | [navori-cli/src/](../crates/navori-cli/src) |
| Bundled assets | [core-assets/](../packages/core/core-assets) · [plugins/](../packages/plugins) |

> 生成 v0.2 的 release plan 位于
> [specs/0003-v0.2-quality-velocity-tokens/design.md](../specs/0003-v0.2-quality-velocity-tokens/design.md)。
