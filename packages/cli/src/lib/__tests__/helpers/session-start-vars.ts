/**
 * The two `harness.sessionState`-driven placeholders of the SessionStart hook, as the render
 * resolves them (#1579), so a test that installs the raw asset by hand gets a parseable script.
 * `sessionState` defaults to on (key absent). The values are the ones `render/interpolate.rs`
 * substitutes (`navori.progressFiles`, `navori.compactSummaryTail`); the rendered hook is
 * compared with the raw asset by the suites that use this.
 *
 * @param sessionState `harness.sessionState`; `false` turns the progress files off.
 * @returns The resolved placeholder text.
 */
export function sessionStartVars(sessionState?: boolean): {
  progressFiles: string;
  compactSummaryTail: string;
} {
  return sessionState === false
    ? {
        progressFiles: '""',
        compactSummaryTail: ", con las decisiones y los bugs con causa raíz de esta sesión.",
      }
    : {
        progressFiles:
          '"progress/current.md" ".claude/progress/current.md" ".codex/progress/current.md"',
        compactSummaryTail:
          " y/o anota en progress/current.md las decisiones y los bugs con causa raíz de esta sesión.",
      };
}
