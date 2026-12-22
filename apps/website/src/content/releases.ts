/**
 * Curated release notes for the landing's "What's new" block and the full
 * /versiones (es) and /en/releases (en) pages.
 *
 * One entry per minor, newest first, written for people who use navori — what
 * they gain, not commit subjects. `landing-inventory.test.ts` fails when the
 * CLI's current minor has no entry here, so writing it is part of releasing.
 */

export interface LocalizedText {
  es: string;
  en: string;
  "zh-CN": string;
}

export interface ReleasePatch {
  /** Full version, e.g. "0.10.1". */
  version: string;
  /** ISO date (YYYY-MM-DD) of the patch's tag. */
  date: string;
  note: LocalizedText;
}

export interface ReleaseEntry {
  /** Minor key, e.g. "0.10". Compared numerically, never as a string. */
  minor: string;
  /** ISO date (YYYY-MM-DD) of the minor's first tag (vX.Y.0). */
  date: string;
  headline: LocalizedText;
  /** 3–5 user-facing bullets. */
  bullets: readonly [LocalizedText, LocalizedText, LocalizedText, ...LocalizedText[]];
  patches?: readonly ReleasePatch[];
}

export const RELEASES: readonly ReleaseEntry[] = [
  {
    minor: "0.13",
    patches: [
      {
        version: "0.13.4",
        date: "2026-12-22",
        note: {
          es: "Incluye todo lo de 0.13.3, que no se publicó en npm. Windows nativo en beta (x64 y arm64): requiere Git Bash, Claude Code 2.1.295 o posterior y declarar win32 en project.platforms; la extensión de Pi todavía no funciona ahí. Modelos nuevos: model-advisor avisa con cualquier versión de Fable y ya no falla al iniciar la sesión cuando el directorio temporal de Claude Code está fuera del repo. permissions.allow y permissions.ask en navori.config.json declaran permisos propios que el render conserva; una regla que choca con las de navori detiene el render sin escribir. Autonomía: el consentimiento se pide una vez por versión y por repo, así que cada repo lo pide de nuevo al actualizar; navori autonomy revoke lo retira; el director puede entregar en lotes por área, y knownReds acepta checks sin workflow. navori worktree reclaim quita los worktrees cuyo PR ya se fusionó y archiva antes su estado. navori doctor --fix propone, con confirmación, reescribir un hook de git propio que repite el quality gate. receipt sign y navori merge exigen un gate full en verde, con el comando que declara la rama base. guard-destructive y subagent-no-background dejan de bloquear muchos heredocs que ningún shell ejecuta, y guard-destructive ahora también protege las raíces de unidad de Windows. implementer-no-markdown cubre destinos entre comillas y escrituras indirectas. remove <plugin> deja el mismo árbol que un render nuevo. Con Codex, un config.toml o un models_cache.json ilegible, o un script de plugin editado, ya no detiene render, doctor ni status.",
          en: "Includes everything from 0.13.3, which was not published to npm. Native Windows in beta (x64 and arm64): it needs Git Bash, Claude Code 2.1.295 or later and win32 declared in project.platforms; the Pi extension does not work there yet. New models: model-advisor now advises on every Fable version and no longer fails at session start when Claude Code's temporary directory is outside the repo. permissions.allow and permissions.ask in navori.config.json declare your own permissions and render keeps them; a rule that clashes with navori's stops the render without writing. Autonomy: consent is asked once per version and per repo, so every repo asks again after updating; navori autonomy revoke withdraws it; the director can deliver in batches by area, and knownReds accepts checks without a workflow. navori worktree reclaim removes worktrees whose PR is already merged and archives their state first. navori doctor --fix offers, with confirmation, to rewrite your own git hook when it repeats the quality gate. receipt sign and navori merge require a green full gate, run with the command the base branch declares. guard-destructive and subagent-no-background stop blocking many heredocs that no shell runs, and guard-destructive now also protects Windows drive roots. implementer-no-markdown covers quoted destinations and indirect writes. remove <plugin> leaves the same tree as a fresh render. With Codex, an unreadable config.toml or models_cache.json, or an edited plugin script, no longer stops render, doctor or status.",
          "zh-CN":
            "包含 0.13.3 的全部内容（该版本未发布到 npm）。原生 Windows 支持进入 beta（x64 与 arm64）：需要 Git Bash、Claude Code 2.1.295 或更高版本，并在 project.platforms 中声明 win32；Pi 扩展暂不支持 Windows。新模型：model-advisor 现在会对所有 Fable 版本给出提示，并且当 Claude Code 的临时目录位于仓库之外时，会话启动不再失败。navori.config.json 中的 permissions.allow 和 permissions.ask 用于声明你自己的权限，render 会保留它们；与 navori 规则冲突的条目会让 render 停止且不写入任何内容。自主性：每个仓库在每个版本只需授权一次，因此更新后每个仓库会再次询问；navori autonomy revoke 可撤销授权；director 可以按区域批量交付，knownReds 支持没有 workflow 的检查。navori worktree reclaim 会移除 PR 已合并的 worktree，并先归档其状态。navori doctor --fix 会在确认后改写重复执行质量门的自有 git 钩子。receipt sign 和 navori merge 要求完整质量门为绿色，并使用基础分支声明的命令。guard-destructive 和 subagent-no-background 不再拦截许多没有 shell 会执行的 heredoc；guard-destructive 现在还会保护 Windows 驱动器根目录。implementer-no-markdown 覆盖带引号的目标和间接写入。remove <plugin> 会留下与全新渲染相同的目录树。使用 Codex 时，无法读取的 config.toml 或 models_cache.json，以及被编辑过的插件脚本，不再中止 render、doctor 或 status。",
        },
      },
      {
        version: "0.13.2",
        date: "2026-12-15",
        note: {
          es: "Primera versión sin el CLI TypeScript: todos los comandos corren en el binario nativo y el paquete ya no incluye navori-legacy. En Windows, usa WSL2 o fija navori@0.13.1. scan, adopt, preset init, backup y migrations ya no se detienen en una terminal ni con CI, FORCE_COLOR o TERM=linux; doctor y status aceptan rutas y valores no ASCII. guard-destructive bloquea más formas de escribir en un archivo gestionado (un operador pegado al destino, >&, comillas partidas, tee --, el prefijo $PWD y una sustitución que deja el archivo gestionado como destino de cp, y que una comilla escapada ya no oculte una redirección; la regla de cp/mv lee también bash -c y sh -c) y más formas de rm -rf / y git push --force. render se niega a escribir un archivo gestionado cuyo destino es un enlace o queda fuera del repo. render --all ya no se detiene entero si un repo no se puede planear: ese repo sale como fila de error con su causa y el comando termina con 1. init, scan, refresh, doctor y status aceptan workspaces con ./ o .. y un package.json que no parsea; init y refresh --apply funcionan con LANG distinto de en/es y con rutas no ASCII en el registro, y render --apply sin HOME. remove <plugin> funciona en monorepos con workspaces y limpia los restos de un plugin retirado. doctor --json reporta el plan maestro. plan check ya no exige la sección solution en un workplan de nivel 3 con spec aprobada. pr-publisher-confirm solo deja pasar sin diálogo gh pr create --draft, ready y edit con acompañantes seguros; builtin cd, command cd o declare -x GH_REPO ahora preguntan. implementer-no-markdown decide por el destino de la escritura y deja pasar los comandos que solo mencionan un .md. navori plan classify dice quién aprueba un nivel 2: el coordinador si sale solo por puntaje, el usuario si hay un piso.",
          en: "First release without the TypeScript CLI: every command runs in the native binary and the package no longer ships navori-legacy. On Windows, use WSL2 or pin navori@0.13.1. scan, adopt, preset init, backup and migrations no longer stop on a terminal or under CI, FORCE_COLOR or TERM=linux; doctor and status accept non-ASCII paths and values. guard-destructive blocks more ways to write a managed file (an operator glued to the target, >&, split quotes, tee --, the $PWD prefix and a substitution that leaves the managed file as cp's destination, and an escaped quote no longer hides a redirect; the cp/mv rule also reads bash -c and sh -c) and more forms of rm -rf / and git push --force. render refuses to write a managed file whose destination is a link or resolves outside the repo. render --all no longer stops the whole batch when one repo can't be planned: that repo becomes an error row with its cause and the command exits 1. init, scan, refresh, doctor and status accept workspace patterns with ./ or .. and a package.json that doesn't parse; init and refresh --apply work with a LANG other than en/es and with non-ASCII registry paths, and render --apply works without HOME. remove <plugin> works in monorepos with workspaces and cleans up a retired plugin's leftovers. doctor --json reports the master plan. plan check no longer requires the solution section in a level-3 workplan with an approved spec. pr-publisher-confirm only lets gh pr create --draft, ready and edit through without a dialog when their companions are safe; builtin cd, command cd or declare -x GH_REPO now ask. implementer-no-markdown decides by the write destination and lets through commands that only mention a .md. navori plan classify says who approves a level 2: the coordinator when it comes from the score alone, the user when a floor applies.",
          "zh-CN":
            "首个不含 TypeScript CLI 的版本：所有命令均在原生二进制中运行，包内不再附带 navori-legacy。在 Windows 上请使用 WSL2，或固定使用 navori@0.13.1。scan、adopt、preset init、backup 和 migrations 在终端中或设置了 CI、FORCE_COLOR、TERM=linux 时不再中止；doctor 和 status 支持非 ASCII 的路径和值。guard-destructive 会拦截更多写入受管理文件的方式（紧贴目标的操作符、>&、拆分的引号、tee --、$PWD 前缀，以及让受管理文件成为 cp 目标的命令替换；转义引号不再能隐藏重定向，cp/mv 规则也会读取 bash -c 和 sh -c 的文本），以及更多形式的 rm -rf / 和 git push --force。render 会拒绝写入目标是链接或解析到仓库之外的受管理文件。render --all 不再因某个仓库无法规划而整体中止：该仓库会作为带原因的错误行输出，命令以 1 退出。init、scan、refresh、doctor 和 status 支持带 ./ 或 .. 的 workspace 模式以及无法解析的 package.json；init 和 refresh --apply 在 LANG 不是 en/es、注册表含非 ASCII 路径时也能运行，render --apply 在没有 HOME 时也能运行。remove <plugin> 支持带 workspaces 的 monorepo，并清理已退役插件的残留。doctor --json 会报告主计划。plan check 不再要求已批准 spec 的 3 级 workplan 包含 solution 部分。pr-publisher-confirm 仅在伴随命令安全时才免确认放行 gh pr create --draft、ready 和 edit；builtin cd、command cd 或 declare -x GH_REPO 现在会询问。implementer-no-markdown 依据写入目标判断，只提及 .md 的命令会放行。navori plan classify 会说明 2 级由谁批准：仅因分数达到时由协调者批准，触及硬性底线时由用户批准。",
        },
      },
      {
        version: "0.13.1",
        date: "2026-12-10",
        note: {
          es: "gate fast y full, receipt y las preguntas de sync, remove, backup restore y migrations restore corren en nativo, sin delegar al TS. Autonomía por proyecto: navori merge y director, reglas de vuelo y consentimiento, con autonomy-guard en sombra en Claude Code y Pi. session-start-context responde en unos 7 ms en vez de 76, y guard-destructive evalúa más rápido los comandos largos. Los hooks fallan cerrado ante payloads ilegibles, UTF-8 inválido y Bash 5.2, y escalation-reset pide confirmación siempre. La extensión de Pi resiste salidas truncadas y rutas evasivas, y rechaza despachos en worktrees externos. Un candado de máquina ordena los trabajos pesados entre worktrees. Ciclo más corto: el agente publisher se retira y la sesión principal publica con la skill publish; un cambio de nivel 0 o 1 fuera de áreas críticas va sin subagentes, y un verde completo sirve al implementer, al reviewer y al PR. navori update ya actualiza una instalación global; desde 0.12.x, actualiza con npm i -g navori@latest. Entrega por niveles: autonomy.delivery (commit, pr por defecto, o merge) deja que la sesión principal de Claude Code publique sin preguntar hasta ese nivel; guard-destructive bloquea el push a la rama base y critical-paths-guard frena las ediciones directas en project.criticalPaths. render --all, render --prune y los localSkills de Pi corren en nativo, y sync, remove y doctor ya no delegan al TS según la terminal. Claves opcionales codex.sandboxMode y permissions.denySecretReads. Probado con Pi 1.8.0: el bridge entrega a los hooks la ruta absoluta que Pi escribe. receipt ci espera a otra corrida del mismo commit cuando una se cancela.",
          en: "gate fast and full, receipt and the prompts of sync, remove, backup restore and migrations restore run natively, without delegating to the TS. Per-project autonomy: navori merge and director, flight rules and consent, with autonomy-guard in shadow mode on Claude Code and Pi. session-start-context answers in about 7 ms instead of 76, and guard-destructive evaluates long commands faster. Hooks fail closed on unreadable payloads, invalid UTF-8 and Bash 5.2, and escalation-reset always asks for confirmation. The Pi extension withstands truncated output and evasive paths, and refuses dispatches into external worktrees. A machine-wide lock orders heavy jobs across worktrees. A shorter cycle: the publisher agent is retired and the main session publishes with the publish skill; a level 0 or 1 change outside critical areas runs without subagents, and one full green serves the implementer, the reviewer and the PR. navori update now updates a global install; from 0.12.x, update with npm i -g navori@latest. Tiered delivery: autonomy.delivery (commit, pr by default, or merge) lets the Claude Code main session publish without asking up to that level; guard-destructive blocks pushes to the base branch and critical-paths-guard stops direct edits under project.criticalPaths. render --all, render --prune and Pi localSkills run natively, and sync, remove and doctor no longer delegate to the TS depending on the terminal. New optional keys codex.sandboxMode and permissions.denySecretReads. Tested with Pi 1.8.0: the bridge hands hooks the absolute path Pi writes. receipt ci waits for another run of the same commit when one is cancelled.",
          "zh-CN":
            "gate fast 与 full、receipt，以及 sync、remove、backup restore 和 migrations restore 的交互提问均以原生方式运行，不再委托给 TS。按项目设置的自主性：navori merge 与 director、飞行规则与授权，autonomy-guard 在 Claude Code 与 Pi 中以影子模式运行。session-start-context 的响应时间约 7 ms（原为 76 ms），guard-destructive 评估长命令更快。钩子在遇到无法读取的 payload、无效 UTF-8 和 Bash 5.2 时会以失败关闭处理，escalation-reset 始终要求确认。Pi 扩展可抵御截断的输出和规避性路径，并拒绝向外部 worktree 派发任务。机器级锁会在多个 worktree 之间排队执行重型任务。流程更短：publisher 智能体已退役，由主会话按 publish skill 发布；关键区域之外的 0 级或 1 级改动无需 subagent，一次完整的绿色质量门即可同时用于 implementer、reviewer 和 PR。navori update 现在可以更新全局安装；从 0.12.x 升级时，请使用 npm i -g navori@latest。分级交付：autonomy.delivery（commit、默认的 pr 或 merge）让 Claude Code 主会话在该级别内无需询问即可发布；guard-destructive 会阻止推送到基础分支，critical-paths-guard 会拦截对 project.criticalPaths 的直接编辑。render --all、render --prune 以及 Pi 的 localSkills 均以原生方式运行，sync、remove 和 doctor 不再因终端类型而委托给 TS。新增可选键 codex.sandboxMode 与 permissions.denySecretReads。已在 Pi 1.8.0 上测试：桥接层会把 Pi 实际写入的绝对路径传给钩子。当某次运行被取消时，receipt ci 会等待同一提交的另一次运行。",
        },
      },
    ],
    date: "2026-11-26",
    headline: {
      es: "navori es un binario nativo",
      en: "navori is a native binary",
      "zh-CN": "navori 现为原生二进制程序",
    },
    bullets: [
      {
        es: "La CLI es un binario Rust para macOS (arm64 y x64) y Linux (arm64 y x64, estático con musl), con los mismos comandos y la misma salida que el TS. En otras plataformas, el paquete instala el último TS publicado, verificado con su integrity.",
        en: "The CLI is a Rust binary for macOS (arm64 and x64) and Linux (arm64 and x64, statically linked with musl), with the same commands and the same output as the TS one. On other platforms the package installs the last published TS, verified against its integrity.",
        "zh-CN":
          "CLI 现为 Rust 二进制程序，支持 macOS（arm64 与 x64）和 Linux（arm64 与 x64，使用 musl 静态链接），命令与输出与 TS 版本一致。其他平台会安装最后发布的 TS 版本，并校验其 integrity。",
      },
      {
        es: "Los hooks de Claude Code y Pi corren nativos, con los mismos veredictos que los scripts de shell, comprobados con replay y la medición en sombra.",
        en: "Claude Code and Pi hooks run natively, with the same verdicts as the shell scripts, checked by replay and shadow-run measurement.",
        "zh-CN":
          "Claude Code 与 Pi 的钩子以原生方式运行，裁决与 shell 脚本一致，已通过回放和影子运行测量验证。",
      },
      {
        es: "Algunos comandos siguen en el TS congelado, que viaja dentro del paquete: master, codex, workspace, ticket, registry, la mayor parte de audit y, hasta que se porten en 0.13.x, init, add, update, refresh, configure, gate y receipt. No necesitas instalar nada aparte.",
        en: "Some commands stay on the frozen TS, which ships inside the package: master, codex, workspace, ticket, registry, most of audit and, until they are ported in 0.13.x, init, add, update, refresh, configure, gate and receipt. There is nothing else to install.",
        "zh-CN":
          "部分命令仍由冻结的 TS 版本处理，它随包一起发布：master、codex、workspace、ticket、registry、audit 的大部分功能，以及在 0.13.x 中移植完成之前的 init、add、update、refresh、configure、gate 和 receipt。无需另行安装。",
      },
      {
        es: "claudePlugins en navori.config.json declara los plugins de Claude Code y el render escribe enabledPlugins en .claude/settings.json (#1747).",
        en: "claudePlugins in navori.config.json declares Claude Code plugins, and render writes enabledPlugins into .claude/settings.json (#1747).",
        "zh-CN":
          "navori.config.json 中的 claudePlugins 用于声明 Claude Code 插件，render 会将 enabledPlugins 写入 .claude/settings.json（#1747）。",
      },
      {
        es: "render, sync y remove se niegan a escribir si un archivo gestionado tiene marcadores de conflicto de git y nombran los archivos; --force no lo evita (#1660).",
        en: "render, sync and remove refuse to write when a managed file has git conflict markers and name the files; --force does not bypass it (#1660).",
        "zh-CN":
          "当受管理的文件含有 git 冲突标记时，render、sync 和 remove 会拒绝写入并列出这些文件；--force 也无法绕过（#1660）。",
      },
    ],
  },
  {
    minor: "0.12",
    patches: [
      {
        version: "0.12.1",
        date: "2026-10-14",
        note: {
          es: "Corrige clasificación, evidencia y escalamiento de planes; incorpora mejoras del master plan y controles de aprobación y perfiles de Codex. La integración de Codex continúa en validación.",
          en: "Fixes plan classification, evidence and escalation; adds master plan improvements and Codex approval and profile controls. Codex integration remains under validation.",
          "zh-CN":
            "修复计划分类、证据和升级流程，改善主计划，并新增 Codex 批准与配置控制。Codex 集成仍在验证中。",
        },
      },
      {
        version: "0.12.2",
        date: "2026-10-19",
        note: {
          es: "Un ciclo de desarrollo más rápido: el gate reutiliza resultados por identidad de contenido y corre el gate del repo destino, con suite de pruebas más veloz y hooks más ligeros. El scribe puede correr en paralelo (opt-in), el despacho de Codex se aísla por sesión y doctor avisa cuando el CLAUDE.md global excede su tope de contexto o usa rutas de workspace obsoletas. Además corrige el tope de progress, el cierre de specs sobre el límite, los diagnósticos del plan-gate de Pi, el shebang del CLI y la base real del PR en el reviewer.",
          en: "A faster dev cycle: the gate reuses results by content identity and runs the destination repo's gate, with a faster test suite and lighter hooks. The scribe can run in parallel (opt-in), Codex dispatch is isolated per session, and doctor warns when the global CLAUDE.md exceeds its context cap or points to obsolete workspace paths. Also fixes the progress cap, completing specs over the limit, Pi plan-gate diagnostics, the CLI shebang and the reviewer's real PR base.",
          "zh-CN":
            "开发循环更快：门禁按内容标识复用结果并运行目标仓库的门禁，测试套件更快、钩子更轻。scribe 可并行运行（需主动启用），Codex 调度按会话隔离，当全局 CLAUDE.md 超出上下文上限或使用过时的工作区路径时，doctor 会发出警告。同时修复了进度上限、超限规格的完成、Pi 计划门禁诊断、CLI shebang 以及 reviewer 的真实 PR 基线。",
        },
      },
      {
        version: "0.12.3",
        date: "2026-10-22",
        note: {
          es: "Auditoría de Pi con identidad de padre e invocación, fallas de hijos observables y cierre en el writer privado; Pi 1.4.0 es ahora el mínimo para lanzar subagentes y se corrigen las banderas y diagnósticos de los hijos. Los planes rechazan evidencia ausente o vencida, validan el `expected` de cada criterio y conservan la solicitud original para la revisión. La auditoría reconoce los registros api-request de las transcripciones de Claude Code 2.1.310 y la guarda 6d ya maneja acentos y comandos multilínea. La comparación de engines trae evidencia de publicación y un driver en vivo (spec 0053), y los benchmarks quedan ligados a su procedencia. Dependencias y toolchain al día (CI en Node 24, bun 1.4.4, astro 7, citty 0.2, clack 1.x). Incluye correcciones de perfiles nativos de Codex, protección anti-retroceso y diagnósticos de doctor, y rediseña la landing para mostrar las capacidades del harness.",
          en: "Pi audit correlates parent and invocation identities, preserves child failures and records closure through the private writer; Pi 1.4.0 is now the minimum to launch subagents, and child flags and diagnostics are fixed. Plans reject missing or stale evidence, validate each criterion's `expected` and preserve the original request for review. Audit recognizes the api-request records in Claude Code 2.1.310 transcripts and guard 6d now handles accents and multiline commands. Engine comparison ships publication evidence and a live driver (spec 0053), and benchmark reports are tied to their provenance. Dependencies and toolchain are up to date (CI on Node 24, bun 1.4.4, astro 7, citty 0.2, clack 1.x). Includes fixes to native Codex profiles, anti-rollback protection and doctor diagnostics, and redesigns the landing to demonstrate harness capabilities.",
          "zh-CN":
            "Pi 审计关联父会话与调用标识，保留子进程失败，并通过私有写入器记录关闭；Pi 1.4.0 现为启动子代理的最低版本，并修复子进程参数与诊断。计划检查拒绝缺失或过期的证据，校验每条标准的 `expected`，并保留原始请求供审查。审计可识别 Claude Code 2.1.310 转录中的 api-request 记录，守卫 6d 现已正确处理重音字符与多行命令。引擎对比附带发布证据与实时驱动（spec 0053），基准报告与其来源绑定。依赖与工具链全面更新（CI 使用 Node 24、bun 1.4.4、astro 7、citty 0.2、clack 1.x）。同时修复 Codex 原生配置、防回滚保护及 doctor 诊断，首页重新设计以展示 harness 能力。",
        },
      },
      {
        version: "0.12.4",
        date: "2026-11-09",
        note: {
          es: "El render retira, con backup, las unidades prístinas que tus flags apagan, y al quitar un motor solo borra sus bloques gestionados: el archivo con texto tuyo se conserva. Un guard nuevo bloquea las peticiones a hosts externos que llevan tus identificadores (git user.email y NAVORI_PERSONAL_IDS). En Pi, el reviewer tiene 30 minutos, models.piMap fija el modelo por tier y el despacho valida gate, handoff y evidencia en el worktree dueño de la feature; falla cerrado si la raíz y un worktree tienen estado de la misma feature. Reinicia Pi después de actualizar. La clave harness.sessionState permite prescindir de progress/. El reviewer sella su evidencia en cada ronda y el hito que cierra una spec exige el gate completo, y la auditoría registra el fail-open de la búsqueda. Se retira navori bench y Codex queda congelado como opt-in.",
          en: "Render removes, after a backup, the pristine units your flags turn off, and removing an engine only deletes its managed blocks: a file with your own text is kept. A new guard blocks requests to external hosts that carry your identifiers (git user.email and NAVORI_PERSONAL_IDS). On Pi, the reviewer gets 30 minutes, models.piMap sets the model per tier, and dispatch validates gate, handoff and evidence in the worktree that owns the feature; it fails closed when the root and a worktree both hold state for the same feature. Restart Pi after updating. The harness.sessionState key lets a repo do without progress/. The reviewer seals its evidence every round, a spec's closing milestone always runs the full gate, and audit records the search fail-open. navori bench is retired and Codex is frozen as opt-in.",
          "zh-CN":
            "render 会先备份，再移除被 flag 关闭的未修改单元；移除引擎时只删除其托管块，含有你自己文字的文件会保留。新增守卫会拦截携带你身份标识（git user.email 与 NAVORI_PERSONAL_IDS）发往外部主机的请求。在 Pi 中，reviewer 时限为 30 分钟，models.piMap 按层级设定模型，调度会在拥有该功能的 worktree 中校验门禁、交接和证据；若根目录与 worktree 同时持有同一功能的状态，则直接拒绝。更新后请重启 Pi。harness.sessionState 键可让仓库不再使用 progress/。reviewer 每轮都会封存证据，规格的收尾里程碑始终运行完整门禁，审计会记录搜索的 fail-open。navori bench 已移除，Codex 冻结为可选引擎。",
        },
      },
      {
        version: "0.12.5",
        date: "2026-11-09",
        note: {
          es: "Plan maestro v2: el estado de cada slice sale de marcas en git (trailer Slice: S<n>), navori master init crea specs/_plan/PLAN.md, status y check --incoming leen el plan y limitan el trabajo en curso, accept y reject registran tu veredicto por lote en la rama navori/acceptance, y migrate pasa una etapa v1 al plan v2 sin renumerar; la v1 queda en solo lectura. AGENTS.md lleva solo la doctrina compartida: lo exclusivo de Claude pasa a un apéndice y, en Pi, la doctrina del orquestador llega solo al hilo principal, unos 2.3k tokens menos por cada hijo. Un criterio cumplido que vuelves a correr registra evidencia nueva, y el rechazo de plan update nombra la causa. CI del repo en Node 26; el CLI sigue pidiendo Node 22.12 o superior.",
          en: "Master plan v2: each slice's state comes from git markers (the Slice: S<n> trailer), navori master init creates specs/_plan/PLAN.md, status and check --incoming read the plan and cap work in progress, accept and reject record your verdict per batch on the navori/acceptance branch, and migrate moves a v1 stage into the v2 plan without renumbering; v1 becomes read-only. AGENTS.md carries only the shared doctrine: Claude-only content moves to an appendix and, on Pi, the orchestrator doctrine reaches only the main thread, about 2.3k fewer tokens per child. Re-running a met criterion records fresh evidence, and a plan update rejection names its cause. The repo's CI runs on Node 26; the CLI still requires Node 22.12 or later.",
          "zh-CN":
            "主计划 v2：每个 slice 的状态来自 git 标记（Slice: S<n> trailer），navori master init 创建 specs/_plan/PLAN.md，status 与 check --incoming 读取计划并限制进行中的工作，accept 与 reject 将你的批量裁决记录在 navori/acceptance 分支，migrate 将 v1 阶段迁入 v2 计划且不重新编号；v1 变为只读。AGENTS.md 只包含共享规范：Claude 专属内容移至附录；在 Pi 中，编排者规范只发送给主线程，每个子进程约少 2.3k token。重新运行已达成的标准会记录新的证据，plan update 拒绝时会指明原因。仓库 CI 使用 Node 26；CLI 仍要求 Node 22.12 或更高版本。",
        },
      },
    ],
    date: "2026-10-12",
    headline: {
      es: "Pi de primera clase, un gate más barato y retiros con migración",
      en: "First-class Pi, a cheaper gate and retirements with a migration path",
      "zh-CN": "Pi 成为一等引擎，更省成本的关卡，以及明确的迁移路径",
    },
    bullets: [
      {
        es: "Pi es un engine de primera clase y ya se ofrece en el wizard de init y en configure engines. Llega con paridad de guardas y hooks con Claude Code, y las acciones sensibles piden una aprobación escrita (yes, run it). Requiere Pi >= 1.1.0.",
        en: "Pi is a first-class engine and is now offered in the init wizard and in configure engines. It reaches guard and hook parity with Claude Code, and sensitive actions ask for a typed approval (yes, run it). Requires Pi >= 1.1.0.",
        "zh-CN":
          "Pi 已加入 init 向导和 configure engines，与 Claude Code 的安全守卫和钩子达到同等能力；敏感动作需输入 yes, run it 批准。要求 Pi >= 1.1.0。",
      },
      {
        es: "Nuevo navori gate <fast|full>: salida compacta con el veredicto en la primera línea y el log completo en .navori/state/gate/. Además, un gate scoped (qualityGate.scoped) que corre solo lo que tocó el diff, y un hook nativo del gate (qualityGate.nativeHooks) que evita correrlo dos veces.",
        en: "New navori gate <fast|full>: compact output with the verdict on the first line and the full log under .navori/state/gate/. Plus a scoped gate (qualityGate.scoped) that runs only what the diff touched, and a native gate hook (qualityGate.nativeHooks) that avoids running it twice.",
        "zh-CN":
          "新增 navori gate <fast|full>，首行给出简要结论，完整日志保存在 .navori/state/gate/。qualityGate.scoped 只检查差异涉及内容，qualityGate.nativeHooks 避免重复执行。",
      },
      {
        es: "navori update consulta npm, instala la última versión de la CLI tras tu confirmación y luego corre navori refresh, que es el update de antes (re-sincroniza el harness). Sin alias: si tus scripts usaban navori update para refrescar el harness, cámbialos a navori refresh.",
        en: "navori update checks npm, installs the latest CLI after your confirmation and then runs navori refresh, which is the old update (it re-syncs the harness). There is no alias: if your scripts used navori update to refresh the harness, switch them to navori refresh.",
        "zh-CN":
          "navori update 查询 npm，经确认安装最新 CLI，再运行原 update 所做的 navori refresh。没有兼容别名；脚本若以前用 update 刷新 harness，应改用 refresh。",
      },
      {
        es: "Retiros incompatibles: el comando navori global y el colector launchd ya no existen, doctor --json deja de emitir globalScope, y los plugins jscpd y semgrep salen del producto. Migra con navori render --apply, que poda sus assets si son de navori, y navori doctor, que reporta lo que quede.",
        en: "Breaking retirements: the navori global command and the launchd collector are gone, doctor --json no longer emits globalScope, and the jscpd and semgrep plugins leave the product. Migrate with navori render --apply, which prunes their assets when they are navori's own, and navori doctor, which reports any leftovers.",
        "zh-CN":
          "破坏性移除：navori global、launchd 收集器、doctor --json 的 globalScope 以及 jscpd、semgrep 插件。运行 navori render --apply 清理属于 navori 的资源，再用 doctor 检查遗留内容。",
      },
      {
        es: "Node >= 22.12 es el mínimo. progress/current.md tiene tope (el hook bloquea commits de agente que lo hagan crecer y doctor avisa) y harnessVersion funciona como piso anti-retroceso.",
        en: "Node >= 22.12 is the minimum. progress/current.md is now capped (the hook blocks agent commits that grow it and doctor warns) and harnessVersion works as an anti-rollback floor.",
        "zh-CN":
          "最低 Node >= 22.12。progress/current.md 新增容量上限，钩子阻止智能体提交使其超限，doctor 给出警告；harnessVersion 作为防回滚下限。",
      },
    ],
  },
  {
    minor: "0.11",
    date: "2026-09-29",
    headline: {
      es: "Estado del harness por checkout y un master plan guiado",
      en: "Per-checkout harness state and a guided master plan",
      "zh-CN": "每个 checkout 独立保存状态，并提供引导式主计划",
    },
    bullets: [
      {
        es: "El estado efímero del harness vive por checkout y sin atarse a un engine, en .navori/state/handoffs/. plan gate, plan check y receipt check buscan ahí los workplans y recibos, con el .claude/progress/ anterior como lectura de respaldo. Es una migración que conviene notar.",
        en: "Ephemeral harness state now lives per checkout and engine-neutral under .navori/state/handoffs/. plan gate, plan check and receipt check look there for workplans and receipts, with the old .claude/progress/ as a read fallback. It is a migration worth noticing.",
        "zh-CN":
          "临时状态按 checkout 存于引擎无关的 .navori/state/handoffs/。plan gate、plan check、receipt check 从此读取计划与收据，旧 .claude/progress/ 仅作为读取后备。需要关注这一迁移。",
      },
      {
        es: "Codex avanza hacia la paridad operativa, aunque todavía parcial: permisos por defecto, salida de hooks validada, permisos de revisión cruzada y un plan-gate que aconseja en Codex.",
        en: "Codex moves toward operational parity, though still partial: default permissions, validated hook output, cross-review permissions and an advisory plan-gate on Codex.",
        "zh-CN":
          "Codex 向操作能力对等推进，但仍部分完成：默认权限、已校验钩子输出、交叉审查权限及建议式 plan-gate。",
      },
      {
        es: "Nueva skill master-plan: guía un plan maestro por etapas para trabajo grande, con una spec propia.",
        en: "New master-plan skill: it guides a staged master plan for large work, backed by its own spec.",
        "zh-CN": "新增 master-plan 技能，通过独立规格引导大型工作分阶段执行。",
      },
      {
        es: "Nuevas skills de librerías: amqplib para RabbitMQ, los patrones de Mantine en cualquier repo con @mantine/core, y fastapi y pytest para repos Python, con detección de dependencias de desarrollo de Python.",
        en: "New library skills: amqplib for RabbitMQ, Mantine patterns for any repo with @mantine/core, and fastapi and pytest for Python repos, with Python dev-dependency detection.",
        "zh-CN":
          "新增 RabbitMQ 的 amqplib、适用于含 @mantine/core 仓库的 Mantine 模式，以及 Python 的 fastapi、pytest 技能，并检测 Python 开发依赖。",
      },
      {
        es: "Los gates de pre-commit, semgrep y jscpd ya no corren el gate del repo ancla sobre commits que caen en otro repositorio, e init infiere el workspace cuando uno ya registra el repo. Además, jscpd bloquea solo clones nuevos y hay arreglos en check-links, recibos, activación de tailwind-v4, variables extra de plugins y la convivencia en init.",
        en: "The pre-commit, semgrep and jscpd gates no longer run the anchor repo's gate on commits that land in another repository, and init infers the workspace when one already registers the repo. Also, jscpd blocks only new clones, with fixes to check-links, receipts, tailwind-v4 activation, plugin extra variables and init coexistence.",
        "zh-CN":
          "pre-commit、semgrep、jscpd 不再对其他仓库的提交运行锚点仓库关卡；init 可推断已注册工作区。jscpd 仅阻止新增重复，并修复链接检查、收据、tailwind-v4 激活、插件额外变量与 init 共存。",
      },
    ],
    patches: [
      {
        version: "0.11.1",
        date: "2026-10-02",
        note: {
          es: "Claude first: el harness deja de emitir lo que Claude Code ya trae de forma nativa, navori audit mide rangos y compara instantáneas, y llegan un guard de ruteo de búsqueda, confirmación cuando un gate no puede dar veredicto, soporte para Pi y un aviso diario de versión nueva.",
          en: "Claude first: the harness stops emitting what Claude Code already ships natively, navori audit measures ranges and compares snapshots, and there is a search-routing guard, confirmation when a gate cannot reach a verdict, Pi support and a daily new-version notice.",
          "zh-CN":
            "Claude 优先：不再生成 Claude Code 原生已有的内容；audit 支持区间和快照比较；新增搜索路由守卫、无法判定关卡时确认、Pi 支持和每日版本通知。",
        },
      },
      {
        version: "0.11.2",
        date: "2026-10-03",
        note: {
          es: "Paridad de Codex (spec 0041), verificada en vivo en Codex 0.160.0 con una tabla de garantías: role-guard y guard de spawn, plan-gate con archivo de despacho para multi-agente V2, confirmaciones por deny en publicación y general-purpose, master-plan y context-intake, guard de tgrep y consejo ante fallos repetidos de Bash. Los modelos de Codex se resuelven solos por familia desde el catálogo local (sol, luna, astra) y doctor revisa la confianza de Codex por worktree y avisa de un navori global desactualizado. Arreglos de render: navori:if en los agentes de Codex y poda de huérfanos.",
          en: "Codex parity (spec 0041), verified live on Codex 0.160.0 with a guarantee table: role-guard and spawn guard, plan-gate with a dispatch file for multi-agent V2, publication and general-purpose confirmations by deny, master-plan and context-intake, a tgrep guard and advice on repeated Bash failures. Codex models resolve automatically by family from the local catalog (sol, luna, astra), and doctor checks Codex trust per worktree and warns about a stale global navori. Render fixes: navori:if in Codex agents and orphan pruning.",
          "zh-CN":
            "Codex 对等能力（spec 0041）在 0.160.0 实测并给出保证表：角色与派发守卫、multi-agent V2 dispatch 文件、发布及 general-purpose 的拒绝式确认、master-plan/context-intake、tgrep 守卫和 Bash 重复失败建议。按本地目录 sol/luna/astra 自动解析模型；doctor 检查 worktree 信任和旧全局 navori；修复 navori:if 与孤立输出清理。",
        },
      },
      {
        version: "0.11.3",
        date: "2026-10-07",
        note: {
          es: "Entregas funcionales para specs: spec classify y spec check, sdd.deliveries con entregas, milestones y tareas, un gate completo por PR y un master-plan que reparte sus partes con las mismas reglas. sync reemplaza archivo por archivo (también los que no tienen marcadores), con --accept-new-files y diff para conservar o aceptar; monorepo.workspaceHarness suma el modo root. navori tools avisa de versiones nuevas de herramientas externas y doctor advierte de versiones con problema conocido (engram < 3.0.0). navori audit une resultados de revisión y recibo, mide disponibilidad, compara cohortes y calcula eficiencia por tarea. Hooks más seguros: el guard bloquea descartes de árbol completo con trabajo sin commitear, el publisher no reescribe historia, plan-gate pide confirmación y los bloqueos dicen qué hacer. Codex recibe un AGENTS.md más delgado y un guard de escrituras de engram, y ya no degrada el modelo renderizado.",
          en: "Functional deliveries for specs: spec classify and spec check, sdd.deliveries with deliveries, milestones and tasks, one full gate per PR and a master-plan that splits its parts with the same rules. sync replaces file by file (including markerless files), with --accept-new-files and a diff to keep or accept; monorepo.workspaceHarness gains the root mode. navori tools notices new releases of external tools and doctor warns about known-bad versions (engram < 3.0.0). navori audit joins review and receipt outcomes, measures availability, compares cohorts and computes per-task efficiency. Safer hooks: the guard blocks whole-tree discards with uncommitted work, the publisher cannot rewrite history, plan-gate asks for confirmation and blocks say what to do. Codex gets a thinner AGENTS.md and an engram write guard, and no longer downgrades the rendered model.",
          "zh-CN":
            "规格支持功能交付：spec classify/check、sdd.deliveries、交付/里程碑/任务、每 PR 一次 full，master-plan 同规则拆分。sync 可逐文件处理无标记文件，--accept-new-files 配合差异保留/接受；workspaceHarness 增加 root。tools 提示外部工具更新，doctor 警告 engram < 3.0.0。audit 关联 review/receipt，衡量可用性、分组与任务效率。钩子阻止丢弃未提交整树，publisher 不改写历史，plan-gate 要求确认并给出恢复步骤。Codex 的 AGENTS.md 更小，新增 engram 写入守卫，不再降低渲染模型。",
        },
      },
    ],
  },
  {
    minor: "0.10",
    date: "2026-09-23",
    headline: {
      es: "Planificación por niveles y un harness más difícil de romper",
      en: "Tiered planning and a harder-to-break harness",
      "zh-CN": "分级计划与更可靠的 harness",
    },
    bullets: [
      {
        es: "Los cambios se planifican por niveles: un clasificador decide cuánta planeación necesita cada tarea antes de despachar trabajo.",
        en: "Work is planned in tiers: a classifier decides how much planning each task needs before any work is dispatched.",
        "zh-CN": "派发前由分类器决定任务所需计划级别。",
      },
      {
        es: "El agente scribe puede quedarse con todo el Markdown del repo, para que los demás agentes no lo toquen.",
        en: "The scribe agent can own all of the repo's Markdown, so other agents leave it alone.",
        "zh-CN": "scribe 可独占仓库 Markdown，其他智能体不再修改。",
      },
      {
        es: "Se elimina toda atribución de IA en commits, PRs y código, y la regla aplica también a los comentarios.",
        en: "All AI attribution is removed from commits, PRs and code, and the rule now covers comments too.",
        "zh-CN": "提交、PR、代码和注释均移除 AI 归属信息。",
      },
      {
        es: "doctor verifica que el binario coincida con la versión fijada en el manifest y que el cableado MCP sea coherente.",
        en: "doctor checks that the binary matches the version pinned in the manifest and that MCP wiring is coherent.",
        "zh-CN": "doctor 检查可执行文件是否匹配清单固定版本，以及 MCP 接线一致性。",
      },
      {
        es: "Nuevas skills: Supabase, escribir skills propias, back-offices, y utilidades para rebase y limpieza de worktrees.",
        en: "New skills: Supabase, authoring your own skills, back-office patterns, and helpers for rebases and worktree cleanup.",
        "zh-CN": "新增 Supabase、编写技能、后台系统、rebase 与 worktree 清理技能。",
      },
    ],
    patches: [
      {
        version: "0.10.1",
        date: "2026-09-24",
        note: {
          es: "Nueve skills nuevas de librerías, un guard que también bloquea rutas absolutas a archivos managed, y avisos de binarios de plugins faltantes al iniciar.",
          en: "Nine new library skills, a guard that also blocks absolute paths to managed files, and warnings about missing plugin binaries on init.",
          "zh-CN": "新增九种库技能，守卫也拦截受管理文件的绝对路径，init 提示缺少插件可执行文件。",
        },
      },
    ],
  },
  {
    minor: "0.9",
    date: "2026-09-21",
    headline: {
      es: "Más agentes y cierres más confiables",
      en: "More agents and more dependable closes",
      "zh-CN": "更多智能体，更可靠的闭环",
    },
    bullets: [
      {
        es: "Nuevos agentes: scribe (escribe la documentación) y architect (diseña la solución antes de implementar).",
        en: "New agents: scribe (writes documentation) and architect (designs the solution before implementation).",
        "zh-CN": "新增 scribe 编写文档，architect 在实施前设计方案。",
      },
      {
        es: "Un advisor sugiere el modelo principal que conviene a tu sesión.",
        en: "An advisor suggests which main model fits your session.",
        "zh-CN": "advisor 为会话推荐适合的主模型。",
      },
      {
        es: "El gate detecta enlaces muertos en la documentación y pone techo de palabras a CLAUDE.md y a los bloques managed.",
        en: "The gate catches dead links in documentation and caps the word count of CLAUDE.md and managed blocks.",
        "zh-CN": "关卡检测文档失效链接，限制 CLAUDE.md 与受管理块字数。",
      },
      {
        es: "Nuevas skills secure-by-design y quality-attributes, y el recibo de revisión ahora se firma y verifica con un comando.",
        en: "New secure-by-design and quality-attributes skills, and the review receipt is now signed and checked with one command.",
        "zh-CN": "新增 secure-by-design 与 quality-attributes；一条命令即可签署和验证审查收据。",
      },
      {
        es: "Un quality gate que muere por timeout ya no se reporta como verde.",
        en: "A quality gate killed by a timeout is no longer reported as green.",
        "zh-CN": "因超时终止的质量关卡不再被报告为通过。",
      },
    ],
  },
  {
    minor: "0.8",
    date: "2026-09-09",
    headline: {
      es: "Búsqueda indexada con tgrep",
      en: "Indexed search with tgrep",
      "zh-CN": "使用 tgrep 索引搜索",
    },
    bullets: [
      {
        es: "Nuevo plugin tgrep: búsqueda de texto indexada, con su doctrina de uso ya integrada al harness.",
        en: "New tgrep plugin: indexed text search, with its usage doctrine built into the harness.",
        "zh-CN": "新增 tgrep 插件，将索引文本搜索及使用规则整合到 harness。",
      },
      {
        es: "codegraph arranca cargado desde el inicio de la sesión en vez de diferido.",
        en: "codegraph now starts loaded with the session instead of deferred.",
        "zh-CN": "codegraph 在会话启动时加载，不再延迟。",
      },
      {
        es: "navori audit --arm activa el modo audit en la sesión que ya está corriendo, sin depender del modelo.",
        en: "navori audit --arm turns on audit mode in the session already running, without relying on the model.",
        "zh-CN": "navori audit --arm 可在正在运行的会话启用审计，不依赖模型执行。",
      },
      {
        es: "Las métricas de audit miden mejor: la versión que corrió, el costo real de los hooks y los round-trips por tramo.",
        en: "Audit metrics measure better: the version that ran, the real cost of hooks and round-trips per stretch.",
        "zh-CN": "审计更准确记录实际版本、钩子成本与各段往返次数。",
      },
      {
        es: "El cierre de un ciclo deja el repo en la base sincronizada.",
        en: "Closing a cycle leaves the repo parked on the synced base.",
        "zh-CN": "循环结束后将仓库停在已同步的基础分支。",
      },
    ],
  },
  {
    minor: "0.7",
    date: "2026-09-02",
    headline: {
      es: "Más modos de permiso, harness ajenos y capa global",
      en: "More permission modes, foreign harnesses and the global layer",
      "zh-CN": "更多权限模式、外部 harness 与全局层",
    },
    bullets: [
      {
        es: "navori audit atribuye mejor: los hooks ya no se cargan a agentes que no los ejecutaron y muestra un histograma por modo de permiso.",
        en: "navori audit attributes more accurately: hooks are no longer charged to agents that didn't run them, and it shows a histogram per permission mode.",
        "zh-CN": "audit 改进归因，不把钩子成本计入未执行它的智能体，并按权限模式显示直方图。",
      },
      {
        es: "El harness reconoce los seis modos de permiso de Claude Code y doctor avisa cuando el tuyo no está soportado.",
        en: "The harness recognizes all six Claude Code permission modes, and doctor warns when yours isn't supported.",
        "zh-CN": "识别 Claude Code 的六种权限模式；doctor 对不支持的模式警告。",
      },
      {
        es: "doctor detecta harness ajenos que chocan con el tuyo y ofrece adoptarlos.",
        en: "doctor detects foreign harnesses that clash with yours and offers to adopt them.",
        "zh-CN": "doctor 识别冲突的外部 harness，并建议采用。",
      },
      {
        es: "Los agentes y skills pueden vivir en el scope global de tu máquina, y global uninstall retira solo lo que navori escribió.",
        en: "Agents and skills can live in your machine's global scope, and global uninstall removes only what navori wrote.",
        "zh-CN": "智能体与技能可放在机器全局作用域，global uninstall 仅移除 navori 写入内容。",
      },
      {
        es: "Un contexto always-on más ligero y skills al día con Keystone 8, Prisma 7 y Zod 4.",
        en: "A lighter always-on context and skills updated for Keystone 8, Prisma 7 and Zod 4.",
        "zh-CN": "常驻上下文更轻，技能更新到 Keystone 8、Prisma 7、Zod 4。",
      },
    ],
  },
  {
    minor: "0.6",
    date: "2026-08-20",
    headline: {
      es: "Diseño de solución y ticket triage",
      en: "Solution design and ticket triage",
      "zh-CN": "方案设计与工单分诊",
    },
    bullets: [
      {
        es: "Una capa de diseño de solución revisa el enfoque con un segundo análisis en contexto fresco antes de implementar.",
        en: "A solution-design layer reviews the approach with a second pass in a fresh context before implementation.",
        "zh-CN": "实施前以新上下文进行第二次设计审视。",
      },
      {
        es: "Al recibir un ticket, el harness separa el problema de la solución propuesta y verifica el tamaño real del cambio.",
        en: "When a ticket arrives, the harness separates the problem from the proposed solution and verifies the real size of the change.",
        "zh-CN": "接收工单时区分问题与建议方案，并验证真实变更规模。",
      },
      {
        es: "render y doctor administran el .gitignore del harness y revisan la higiene de git.",
        en: "render and doctor manage the harness .gitignore and check git hygiene.",
        "zh-CN": "render 和 doctor 管理 harness .gitignore，检查 git 卫生。",
      },
      {
        es: "Nuevo navori audit y modo audit por sesión, para ver qué hizo el harness en tus sesiones.",
        en: "New navori audit and per-session audit mode, to see what the harness did in your sessions.",
        "zh-CN": "新增 navori audit 和逐会话审计，了解 harness 实际行为。",
      },
      {
        es: "Nueva skill babysit-prs y cinco reglas más en el checklist de revisión.",
        en: "New babysit-prs skill and five more rules in the review checklist.",
        "zh-CN": "新增 babysit-prs 技能，审查清单增加五条规则。",
      },
      {
        es: "Las skills de librerías se detectan también por archivos del proyecto, no solo por dependencias.",
        en: "Library skills are also detected from project files, not only dependencies.",
        "zh-CN": "库技能也可通过项目文件检测，不只看依赖。",
      },
    ],
    patches: [
      {
        version: "0.6.5",
        date: "2026-08-28",
        note: {
          es: "navori audit se rediseña: una ficha por agente, el harness registra su propia ejecución y la activación ya no falla en silencio.",
          en: "navori audit is redesigned: a per-agent card, the harness records its own execution, and activation no longer fails silently.",
          "zh-CN": "audit 重构为逐智能体卡片，由 harness 记录自身执行，激活不再静默失败。",
        },
      },
    ],
  },
  {
    minor: "0.5",
    date: "2026-07-31",
    headline: {
      es: "Endurecimiento de seguridad y mejor doctor",
      en: "Security hardening and a better doctor",
      "zh-CN": "强化安全，改进 doctor",
    },
    bullets: [
      {
        es: "Se cierran varias vías de ataque: inyección de comandos en hooks generados, path traversal en workspaces y forja de marcadores.",
        en: "Several attack paths are closed: command injection in generated hooks, workspace path traversal and marker forgery.",
        "zh-CN": "关闭生成钩子的命令注入、工作区路径遍历、标记伪造等攻击路径。",
      },
      {
        es: "Nuevo harness global: una base por máquina en ~/.claude.",
        en: "New global harness: a per-machine base in ~/.claude.",
        "zh-CN": "新增全局 harness，在 ~/.claude 为每台机器设置基线。",
      },
      {
        es: "Nuevo dominio: una base de conocimiento del workspace que los agentes consultan.",
        en: "New domain knowledge base for the workspace that agents can consult.",
        "zh-CN": "新增工作区领域知识库，供智能体查询。",
      },
      {
        es: "doctor revisa más: codegraph, drift de hooks, engines y workspaces.",
        en: "doctor checks more: codegraph, hook drift, engines and workspaces.",
        "zh-CN": "doctor 扩展检查 codegraph、钩子漂移、引擎和工作区。",
      },
      {
        es: "Nuevos hooks de ciclo de vida (Stop, SubagentStop, PreCompact) y navori se hospeda a sí mismo con su propio harness.",
        en: "New lifecycle hooks (Stop, SubagentStop, PreCompact), and navori now runs on its own harness.",
        "zh-CN": "新增 Stop、SubagentStop、PreCompact 生命周期钩子，navori 开始使用自身 harness。",
      },
    ],
  },
  {
    minor: "0.4",
    date: "2026-07-29",
    headline: {
      es: "Contexto quirúrgico con codegraph",
      en: "Surgical context with codegraph",
      "zh-CN": "通过 codegraph 获取精确上下文",
    },
    bullets: [
      {
        es: "Nuevo plugin codegraph: los agentes obtienen contexto del código vía MCP en lugar de leer archivos completos.",
        en: "New codegraph plugin: agents get code context through MCP instead of reading whole files.",
        "zh-CN": "新增 codegraph 插件，智能体通过 MCP 获取代码上下文，无需读取完整文件。",
      },
      {
        es: "Al abrir una sesión, el harness inyecta rama, commits recientes y el estado de la tarea.",
        en: "On session start the harness injects the branch, recent commits and task state.",
        "zh-CN": "启动会话时注入分支、近期提交和任务状态。",
      },
      {
        es: "El recibo de revisión queda atado al contenido del diff, así una revisión no aplica a cambios posteriores.",
        en: "The review receipt is bound to the diff's content, so a review no longer covers later changes.",
        "zh-CN": "审查收据绑定差异内容，后续变更不再被旧审查覆盖。",
      },
      {
        es: "Permisos preconfigurados según tu preset para reducir los avisos, y el CLAUDE.md generado es más compacto y en inglés.",
        en: "Preset-aware permissions to cut prompts, and the generated CLAUDE.md is more compact and in English.",
        "zh-CN": "按预设设置权限以减少确认，生成的 CLAUDE.md 更小且使用英语。",
      },
    ],
  },
  {
    minor: "0.3",
    date: "2026-07-28",
    headline: {
      es: "Soporte completo para Codex, Cursor y Copilot",
      en: "Full support for Codex, Cursor and Copilot",
      "zh-CN": "全面支持 Codex、Cursor 和 Copilot",
    },
    bullets: [
      {
        es: "Nuevo engine Codex con AGENTS.md, orquestación y sandbox por rol, y checks propios en doctor.",
        en: "New Codex engine with AGENTS.md, orchestration and per-role sandboxing, plus its own doctor checks.",
        "zh-CN": "新增 Codex 引擎，提供 AGENTS.md、编排、逐角色沙箱及 doctor 检查。",
      },
      {
        es: "Adapters para Cursor y Copilot: el mismo harness se renderiza a cada herramienta.",
        en: "Adapters for Cursor and Copilot: the same harness renders to each tool.",
        "zh-CN": "新增 Cursor 和 Copilot 适配器，将同一 harness 渲染到各工具。",
      },
      {
        es: "render --all aplica el harness a todos tus repos registrados de una vez, y init --full instala todo.",
        en: "render --all applies the harness across all your registered repos at once, and init --full installs everything.",
        "zh-CN": "render --all 一次覆盖所有注册仓库，init --full 安装全部内容。",
      },
      {
        es: "Soporte para monorepos, presets nuevos (Bun/Keystone, React Native con Expo) y el agente auditor.",
        en: "Monorepo support, new presets (Bun/Keystone, React Native with Expo) and the auditor agent.",
        "zh-CN": "支持 monorepo，新增 Bun/Keystone、React Native/Expo 预设及 auditor。",
      },
      {
        es: "Los mensajes del CLI siguen el idioma configurado.",
        en: "CLI messages follow the configured language.",
        "zh-CN": "CLI 消息遵循配置语言。",
      },
    ],
  },
  {
    minor: "0.2",
    date: "2026-06-23",
    headline: {
      es: "Los cimientos del CLI",
      en: "The CLI foundations",
      "zh-CN": "CLI 的基础",
    },
    bullets: [
      {
        es: "El comando init detecta tu stack y genera navori.config.json junto con el harness de agentes.",
        en: "The init command detects your stack and generates navori.config.json along with the agent harness.",
        "zh-CN": "init 检测技术栈，生成 navori.config.json 与智能体 harness。",
      },
      {
        es: "render y sync mantienen los bloques managed al día sin tocar lo que escribiste tú.",
        en: "render and sync keep managed blocks up to date without touching what you wrote.",
        "zh-CN": "render 和 sync 更新受管理块，保留自定义内容。",
      },
      {
        es: "Presets, plugins y skills instalables con add, y doctor para diagnosticar el harness.",
        en: "Presets, plugins and skills installable with add, plus doctor to diagnose the harness.",
        "zh-CN": "add 安装预设、插件与技能，doctor 负责诊断。",
      },
    ],
  },
];
