import { createTempRun, type TempRun } from "./vitest.tempLifecycle.ts";
import type { TestProject } from "vitest/node";

/**
 * Suite-wide setup: one scratch root for the whole run, removed at teardown. No suite needs a
 * built CLI any more: the ones that run a real `navori` use the Rust binary.
 */
export default function setup(project: TestProject): () => void {
  const run: TempRun = createTempRun();
  project.provide("navoriTempRunRoot", run.root);
  return () => {
    run.dispose();
  };
}
