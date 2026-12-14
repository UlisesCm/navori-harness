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
  const names = listedNames(text);
  if (names.length === 0) return "all()";
  return `not (${names.map((n) => `test(=${n})`).join(" | ")})`;
}

/**
 * The test names of the list: one per line, an optional `# cause` after it.
 * @param {string} text
 * @returns {string[]}
 */
export function listedNames(text) {
  return text
    .split("\n")
    .map((l) => l.replace(/#.*/, "").trim())
    .filter(Boolean);
}

/**
 * The filterset that selects only the listed tests, to see which ones pass now.
 * @param {string} text
 * @returns {string}
 */
export function onlyFilter(text) {
  const names = listedNames(text);
  return names.length === 0 ? "none()" : names.map((n) => `test(=${n})`).join(" | ");
}

if (isMain(import.meta.url)) {
  const text = readFileSync(".config/windows-known-failing.txt", "utf8");
  process.stdout.write(process.argv[2] === "--only" ? onlyFilter(text) : skipFilter(text));
}
