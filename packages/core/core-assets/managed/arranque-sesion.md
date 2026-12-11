## Session startup

On Claude, a `SessionStart` hook injects the live context<!-- navori:if sessionState --> — branch, recent commits, and the previous session's `progress/current.md` —<!-- /navori:if --> at the top of the session; read it to resume.<!-- navori:if sessionState --> Otherwise, read `progress/current.md` yourself.<!-- /navori:if --> Then, before touching code:

1. **Healthy config**: run `navori doctor` if `navori.config.json` / `.claude/` look inconsistent, or to confirm the declared quality gates run.
2. **Scoped task**: one **user** task at a time; decompose and parallelize per your orchestrator role.
