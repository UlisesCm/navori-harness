#!/usr/bin/env node
// Ratchet for the Windows port (solution_windows §5.3): every Rust file with a file-level
// `#![cfg(unix)]` must be listed in `ast-grep/windows-gated-tests.txt`, and the list may only name
// files that still carry it. The list shrinks as tests become portable; adding a file is a reviewed
// change to the list, never a silent one.
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { isMain } from "./is-main.mjs";

/**
 * @param {string[]} gated files that carry the attribute
 * @param {string[]} listed files in the list
 * @returns {string[]} the failures
 */
export function gatedFailures(gated, listed) {
  const failures = [];
  for (const file of gated) if (!listed.includes(file)) failures.push(`gated but not listed: ${file}`);
  for (const file of listed) if (!gated.includes(file)) failures.push(`listed but not gated: ${file}`);
  return failures;
}

if (isMain(import.meta.url)) {
  const found = spawnSync("git", ["grep", "-l", "^#!\\[cfg(unix)\\]", "--", "crates/*.rs"], { encoding: "utf8" });
  const gated = found.stdout.split("\n").filter(Boolean).sort();
  const listed = readFileSync("ast-grep/windows-gated-tests.txt", "utf8").split("\n").filter(Boolean).sort();
  const failures = gatedFailures(gated, listed);
  for (const failure of failures) console.error(failure);
  console.log(`windows gated tests: ${gated.length} file(s), ${failures.length} problem(s)`);
  process.exit(failures.length === 0 ? 0 : 1);
}
