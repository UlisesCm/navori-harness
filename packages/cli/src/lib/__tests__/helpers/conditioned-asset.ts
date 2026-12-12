import { readFileSync } from "node:fs";
import { join } from "node:path";

/** A `navori:if` / `navori:if-not` opener or closer. */
const MARKER = /<!-- navori:(if|if-not) (\w+) -->|<!-- \/navori:(if|if-not) -->/g;

/**
 * Harness flag defaults, read from the published config schema (the versioned
 * `navori.config.v1.json`), so this helper never imports the config code.
 */
const HARNESS_DEFAULTS: Readonly<Record<string, unknown>> = (() => {
  const schema = JSON.parse(
    readFileSync(
      join(
        import.meta.dirname,
        "../../../../../../apps/website/public/schema/navori.config.v1.json",
      ),
      "utf-8",
    ),
  ) as { properties: { harness: { properties: Record<string, { default?: unknown }> } } };
  return Object.fromEntries(
    Object.entries(schema.properties.harness.properties).map(([key, prop]) => [key, prop.default]),
  );
})();

/** One open `navori:if` block while scanning: its kind, key and the text gathered inside it. */
interface Frame {
  kind: "if" | "if-not";
  key: string;
  text: string;
}

/**
 * An asset's text as a Claude repo renders it: `navori:if` markers resolved for a
 * config whose harness flags take their defaults, except the ones given. The
 * placeholders stay as they are. Content guards pin the prose, not the raw
 * markers (#1579).
 *
 * The keys follow the render: `onClaude` and `onLayered` hold, `onCodex` and
 * `onPi` do not, `sdd` holds (no `sdd.enabled: false`), and an unset flag takes
 * its schema default (true when the schema has none).
 *
 * @throws Error on an unclosed, unopened or mismatched marker.
 */
export function conditioned(text: string, harness: Record<string, boolean> = {}): string {
  const holds = (key: string): boolean => {
    if (key === "onClaude" || key === "onLayered" || key === "sdd") return true;
    if (key === "onCodex" || key === "onPi") return false;
    const value = harness[key] ?? HARNESS_DEFAULTS[key];
    return typeof value === "boolean" ? value : true;
  };

  const stack: Frame[] = [{ kind: "if", key: "", text: "" }];
  let last = 0;
  for (const match of text.matchAll(MARKER)) {
    stack.at(-1)!.text += text.slice(last, match.index);
    last = match.index + match[0].length;
    const [, openKind, key, closeKind] = match;
    if (openKind !== undefined) {
      stack.push({ kind: openKind as Frame["kind"], key: key!, text: "" });
      continue;
    }
    const frame = stack.pop();
    if (frame === undefined || stack.length === 0 || frame.kind !== closeKind) {
      throw new Error(`unbalanced navori:${closeKind} marker at offset ${match.index}`);
    }
    const shown = frame.kind === "if" ? holds(frame.key) : !holds(frame.key);
    // A block that sits on its own lines drops the newlines its markers leave behind.
    const body =
      frame.text.startsWith("\n") && frame.text.endsWith("\n")
        ? frame.text.slice(1, -1)
        : frame.text;
    if (shown) stack.at(-1)!.text += body;
  }
  if (stack.length !== 1) throw new Error(`unclosed navori:${stack.at(-1)!.kind} marker`);
  return stack[0]!.text + text.slice(last);
}
