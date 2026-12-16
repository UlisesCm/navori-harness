<!-- navori:managed id="arranque-sesion" hash="de5c1c80" version="0.13.1" source="@navori/core" -->
## Session startup

On Claude, a `SessionStart` hook injects the live context at the top of the session; read it to resume. Then, before touching code:

1. **Healthy config**: run `navori doctor` if `navori.config.json` / `.claude/` look inconsistent, or to confirm the declared quality gates run.
2. **Scoped task**: one **user** task at a time; decompose and parallelize per your orchestrator role.
<!-- /navori:managed id="arranque-sesion" -->
