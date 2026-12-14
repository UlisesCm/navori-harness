#!/usr/bin/env node
// Prints the nextest filter expression that skips `.config/windows-known-failing.txt`: the tests
// that fail on Windows today because their fixtures assume Unix (paths written into JSON, `git
// push` to a bare repo by path, `/usr/bin/bash`). The list is debt, not a verdict: it only
// shrinks, and a test leaves it in the commit that makes it pass on Windows.
import { readFileSync } from "node:fs";
import { isMain } from "./is-main.mjs";

/**
 * @param {string} text the list, one test name per line
 * @returns {string} the filterset, or "all()" when nothing is skipped
 */
export function skipFilter(text) {
  const names = text.split("\n").map((l) => l.trim()).filter(Boolean);
  if (names.length === 0) return "all()";
  return `not (${names.map((n) => `test(=${n})`).join(" | ")})`;
}

if (isMain(import.meta.url)) {
  process.stdout.write(skipFilter(readFileSync(".config/windows-known-failing.txt", "utf8")));
}
