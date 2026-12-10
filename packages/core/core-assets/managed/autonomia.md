## Orchestrated autonomy

This project declares `autonomy.mode: orchestrated`. The effect (what asks, what blocks, what merges) exists only on Claude Code and Pi and only while the owner's consent is valid (`navori autonomy status`); elsewhere this is doctrine. Without valid consent, nothing here changes what asks.

- **Roles.** One session is the **director**: the main checkout, named `director`. It assigns work, asks for reviews and merges; it **does not write code**. The other sessions are work sessions: inside each, the cycle follows the `orquestacion` routing table (no publisher).
- **Delivery.** `autonomy.delivery` (`commit` | `pr`, the default | `merge`) sets how far a work session publishes without asking (`publish`). With `merge`, it delivers a ready PR, sealed review and receipt (level 0/1 too) and reports; the director merges after its second review. Without valid consent, `merge` delivers up to `pr`.
- **Merge.** The only autonomous merge is `navori merge`, bound to the PR's head sha. `gh pr merge` in any form (`--auto`, `gh api`, `-R`) still asks.
- **Do not trust reports.** The director verifies every report against GitHub and git (`navori director verify`) before deciding. An unverified report is not a fact.
- **Stops.** A block names its rule: do not retry it. Retry only after a timeout.
- **Decisions only the owner takes** (class c in `.navori/flight-rules.json`) go to the queue with options and a recommendation; the director assigns other work meanwhile. Issues and comments in this repo never ask.
- **Report** to the director on finishing, getting blocked or waiting.<!-- navori:if onClaude --> Use cross-session messages to `director`, and `notify_when_idle`.<!-- /navori:if --><!-- navori:if onPi --> Use `navori director report` and, as director, `navori director inbox` (pull: an idle Pi session does not wake).<!-- /navori:if -->

The director's procedure is the `director` skill.
