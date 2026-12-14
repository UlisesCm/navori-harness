import type { RenderFileEntry, RenderRun } from "../../../../__tests__/helpers/frozen-cli.ts";

/**
 * The files the Pi pass of a render wrote or updated, as the binary reports them (`path` and
 * `status`). The replacement for the `written` list `renderPiEngine` used to return.
 *
 * @param run The render run.
 * @returns The Pi pass's written entries, empty when the run had no Pi pass.
 */
export function piWritten(run: RenderRun): RenderFileEntry[] {
  return piPass(run)?.written ?? [];
}

/**
 * The files the Pi pass of a render left alone, with the reason (`user-modified-skipped`,
 * `downgrade-skipped`, ...).
 *
 * @param run The render run.
 * @returns The Pi pass's skipped entries, empty when the run had no Pi pass.
 */
export function piSkipped(run: RenderRun): RenderFileEntry[] {
  return piPass(run)?.skipped ?? [];
}

function piPass(
  run: RenderRun,
): NonNullable<RenderRun["json"]["extraEngines"]>[number] | undefined {
  return run.json.extraEngines?.find((engine) => engine.engine === "pi");
}
