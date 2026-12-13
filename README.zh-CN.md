> [English](README.md) | [Español](README.es.md) | [简体中文](README.zh-CN.md)

<div align="center">

# navori

**面向 Claude Code（及其他 AI 引擎）的多代理 harness 与 SDD 脚手架。**

[![npm](https://img.shields.io/npm/v/navori?color=8b5cf6)](https://www.npmjs.com/package/navori)
[![CI](https://github.com/UlisesCm/navori-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/UlisesCm/navori-harness/actions/workflows/ci.yml)
[![node](https://img.shields.io/node/v/navori)](https://nodejs.org)
[![license](https://img.shields.io/npm/l/navori?color=8b5cf6)](./LICENSE)

</div>

`navori` 只需**一条命令**，就能将你的 Claude Code 配置（agents、skills、hooks、`CLAUDE.md` 和 `AGENTS.md`）带到任何代码仓库，并持续更新，同时保留本地自定义内容和已有工作。

```bash
npx navori init           # wizard con detección de stack
# o, sin preguntas — harness completo sin instalar nada externo:
npx navori init --recommended
# o, + proveedores externos (tgrep, acli) y política estricta:
npx navori init --full
```

`--recommended` 使用你已有的软件运行完整 harness（Engram 始终启用；仓库配置了 GitHub remote 时启用 `+gh`），不会安装任何东西。`--full` 会增加外部 provider（需要你自行安装对应二进制；CodeGraph 仍需选择启用）、严格策略（`posture`/`reviewRigor`/`testsForNewCode`）、必需的 monorepo 扫描，以及必需的 pre-commit hook。

> 📦 npm：[`navori`](https://www.npmjs.com/package/navori) · 📖 CLI 完整参考：[`packages/cli/README.md`](./packages/cli/README.zh-CN.md)

---

## 问题

为 agent 构建一套实用的 harness（专用 agents、skills、hooks、质量门和 SDD 约定）后，这些知识会保存在**一个**仓库的 `.claude/` 和 `CLAUDE.md` 中。要在其他仓库复用，就得复制粘贴；内容变化后再手动同步，久而久之容易过时。

`navori` 让这套 harness **可版本控制且可复现**：签入仓库的 `navori.config.json` 描述项目，CLI 据此重建所有资源。`<!-- navori:managed -->` 之类的标记用于区分 CLI 管理的内容和你自行编辑的部分。

## 它会生成什么

运行 `navori init` 后会生成：

- **`navori.config.json`** — 仓库的事实来源，记录技术栈、预设、插件、质量门和检测到的库。
- **`CLAUDE.md`** — CLI 会同步其中带版本信息的 managed blocks，同时保留这些区块之外的手动内容。
- **`.claude/`** — agents、skills、hooks 和 `settings.json`；默认只读，并通过 guard 拦截破坏性命令。

## 工作原理

**五层级联结构**——每层都在前一层基础上细化；越具体的设置优先级越高：

```
Core  →  Preset  →  Workspace  →  Project config  →  Engine adapters
```

- **Core** — 通用基线：agents、skills、hooks 和 SDD 协议。
- **Preset** — 面向特定技术栈的层，提供中性基础预设（`vite-react-ts`、`express`）和其上的专用变体（Next.js、NestJS、Express+Mongoose、Vite+Mantine、Astro、Medusa、background-worker 等）。
- **Library skills** — 可跨预设复用的模块化 skills，根据依赖检测注入。无论使用哪个预设，只要仓库包含相应依赖，就会获得 `socketio`、`mongoose`、`redux-toolkit`、`formik`、`zod` 等 skills。
- **Workspace** — 涉及多个仓库的改动可继承的默认设置。
- **Project config** — 在 `navori.config.json` 中设置项目覆盖项。
- **Engine adapters** — Claude Code（`.claude/`）和已冻结的 Codex（`AGENTS.md`、`.agents/skills`、`.codex/agents`、hooks 和 MCP），以及通用 `AGENTS.md`、Cursor 和 Copilot。Pi 需显式启用（`.pi/` 中包含扩展和 agents，skills 位于 `.agents/skills`）；最低版本为 1.1.0，经过测试的版本为 1.4.0，Pi 要求 Node.js >= 22.19。矩阵和限制见 [docs/pi.md](./docs/pi.zh-CN.md)。

Codex 已**冻结**：该引擎作为需显式启用的选项保留在 CLI 中，不再变更，也不再增加新功能，其保障能力对等性不再维护。要在 Claude 旁边配合 Codex 和其他工具使用，请使用 `["claude", "agents-md"]`；无需额外设置 `codexMode`。最后一版对等映射见 [`docs/native-overlap.md`](./docs/native-overlap.md)。

- 使用 Codex 执行 `navori render --apply` 后，运行 `navori codex trust` 以批准项目 hooks。hooks 发生变化时（例如启用 `masterPlan` 或 tgrep 后）以及在每个 worktree 中都要重新执行；`navori doctor` 会按路径提示缺少信任授权。
- 要求 Codex >= 0.160.0；版本较低时 `doctor` 会发出警告。
- Hooks 会调用全局安装的 npm 二进制，因此要保持更新。二进制版本低于仓库版本时，`doctor` 会发出警告。
- tgrep 搜索 guard 只有在索引存在时才会拦截（`tgrep index`）；没有索引时，搜索会放行。

**同步模型** — managed blocks 带有 `hash`、`version` 和 `source`。`sync` 会报告可用更新，并在替换你手动编辑过的区块前发出警告。每次写入前都会创建备份。

**按 agent 配置模型** — 每个 agent 都使用自己的 `model` 和 `effort`：`orchestrator` 与 `architect` 使用 `opus`/`xhigh` 处理判断和设计；`implementer`、`reviewer`、`scout` 与 `auditor` 使用 `sonnet`/`medium` 进行综合；`scribe` 使用 `haiku`/`low` 执行机械工作。机械工作不会按判断类任务的成本计费。聚焦的输出和按事件配置的质量门（仅运行所需检查，并行执行）也能降低每次会话的成本。详见 [`docs/recipes/model-tiering.md`](./docs/recipes/model-tiering.zh-CN.md)。

## 分级规划

`navori plan classify` 根据仓库信号（`project.criticalPaths`、新增依赖、模式迁移、资金/凭证/PII 等）衡量任务复杂度（0–10），并分配相应级别：

| 级别 | 含义 |
|---|---|
| 0 | 微小任务 — 无需 workplan，直接免于质量门。 |
| 1 | 标准任务 — 由 `implementer`/`reviewer` 使用 workplan，无需预先设计。 |
| 2 | 需要设计 — 首先由 `architect`（`opus`/`xhigh`）处理，交付包含至少 3 个方案和一项建议的 `solution_<scope>.md`。 |
| 3 | 与级别 2 相同，但范围更大（多仓库、共享契约）——仍由 `architect` 在任何人编写代码前决定设计。 |

启用 `harness.planTiers: true` 后，`PreToolUse` hook（`navori plan gate`）会拒绝派遣缺少对应级别有效 workplan 的子代理。连续两次被拒后，要求会提升到下一级（增加交付物，而不只是增加尝试次数）。如果未安装 `navori` 或没有 `plan` 子命令，hook 不会给出判定：在会显示提示的模式下，它会请求确认，而不是无声阻断。`navori plan classify --diff` 会对实际 diff 运行同一分类器，并在工作超出声明级别时发出警告。

**共存** — 已经有自己的 harness（编排/SDD）？`blocks.exclude` 可以让 Navori 与之共存，不覆盖你已有的区块：使用 `navori configure blocks` 选择不渲染 `orquestacion` / `sdd`，harness 的其他部分保持不变。

## 命令

| 命令 | 功能 |
|---|---|
| `init` | 检测技术栈并通过向导初始化（也可用 `--recommended` 跳过问题且不安装外部工具，或用 `--full` 添加外部 provider 和严格策略）。 |
| `refresh` | 重新检测仓库、刷新配置并运行完整引擎——让项目保持最新状态。 |
| `update` | 从 npm 更新 Navori，并使用新二进制运行 `refresh`（`--cli-only` 会在更新 CLI 后停止）。 |
| `render` | 为每个已配置引擎生成原生文件（默认预览；`--apply` 写入文件）。`--all` 一次性渲染全局注册表中的**所有**仓库，可用一条命令在 Navori 版本升级后完成推广。 |
| `sync` | 通过冲突解决和备份刷新所有已配置的引擎。 |
| `add` / `remove` / `configure` | 启用插件 / 停用插件并清理其区块和脚本 / 无需重新初始化即可调整配置。`configure migrate` 会重命名已弃用且导致配置无法加载的键（`--all` 会处理整个注册表）。 |
| `doctor` / `status` | 检查配置和漂移，并提示外部工具版本（仅供参考，不影响 `--strict`）/ 快速快照。 |
| `sync`（逐文件） | 除区块外，还可交互式替换没有标记的文件（`--accept-new-files` 一次接受全部文件）。 |
| `spec <classify\|check>` | 将 spec 分类为一个 PR 或按交付拆分的多个 PR（`classify`），并验证其 `tasks.md`（`check`）：里程碑、标准、覆盖情况和纵向交付。 |
| `plan <sub>` | 分级规划（`classify`、`render`、`update`、`check`、`gate`）；参见[分级规划](#分级规划)。 |
| `gate <fast\|full>` | 运行质量门，将完整输出写入日志（`.navori/state/gate/`），并仅在 stdout 输出简洁判定。 |
| `handoff <check>` | 在派遣下一个 agent 前验证 implementer 的 handoff。 |
| `codex trust` | 批准 `~/.codex/config.toml` 中的项目 hooks。 |
| `receipt <sign\|check\|gate\|review>` | 发布前为已审阅内容生成凭据；`gate` 决定每个里程碑需要范围受限的质量门还是完整质量门。 |
| `tools notice` | 为启动 hook 发出待处理的外部工具版本通知（`--ack` 将其标记为已送达）。 |
| `master <sub>` | 主计划 v2：由用户验收 slice 的 PLAN.md（`init`、`status`、`check --incoming --base`、`accept`/`reject`、`migrate`）。v1 阶段子命令（`mode`、`ux`、`advance`、`part`、`close`、`delivery-*`、`template`）已退役；`master migrate` 会把未关闭的 v1 阶段迁移到 v2 计划。结论中的 `by: "user"` 只是 `navori/acceptance` 分支中的纯文本，不是签名：真正的保障是确认 hook 加上服务器端对该分支的保护。 |
| `adopt` | 将你手动编写的 harness 文件纳入 Navori 管理（添加管理标记，不重写内容）。 |
| `workspace` / `dominio` | 管理跨仓库配置，以及工作区的持久知识库。 |
| `preset` / `scan` / `backup` / `migrations` | 本地预设、monorepo、恢复和迁移。 |

→ 完整命令表、预设和插件见 [`packages/cli/README.md`](./packages/cli/README.zh-CN.md)。

## 迁移到 0.13

- 你的仓库无需任何改动。执行 `npm i -g navori@0.13` 后，`navori --version` 应输出 `0.13.1`。
- 从全局安装的 0.12.x 升级时，请使用 `npm i -g navori@latest`，不要用 `navori update`：在 macOS 和 Linux 上，0.12.x 的 `navori update` 识别不出全局安装，它会用新版本重新渲染 harness，CLI 却仍停留在 0.12.x。如果已经发生，先运行 `npm i -g navori@latest`，再运行 `navori render --apply`。从 0.13.1 起，`navori update` 可以更新全局安装。
- CLI 现在是 macOS（arm64、x64）和 Linux（arm64、x64）上的原生二进制程序，npm 通过可选的平台包（`navori-<os>-<cpu>`）安装它。在其他平台上，该包会运行随包发布的冻结 TypeScript CLI。
- 使用 npm 12 或更高版本时，除非 `allow-scripts` 包含 `navori`，否则会跳过该包的 postinstall（npm 11 仅发出警告并仍会执行）。三个 bin 会保持为 Node 启动器：navori 仍可工作，但每个钩子都会多耗时约 30 毫秒的 Node 启动开销，`navori doctor` 会报告此情况。修复 A：执行 `npm config set allow-scripts=navori --location=user` 后重新安装，或执行 `npm i -g navori --allow-scripts=navori`。修复 B：运行一次 `navori self-link`。它会用 `navori-<os>-<cpu>` 二进制文件替换三个 bin（全部替换或全部不替换）；运行即表示同意，不会弹出提示。在 pnpm 布局下、开发检出目录中、`bin/` 只读，或 bin 是符号链接或属于其他用户时，它会拒绝执行并说明原因。钩子从不运行它。之后再执行 `npm i -g navori` 会恢复启动器，因此需要重新运行。`npm rebuild navori` 不会运行被阻止的 postinstall。当 `node_modules` 在多个操作系统间共享时，`self-link` 会链接运行它的操作系统的二进制文件。
- 安装了二进制的平台上，没有任何命令会交给这个冻结的 TypeScript CLI，无需另行安装任何东西。`NAVORI_TS_CLI` 会被忽略：设置它只会打印一行警告。二进制未建模的情形以退出码 69 停止，输出的消息会指明命令和原因，并写明 `Nothing was written`；退出码 72 表示可能已写入内容。
- `navori doctor --json` 为原生实现，从不委托给 TS。它未建模的情形以 JSON 正文和退出码结束：无效配置被拒绝（`config-invalid`，退出码 1）；在注册项已渲染的 Codex 仓库中使用相对路径的 `CODEX_HOME` 被拒绝（`codex-home-relative`，退出码 1）；存在 master plan 注册表、插件声明了钩子或移植版缺少某项扫描时，以退出码 69 和 `{"ok":false,"error":"unmodeled","cause":"<id>"}` 停止。`provenance` 描述正在运行的二进制文件，不含 `host.node` 或 `host.bun`。
- 安装了平台二进制时，`crates/ported.json` 标记为 `active` 的钩子在 Claude Code 和 Pi 中以原生方式裁决；否则运行渲染出的 shell 主体，裁决相同。其余钩子继续运行其 shell 主体。钩子采用失败关闭：未建模的情形或钩子失败时，仅在 Claude Code 的 `default`、`acceptEdits` 和 `auto` 权限模式下询问；在 `plan`、`bypassPermissions`、`dontAsk`、无模式或其他 engine 下则以退出码 2 阻止（建议性钩子为退出码 1）。
- 当受管理的文件含有 git 冲突标记时，`render`、`sync` 和 `remove` 会拒绝写入并列出这些文件；`--force` 也无法绕过（#1660）。
- `navori.config.json` 中的 `claudePlugins` 用于声明 Claude Code 插件，`render` 会将 `enabledPlugins` 写入 `.claude/settings.json`（#1747）。

## 迁移到 0.12

- 已移除 `global` 命令、launchd 收集器和 `audit`。配置中遗留的 `audit` 或 `hooks.auditMode` 会被忽略。`doctor --json` 不再输出 `globalScope`。
- 已移除 `jscpd` 和 `semgrep` 插件：执行 `navori add jscpd|semgrep` 会提示它们已弃用。
- Pi 的最低版本升至 1.1.0：Pi 0.87.x 不再提供 `navori_subagent`。Node.js 最低版本：>= 22.12。
- `navori update` 现在会更新 CLI（查询 npm、确认、安装，然后运行 `navori refresh`）。原有行为改由 `navori refresh` 执行，不再提供别名：此前用 `navori update` 重新同步 harness 的脚本必须改用 `navori refresh`。
- 使用 `navori render --apply` 迁移（清理 Navori 管理的已弃用资源），然后运行 `navori doctor`（报告残留项）。

## 在你的仓库中扩展 Navori

Navori 安装的是基线；让它在**你的**仓库中发挥价值的，是只有你掌握的知识。有四个位置可以存放这些内容，成本从低到高排列。成本最低的方式往往效果最好，因为规则就放在 agent 本来会查看的地方。

| 你掌握的内容 | 应放在哪里 |
|---|---|
| 仓库专属规则（自有模式或数据层约定） | 已覆盖该主题的 skill 的 **user section**。 |
| 任何已安装 skill 都未涵盖的知识 | `.claude/skills/<id>/SKILL.md` 中的**项目本地 skill**，并在 `project.localSkills` 中声明。 |
| 可在多个仓库复用的技术栈知识 | **本地 preset**（`navori preset init <id>`）。 |
| 二进制或 MCP server 的封装 | **plugin**（属于 Navori，不属于你的仓库）。 |

`navori doctor` 会配合你新增的内容，并指出仍待处理的机会：声明了 id 却缺少对应文件、只需在 `description` 中说明适用时机就能启用的 skill，或等待填写仓库规则的 user section。

→ 完整指南（包含让方案更有说服力的四个问题）见 [`docs/EXTENDING.md`](./docs/EXTENDING.zh-CN.md)。`SKILL.md` 文件契约（frontmatter、类型、上限、触发条件）见 [`docs/recipes/skill-authoring.md`](./docs/recipes/skill-authoring.zh-CN.md)。

## Monorepo 结构

```
navori-harness/
├─ crates/
│  ├─ navori-cli/     # `navori-rust` 二进制程序（以 `navori` 发布）
│  ├─ navori-core/    # render、config、manifest 与内嵌资源
│  ├─ navori-hooks/   # 原生钩子（其签名实现的来源）
│  ├─ ported.json     # 哪些部分原生运行，以及每个钩子的模式（shadow / active）
│  └─ ported-history.jsonl  # 只追加的 port/activate 历史
├─ packaging/
│  ├─ npm/            # `navori` 包的 JS bins、启动器与 postinstall
│  └─ legacy.json     # 冻结 TS（`navori-legacy`）的固定版本
├─ packages/
│  ├─ cli/            # 冻结的 TypeScript CLI（无二进制的平台）
│  ├─ core/           # @navori/core — managed assets（agents、skills、presets、hooks）
│  └─ plugins/        # acli · codegraph · engram · gh · tgrep
├─ apps/
│  └─ website/        # landing + docs (Astro, deploy a GitHub Pages)
└─ package.json      # workspaces + trustedDependencies (bun)
```

`@navori/core` 和插件会在**构建时打包**（不会单独发布）：只需执行一次 `npm i -g navori` 即可获得全部内容。

## 开发

本地开发和 CI 使用 Node 26.13.0（固定于 `.nvmrc`）和 bun 1.4.4；已发布的 CLI 保留其声明的最低要求 Node >= 22.12，CI 会针对构建后的二进制文件进行冒烟测试。

```bash
bun install
bun run build                 # build de todos los paquetes

bun check                     # quality gate completo (lo que corre el job checks de CI)
bun check:fast                # pasada rápida: deps, format, jscpd, ast-grep
bun hooks:install             # instala el pre-commit: check:fast (sin tests)

# probar el binario local sin publicar:
node packages/cli/dist/index.js init --cwd /ruta/a/un/repo

# CLI en Rust (toolchain fijado en rust-toolchain.toml)
cargo build --release -p navori-cli   # target/release/navori-rust
cargo test --workspace --locked
bun run rust:hooks-sync              # cabeceras firmadas de los hooks nativos + render
```

Rust 工具链固定在 `rust-toolchain.toml` 中（1.99.1，含发布所需的四个 target）。修改 `crates/navori-hooks` 后，运行 `bun run rust:hooks-sync`：它会重写 `crates/ported.json` 中过时的哈希和原生钩子的头部，重新渲染，并运行 `cargo install`（`--no-install` 只构建不安装）。`bun run rust:hooks-sync --check` 不写入任何内容，发现过时内容时会失败。

**质量门**：在仓库根目录运行 `bun check`。它是 `navori.config.json` 中 `qualityGate.full` 的别名；该配置是质量门的**唯一来源**。`CLAUDE.md` 中的 managed blocks 和 `publish` skill 的 PR 质量门都由此生成。不要复制到其他文件：副本会逐渐与原配置不一致。

→ 贡献方式、镜像重新渲染的触发条件和 PR 规则见 [`CONTRIBUTING.md`](./CONTRIBUTING.zh-CN.md)。项目接受与不接受的内容见 [`docs/DIRECTION.md`](./docs/DIRECTION.zh-CN.md) 和 [`docs/EXTENDING.md`](./docs/EXTENDING.zh-CN.md)。

## 发布

发布需要手动操作，并且必须按**以下顺序**进行。分支流程是 `dev` → `main`：tickets 合并到 `dev`，只有发布才从 `dev` 进入 `main`。从 0.8.2 起，第 4 步的提交必须**通过 PR**，不能直接 push。此前 README 曾写明直接发布，同时又提醒没有 PR 可供事前查看——也就是说，CI 只能在发布树已经合入后才能验证。

1. 在 `apps/website/src/content/releases.ts` 中编写该次 minor 版本的条目（标题 + 3–5 个项目符号，提供西班牙语和英语版本）。如果当前 CLI minor 版本没有对应条目，`landing-inventory.test.ts` 中的 "release notes" 检查会失败。
2. 更新 `packages/cli/package.json` **以及** `Cargo.toml` 中 `[workspace.package]` 的版本号，然后运行 `cargo update --workspace`（使用 `--locked` 时，在更新 lock 之前构建会失败）。二进制程序报告的是 Cargo 版本，各个包也从这里取版本号。
3. **必须重新渲染镜像，不是可选步骤：**

```bash
   cargo build --release -p navori-cli && target/release/navori-rust render --apply
```
   每个 managed block 的标记都会记录 CLI 版本，因此第 2 步的版本更新会让整个仓库的已渲染镜像过时。从 0.6.0 升到 0.6.1 时，`.claude/` 和 `CLAUDE.md` 中共有 **30 个文件**受影响。跳过这一步会让 tag 指向不一致的树，并导致发布后 `main` 上的第一次 CI 失败（`bun run check:render`，#421）。走 PR 流程可以在合并前发现问题；直接 push 时就没有这道检查。
4. 提交 `chore(release): navori vX.Y.Z`，同时包含版本更新**和**第 3 步的重新渲染。推送到 `dev`，并像其他 ticket 一样创建指向 `dev` 的 PR。
5. 创建 `dev` → `main` 的 PR 之前，在你的 home 目录下用一次性克隆检查 `dev` 的最新提交：`render --apply` 不报告任何变更，`navori gate full` 通过，并用与 CI 相同的参数运行 semgrep。CI 只在指向 `main` 的 PR 和 push 上运行 semgrep，所以指向 `dev` 的 PR 看不到它的发现；0.12.4 的问题直到指向 `main` 的 PR 才出现（#1612，由 #1613 修复）。

```bash
   docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$PWD:/src" semgrep/semgrep \
     semgrep scan --config p/default --error --metrics=off \
     --baseline-commit "$(git merge-base HEAD origin/main)"
```

   请使用克隆而不是工作树：baseline 模式会检出基线再恢复文件，这会改变文件的 mtime（不加 `--user` 时还会让文件归 root 所有）。以 snap 安装的 Docker 无法挂载 `/tmp`。
6. 创建从 `dev` 指向 `main` 的 PR，使用**合并提交，不要 squash**。这样 `dev` 仍是 `main` 的祖先，后续发布不会带入被改写的历史。合并后 `dev` 会落后于合并提交；将它 fast-forward 到 `main`，使两个分支保持一致。
7. 创建 tag `vX.Y.Z`——**从 0.8.6 起自动执行**。当 `main` 上的 `packages/cli/package.json` 发生变化时，`release-tag.yml` 会在该次 push 的 HEAD（第 6 步的合并提交，其中包含 `chore(release)` 提交）创建并 push 带注释的 tag；如果 tag 已存在则不重复创建。该操作具备幂等性，重新运行不会产生变化。

   之所以自动化，是因为 **0.8.4 和 0.8.5** 都漏掉了这一步，而且第二次漏掉时，准确命令已经写在这里。影响会延迟出现且不易察觉：`check-asset-commands.mjs` 会与最新 tag 比较，因此没有 tag 的发布会拿前一个版本做校验。仓库已经是 0.8.4，它却仍会报告“存在于 v0.8.3”，而检查不会失败。

   如需手动执行：`git tag -a vX.Y.Z <第 6 步之后 main 的 HEAD> && git push origin vX.Y.Z`。在 `dev` → `main` 流程启用前发布的 tag 直接指向 `chore(release)` 提交，例如 `v0.8.2` → `285fa51` 和 `v0.8.3` → `6f32a00`。
8. 合并后在 `main` 上，从发布提交对应的 `rust-release.yml` 运行产物（`navori-<platform>`、`navori-legacy`、`npm-packages`）发布，而不是从 `packages/cli` 发布（先执行 `npm login`）。每个包都以 `--tag next` 发布，因此 `npm i -g navori` 不会拿到发布到一半的版本；`latest` 只在最后移动，顺序如下：
   1. `node scripts/js/dist-assemble.mjs check-pin` 输出 `packaging/legacy.json is complete`。
   2. `navori-legacy`：用 `node scripts/js/dist-assemble.mjs legacy --from-pin --out <dir>` 重新构建（integrity 与固定值不一致时会失败）并发布。`npm view navori-legacy@X.Y.Z dist.integrity` 必须等于固定文件中的 `integrity`。
   3. 从 `npm-packages/` 发布四个平台包（`navori-darwin-arm64`、`navori-darwin-x64`、`navori-linux-arm64`、`navori-linux-x64`）。
   4. 对这五个包执行 `npm view <package>@X.Y.Z version`。缺少任何一个都不要发布 `navori`。
   5. `navori`：`dist-assemble.mjs --out <dir> --pack` 加上每个平台一个 `--binary <platform>=<path>`，会从 npm 下载 `navori-legacy` 并对照固定值校验；然后发布该 tarball。
   6. 在临时目录中做冒烟测试：`npm i navori@next`；`npx navori --version` 输出 `X.Y.Z`，`npx navori doctor --json` 由原生二进制响应，`scripts/js/dist-legacy-smoke.mjs` 使用已安装的二进制和从 registry 下载的 legacy tarball 通过。
   7. 按相同顺序（legacy、平台包、最后 `navori`）执行 `npm dist-tag add <package>@X.Y.Z latest`，再执行 `npm view navori version`。

   绝不使用 `npm unpublish`。第 7 步之前出错：修复后发布下一个补丁版本。第 7 步之后出错：`npm dist-tag add navori@<previous> latest` 让用户回到上一版本，并用 `npm deprecate` 标记出错的版本。npm 不允许重新发布同一版本：`navori` 固定了平台包和 legacy 的确切版本，因此其中任何一个出错，都需要发布整套包的下一个版本。

   `packaging/legacy.json` 固定了冻结的 TypeScript CLI（`navori-legacy`），该包会在无二进制的平台上运行它。它在切换之前通过 `dist-assemble.mjs legacy ... --write-pin` 构建，并在第 8 步中最先发布；组装时会校验其 `integrity`。只有在明确决定后才修改它。

Website 页脚通过导入 CLI 的 `package.json` 显示版本（`apps/website/src/components/Footer.astro`）；`deploy-website.yml` 的 `paths` 过滤器也会监视该文件，所以第 2 步的版本更新会触发网站重新部署。**如果网站显示旧版本，首先检查这个过滤器**：在 0.8.4 之前，它没有包含 CLI manifest，导致网站落后两个版本；npm 已发布 0.8.4 时，网站仍显示 `v0.8.2`。

## 致谢与灵感来源

Navori 并非凭空诞生。以下项目为它提供了灵感；功劳归于各项目的创建者：

| 项目 | 借鉴之处 |
|---|---|
| [gentle-ai](https://github.com/Gentleman-Programming/gentle-ai) | 最接近 Navori 的项目：支持 SDD、持久化记忆，并根据任务复杂度进行自然路由的生态配置器。 |
| [gstack](https://github.com/garrytan/gstack) | 按角色串联、彼此协作的 skills；按主机自动检测并使用独立配置；跨模型审查。 |
| [harness-sdd](https://github.com/betta-tech/harness-sdd) | EARS 表示法、强制的需求↔测试可追溯性，以及作为 spec 状态机的文件系统。 |
| [ejemplo-harness-subagentes](https://github.com/betta-tech/ejemplo-harness-subagentes) | Leader/Implementer/Reviewer 模式和避免信息失真的原则：状态存入磁盘，聊天中只传引用。 |
| [superpowers](https://github.com/obra/superpowers) | 子代理驱动开发：每项任务使用全新 agent，spec 面向“热情的初级开发者”。 |
| [ponytail](https://github.com/DietrichGebert/ponytail) | 避免过度设计的决策阶梯——“解决方案可以粗略，阅读绝不能马虎”。 |
| [codegraph](https://github.com/colbymchenry/codegraph) | 通过预索引图谱获取精确上下文，避免反复 grep/read。可通过 `navori add codegraph` 选择启用；`init --full` 默认不启用。它是 Navori 的活跃插件，曾于 2026-09-15 短暂移除，并于 2026-09-16 与 `tgrep` 一同重新加入（#838）；详见[记录](./docs/research/tgrep-como-funcionaba.md)。 |
| [graphify](https://github.com/Graphify-Labs/graphify) | 提交到仓库中的确定性知识图谱（代码 + 文档），类似 managed assets。 |
| [caveman](https://github.com/JuliusBrussee/caveman) | 将 token 效率作为通用 skill：简洁表达，同时保持技术准确。 |
| [Goose](https://goose-docs.ai/) | 用于团队和 CI/CD 工作流共享的可移植 YAML recipes。 |
| [Pi](https://pi.dev/) | “原语，而非功能”：按需加载 skills，并在现成工作流之上扩展。 |

→ 各项目的说明及经核实的细节见 [`docs/inspiration.md`](./docs/inspiration.md)。

## 许可证

[MIT](./LICENSE)
