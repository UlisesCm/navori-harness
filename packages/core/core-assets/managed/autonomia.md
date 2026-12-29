## Orchestrated autonomy

This project declares `autonomy.mode: orchestrated`. It acts only on Claude Code and Pi (elsewhere it is doctrine) while the owner's consent is valid (`navori autonomy status`); otherwise nothing here changes what asks.

- **Roles.** The **director** session (main checkout, named `director`) assigns work, asks for reviews, merges and **writes no code**. Work sessions follow the `orquestacion` routing table. **Working alone** with `delivery: merge` (no other `director` session open): take the role to merge your ready PR (`director` skill); the second review stays.
- **Delivery.** `autonomy.delivery` (`commit` | `pr`, the default | `merge`) sets how far a work session publishes unasked (`publish`). With `merge` it delivers a ready PR, sealed review and receipt, and reports; the director merges after its second review. Without valid consent, `merge` delivers up to `pr`.
- **Merge.** The only autonomous merge is `navori merge`, bound to the head sha. Any other merge (`gh pr merge`, `--auto`, `gh api`, `-R`) asks.
- **Batches.** Approved work ships as one `batch/<area>` PR (`director` skill).
- **Reports are claims.** The director checks each with `navori director verify`.
- **Keep going.** Within the delivery level, do and report the next step of an accepted plan or task list. Ask only for a class (c) decision, an uncovered product or scope choice, or a block.
- **Stops.** A block names its rule: retry only after a timeout.
- **Owner-only decisions** (class c in `.navori/flight-rules.json`) go to the queue with options and a recommendation; assign other work. Issues and comments in this repo never ask.
- **Report** to the director on finishing, getting blocked or waiting.<!-- navori:if onClaude --> Message `director`, with `notify_when_idle`.<!-- /navori:if --><!-- navori:if onPi --> Use `navori director report` and, as director, `navori director inbox` (pull only).<!-- /navori:if -->
