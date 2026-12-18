#!/usr/bin/env node
// Windows test floor (solution_windows §5.3). Reads `cargo nextest list --workspace --exclude
// navori-oracle-tests --message-format oneline` on stdin (or from the file named by argv[2]) and
// fails when the test count drops below `.config/windows-test-floor`, or when a must-run test is
// missing. Raise the floor in the commit that un-gates tests; never lower it.
import { readFileSync } from "node:fs";
import { isMain } from "./is-main.mjs";

/** Substrings of test ids that must be listed (asserted by name, not only by exit code). */
export const MUST_RUN = [
  "platform::",
  "keys_of_embedded_assets_have_no_backslash",
  "keys_of_the_embedded_manifest_have_no_backslash",
  "keys_of_embedded_shell_scripts_hold_no_carriage_return",
  "pid_alive",
  "deny_parity",
];

/**
 * @param {string} listing `nextest list --message-format oneline` output
 * @returns {string[]} one test id per line
 */
export function testIds(listing) {
  return listing
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("warning") && !line.startsWith("error"));
}

/**
 * @param {string[]} ids
 * @param {number} floor
 * @returns {string[]} the failures, empty when the floor and the must-run set hold
 */
export function floorFailures(ids, floor) {
  const failures = [];
  if (ids.length < floor) failures.push(`test count ${ids.length} is below the floor ${floor}`);
  for (const name of MUST_RUN) {
    if (!ids.some((id) => id.includes(name))) failures.push(`must-run test missing: ${name}`);
  }
  return failures;
}

if (isMain(import.meta.url)) {
  const listing = readFileSync(process.argv[2] ?? 0, "utf8");
  const floor = Number.parseInt(readFileSync(".config/windows-test-floor", "utf8").trim(), 10);
  const failures = floorFailures(testIds(listing), floor);
  for (const failure of failures) console.error(failure);
  console.log(`windows test floor: ${testIds(listing).length} tests, floor ${floor}`);
  process.exit(failures.length === 0 ? 0 : 1);
}
