#!/usr/bin/env node
// Reports files that are CRLF in the git index (i/crlf) or in the working tree (w/crlf) and do not
// carry the `-text` attribute. Report-only for now: it always exits 0 until the repo `.gitattributes`
// `-text` entries land (Windows port, W-main), then it turns blocking. Run it with autocrlf false.
import { spawnSync } from "node:child_process";
import { isMain } from "./is-main.mjs";

/**
 * Parses `git ls-files --eol` output and returns the offending rows.
 * A row reads `i/<index> w/<worktree> attr/<attr>\t<path>`.
 * @param {string} output
 * @returns {{ path: string, index: string, worktree: string }[]}
 */
export function crlfOffenders(output) {
  const offenders = [];
  for (const line of output.split("\n")) {
    const tab = line.indexOf("\t");
    if (tab < 0) continue;
    const [index, worktree, ...attr] = line.slice(0, tab).trim().split(/\s+/);
    if (attr.some((a) => a.includes("-text"))) continue;
    if (index === "i/crlf" || worktree === "w/crlf") {
      offenders.push({ path: line.slice(tab + 1), index, worktree });
    }
  }
  return offenders;
}

if (isMain(import.meta.url)) {
  const res = spawnSync("git", ["ls-files", "--eol"], { encoding: "utf8", maxBuffer: 1 << 28 });
  if (res.status !== 0) {
    console.error(res.stderr);
    process.exit(res.status ?? 2);
  }
  const offenders = crlfOffenders(res.stdout);
  console.log(`eol report: ${offenders.length} non-"-text" file(s) with CRLF (index or working tree)`);
  for (const o of offenders) console.log(`${o.index}\t${o.worktree}\t${o.path}`);
  process.exit(0);
}
