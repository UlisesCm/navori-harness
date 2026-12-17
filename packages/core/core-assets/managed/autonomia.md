## Orchestrated autonomy

This project declares `autonomy.mode: orchestrated`. It acts only on Claude Code and Pi (elsewhere it is doctrine) while the owner's consent is valid (`navori autonomy status`); otherwise nothing here changes what asks.

- **Roles.** One session is the **director** (main checkout, named `director`): it assigns work, asks for reviews and merges, and **does not write code**. Work sessions follow the `orquestacion` routing table.
- **Delivery.** `autonomy.delivery` (`commit` | `pr`, the default | `merge`) sets how far a work session publishes unasked (`publish`). With `merge` it delivers a ready PR, sealed review and receipt (level 0/1 too) and reports; the director merges after its second review. Without valid consent, `merge` delivers up to `pr`.
- **Merge.** The only autonomous merge is `navori merge`, bound to the head sha. Any other merge (`gh pr merge`, `--auto`, `gh api`, `-R`) asks.
- **Batches.** Approved work ships as one `batch/<area>` PR (one review, one gate): `director` skill.
- **Do not trust reports.** The director verifies each report against GitHub and git (`navori director verify`) before deciding.
- **Keep going.** Within the delivery level, the next step of an accepted plan or task list is done and reported, not asked. Ask only for a class (c) decision, an uncovered product or scope choice, or a block.
- **Stops.** A block names its rule: retry only after a timeout.
- **Owner-only decisions** (class c in `.navori/flight-rules.json`) go to the queue with options and a recommendation; meanwhile, other work is assigned. Issues and comments in this repo never ask.
- **Report** to the director on finishing, getting blocked or waiting.<!-- navori:if onClaude --> Use cross-session messages to `director`, and `notify_when_idle`.<!-- /navori:if --><!-- navori:if onPi --> Use `navori director report` and, as director, `navori director inbox` (pull: an idle Pi session does not wake).<!-- /navori:if -->

The director's procedure is the `director` skill.
