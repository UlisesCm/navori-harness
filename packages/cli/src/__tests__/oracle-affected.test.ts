import { describe, expect, it } from "vitest";
import {
  cargoArgs,
  expandUse,
  modulePath,
  parseOracleArgs,
  planOracle,
  referencedModules,
} from "../../../../scripts/js/oracle-affected.mjs";

const CORE = "crates/navori-core/src";

/** A small crate: `a::b` is used by `c`, which is used by `d`; `e` reads assets. */
const coreSources: Record<string, string> = {
  "lib.rs": "pub mod a;\npub mod c;\npub mod d;\npub mod e;\n",
  "a/mod.rs": "pub mod b;\npub use b::Thing;\n",
  "a/b.rs": "pub struct Thing;\n",
  "c.rs": "use crate::a::{b::{self, Thing}, x as y};\n",
  "d.rs": "fn f() { crate::c::run(); }\n",
  "e.rs": 'fn g() { assets::core(&format!("core-assets/{}", p)); }\n',
};

const tests: Record<string, string> = {
  thing_parity: "use navori_core::a::b::Thing;\n",
  c_parity: "use navori_core::{c, d as dd};\n",
  d_parity: "fn t() { navori_core::d::f(); }\n",
  e_parity: "use navori_core::e;\n",
  pty: 'const BIN: &str = "target/debug/navori-rust";\n',
};

const plan = (changes: string[]): ReturnType<typeof planOracle> =>
  planOracle({ changes, coreSources, tests });

describe("oracle-affected helpers", () => {
  it("maps source files to module paths", () => {
    expect(modulePath("lib.rs")).toBe("");
    expect(modulePath("a/mod.rs")).toBe("a");
    expect(modulePath("a/b.rs")).toBe("a::b");
    expect(modulePath("c.rs")).toBe("c");
  });

  it("expands nested use trees, self and aliases", () => {
    expect(expandUse("crate::a::{b::{self, Thing}, x as y}")).toEqual([
      "crate::a::b",
      "crate::a::b::Thing",
      "crate::a::x",
    ]);
    // Identifiers that contain or end in "as" are not aliases (review of #2182).
    expect(expandUse("crate::plan::{classify, basis as b}")).toEqual([
      "crate::plan::classify",
      "crate::plan::basis",
    ]);
    expect(expandUse("crate::basis")).toEqual(["crate::basis"]);
    expect(expandUse("crate::plan::{\n    classify,\n    gate,\n}")).toEqual([
      "crate::plan::classify",
      "crate::plan::gate",
    ]);
  });

  it("resolves crate, super and bare child paths to the longest known module", () => {
    const known = new Set(["", "a", "a::b", "c"]);
    expect([...referencedModules("pub use b::Thing;", "a", known)]).toEqual(["a::b"]);
    expect([...referencedModules("use super::super::c;", "a::b", known)]).toEqual(["c"]);
    expect([...referencedModules("use crate::a::b::Thing;", "c", known)]).toEqual(["a::b"]);
    expect([...referencedModules("use std::fs; use crate::a::b;", null, known)]).toEqual([]);
    const plan = new Set(["plan", "plan::classify"]);
    // The braced import reaches the child; the inline `navori_core::plan` prefix adds the parent.
    expect([...referencedModules("use navori_core::plan::{classify};", null, plan)]).toContain(
      "plan::classify",
    );
  });
});

describe("planOracle", () => {
  it("selects a test file that changed, and nothing for unrelated paths", () => {
    expect(plan(["crates/navori-oracle-tests/tests/c_parity.rs", "docs/x.md"])).toEqual({
      full: false,
      reason: "",
      tests: ["c_parity"],
    });
    expect(plan(["crates/navori-hooks/src/lib.rs"]).tests).toEqual([]);
  });

  it("reaches the changed module and one level of dependents, plus the binary tests", () => {
    // a::b → a, c (direct dependents); d depends on c, two levels away.
    expect(plan([`${CORE}/a/b.rs`]).tests).toEqual(["c_parity", "pty", "thing_parity"]);
    expect(plan([`${CORE}/d.rs`]).tests).toEqual(["c_parity", "d_parity", "pty"]);
  });

  it("selects the tests that name a changed data file", () => {
    const withData = { ...tests, registry: 'let p = "scripts/js/rust-oracle/divergences.json";\n' };
    expect(
      planOracle({
        changes: ["scripts/js/rust-oracle/divergences.json"],
        coreSources,
        tests: withData,
      }).tests,
    ).toEqual(["registry"]);
  });

  it("seeds the asset readers for an embedded asset change", () => {
    expect(plan(["packages/core/core-assets/hooks/x.sh"]).tests).toEqual(["e_parity"]);
  });

  it("runs the whole crate for toolchain, support code, lib.rs and the frozen-TS pin", () => {
    for (const path of [
      "Cargo.lock",
      "packaging/legacy.json",
      `${CORE}/lib.rs`,
      "crates/navori-oracle-tests/tests/support/mod.rs",
      "crates/navori-oracle-tests/Cargo.toml",
    ]) {
      expect(plan([path])).toEqual({ full: true, reason: path, tests: [] });
    }
  });

  it("builds the cargo command and parses its arguments", () => {
    expect(cargoArgs({ full: false, reason: "", tests: ["a", "b"] })).toEqual([
      "test",
      "-p",
      "navori-oracle-tests",
      "--test",
      "a",
      "--test",
      "b",
    ]);
    expect(cargoArgs({ full: true, reason: "x", tests: [] })).toEqual([
      "test",
      "-p",
      "navori-oracle-tests",
    ]);
    expect(parseOracleArgs(["--base=main", "--run", "x.rs"])).toEqual({
      base: "main",
      files: ["x.rs"],
      json: false,
      run: true,
    });
    expect(() => parseOracleArgs(["--nope"])).toThrow(/unknown option/);
  });
});
