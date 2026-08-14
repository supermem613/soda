import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createReviewFsWatch,
  type ReviewFsWatchHandle,
} from "../../src/review/fsWatch.js";

test("createReviewFsWatch debounces bursts into one callback", async () => {
  const fires: string[] = [];
  let listener: ((event: string, filename: string | null) => void) | undefined;
  const closed: string[] = [];
  const session = createReviewFsWatch({
    roots: ["repo"],
    debounceMs: 20,
    now: (() => {
      let t = 0;
      return () => {
        t += 1;
        return t;
      };
    })(),
    watch: (_root, onEvent) => {
      listener = onEvent;
      return {
        close() {
          closed.push("closed");
        },
      };
    },
    onChange(reason) {
      fires.push(reason);
    },
  });

  assert.ok(listener);
  listener!("change", "a.ts");
  listener!("change", "b.ts");
  await delay(50);
  assert.equal(fires.length, 1);
  session.close();
  assert.deepEqual(closed, ["closed"]);
});

test("createReviewFsWatch close is idempotent and stops further fires", async () => {
  let listener: ((event: string, filename: string | null) => void) | undefined;
  const fires: number[] = [];
  const handle: ReviewFsWatchHandle = createReviewFsWatch({
    roots: ["repo"],
    debounceMs: 5,
    watch: (_root, onEvent) => {
      listener = onEvent;
      return { close() {} };
    },
    onChange() {
      fires.push(1);
    },
  });
  handle.close();
  handle.close();
  listener?.("change", "x.ts");
  await delay(20);
  assert.equal(fires.length, 0);
});

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}
