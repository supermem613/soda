import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createReviewFsWatch,
  type ReviewFsWatchHandle,
} from "../../src/review/fsWatch.js";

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
