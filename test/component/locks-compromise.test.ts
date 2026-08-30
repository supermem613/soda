import { strict as assert } from "node:assert";
import path from "node:path";
import { test } from "node:test";

import { SodaError } from "../../src/errors.js";
import {
  runGuarded,
  safeRelease,
} from "../../src/workspace/locks.js";

function withCode(message: string, code: string): NodeJS.ErrnoException {
  return /* SAFETY: asserted as NodeJS.ErrnoException. */ Object.assign(new Error(message), { code }) as NodeJS.ErrnoException;
}

test("runGuarded surfaces a lock compromise as a structured ECOMPROMISED error and still releases", async () => {
  let released = false;
  const compromise = withCode("Unable to update lock within the stale threshold", "ECOMPROMISED");

  await assert.rejects(
    () =>
      runGuarded(
        path.join("x", "submit-atomic"),
        async () => {
          released = true;
        },
        () => compromise,
        async () => "committed",
      ),
    <TUnparsed>(err: TUnparsed) =>
      err instanceof SodaError && err.code === "ECOMPROMISED" && err.exitCode === 2,
  );

  assert.equal(released, true, "the lock is released even when the guarded region was compromised");
});

test("runGuarded returns the guarded value and releases when the lock stays healthy", async () => {
  let released = false;
  const value = await runGuarded(
    "x",
    async () => {
      released = true;
    },
    () => null,
    async () => 42,
  );
  assert.equal(value, 42);
  assert.equal(released, true);
});

test("runGuarded prefers the guarded function's own error over a lock compromise", async () => {
  const boom = new Error("commit failed");
  const compromise = withCode("compromised", "ECOMPROMISED");
  await assert.rejects(
    () =>
      runGuarded(
        "x",
        async () => {},
        () => compromise,
        async () => {
          throw boom;
        },
      ),
    <TUnparsed>(err: TUnparsed) => err === boom,
  );
});

test("safeRelease swallows the release codes proper-lockfile raises for an already-lost lock", async () => {
  for (const code of ["ERELEASED", "ECOMPROMISED", "ENOENT"]) {
    await safeRelease(async () => {
      throw withCode("expected", code);
    }, "x");
  }
});

test("safeRelease rethrows an unexpected release failure so a real stale lock is never hidden", async () => {
  const eperm = withCode("operation not permitted", "EPERM");
  await assert.rejects(
    () =>
      safeRelease(async () => {
        throw eperm;
      }, "x"),
    <TUnparsed>(err: TUnparsed) => err === eperm,
  );
});
