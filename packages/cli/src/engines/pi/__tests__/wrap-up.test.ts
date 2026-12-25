import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { load, type Handler } from "./fixtures/load-extension.ts";

/** #2203: a child learns that its role deadline is near while it still has a turn to save work. */

type Sent = Array<{ message: Record<string, unknown>; options: unknown }>;

const MINUTE = 60_000;

/** Loads the extension as the parent (`role` omitted) or as a child, and returns how to fire events. */
function session(role?: string): { sent: Sent; fire: (event: string) => Promise<void> } {
  const sent: Sent = [];
  const collect = new Map<string, Handler[]>();
  const env: Record<string, string> = role
    ? { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: role }
    : {};
  load({ env, sent, collect });
  const ctx = { cwd: "/nonexistent-navori-wrap-up", ui: { notify: () => {} } };
  return {
    sent,
    fire: async (event) => {
      for (const handler of collect.get(event) ?? []) await handler({}, ctx);
    },
  };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("child wrap-up notice", () => {
  it.each([
    ["implementer", 1_200_000, 10],
    ["scout", 400_000, 3],
  ])("steers a %s once, at two thirds of its deadline", async (role, at, left) => {
    const { sent, fire } = session(role);
    await fire("session_start");
    await vi.advanceTimersByTimeAsync(at - 1);
    expect(sent).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(sent).toHaveLength(1);
    expect(sent[0]?.options).toEqual({ deliverAs: "steer" });
    expect(sent[0]?.message.content).toContain(`about ${left} min remain`);
    await vi.advanceTimersByTimeAsync(60 * MINUTE);
    expect(sent).toHaveLength(1);
  });

  it("stays quiet once the child session closes", async () => {
    const { sent, fire } = session("implementer");
    await fire("session_start");
    await fire("session_shutdown");
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(60 * MINUTE);
    expect(sent).toEqual([]);
  });

  it("never sets a deadline for the parent session or an unknown role", async () => {
    const parent = session();
    const unknown = session("stranger");
    await unknown.fire("session_start");
    // The parent's own session_start handlers read git; only the timers matter here.
    void parent.fire("session_start");
    await vi.advanceTimersByTimeAsync(60 * MINUTE);
    const notices = [...parent.sent, ...unknown.sent].filter(
      ({ message }) => message.customType === "navori-wrap-up",
    );
    expect(notices).toEqual([]);
  });
});
