import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { SodaError } from "../../src/errors.js";
import {
  lockAcquireError,
  lockCompromisedError,
  runGuarded,
  safeRelease,
  withLock,
} from "../../src/workspace/locks.js";
import { fs } from "../../src/platform/hostFs.js";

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

test("lockAcquireError maps a held lock to a retryable structured SodaError", () => {
  const err = lockAcquireError(
    path.join("x", "submit-atomic"),
    withCode("Lock file is already being held", "ELOCKED"),
  );
  assert.ok(err instanceof SodaError);
  assert.equal(err.code, "ELOCKED");
  assert.equal(err.exitCode, 2);
  assert.match(err.hint ?? "", /retry/i);
});

test("lockCompromisedError carries the ECOMPROMISED code so recovery scan can key on it", () => {
  const err = lockCompromisedError("x", new Error("lost"));
  assert.ok(err instanceof SodaError);
  assert.equal(err.code, "ECOMPROMISED");
});

test("withLock contains a real proper-lockfile compromise instead of crashing the process", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "locks-compromise-"));
  try {
    // proper-lockfile clamps stale to 2000ms and update to >=1000ms. Measured
    // compromise fires at ~1.0s after the lock dir is removed; wait on the
    // observer instead of a padded fixed sleep.
    let resolveCompromised!: () => void;
    const compromised = new Promise<void>((resolve) => {
      resolveCompromised = resolve;
    });
    // proper-lockfile unrefs its update timer (floor ~1s). A bare await on the
    // compromise observer lets node:test drain the worker event loop before the
    // timer fires when no other ref'd handles exist — the CI failure mode was
    // "Promise resolution is still pending but the event loop has already
    // resolved" at ~30ms. Race a ref'd timeout so the loop stays alive until
    // onCompromised fires or we fail the guard loudly.
    const outcome = await withLock(
      dir,
      async () => {
        // Reproduce the production trigger: a competing actor invalidates the
        // held lock while the guarded work runs. Removing proper-lockfile's own
        // lock directory makes its next update stat fail with ENOENT, which is
        // exactly what fires onCompromised in the field.
        fs.rmSync(path.join(dir, ".lock.lock"), { recursive: true, force: true });
        // Keep a ref'd timeout so the worker event loop cannot drain before
        // onCompromised. Clear it as soon as the race settles so the file
        // process does not sit for the full 5s pad after a fast compromise.
        let timeoutHandle: ReturnType<typeof setTimeout> | undefined;
        try {
          const waitResult = await Promise.race([
            compromised.then(() => "compromised" as const),
            new Promise<"timeout">((resolve) => {
              timeoutHandle = setTimeout(() => resolve("timeout"), 5_000);
            }),
          ]);
          assert.equal(
            waitResult,
            "compromised",
            "expected proper-lockfile onCompromised within 5s after removing the lock dir",
          );
        } finally {
          if (timeoutHandle !== undefined) {
            clearTimeout(timeoutHandle);
          }
        }
        return "done";
      },
      {
        stale: 1,
        onCompromised: () => {
          resolveCompromised();
        },
      },
    ).then(
      (value) => ({ ok: true as const, value }),
      <TUnparsed>(err: TUnparsed) => ({ ok: false as const, err }),
    );

    assert.equal(outcome.ok, false, "a compromise must surface as a rejection, not a silent success");
    assert.ok(
      outcome.ok === false && outcome.err instanceof SodaError && outcome.err.code === "ECOMPROMISED",
      "the compromise is surfaced as a structured SodaError rather than an uncaught crash",
    );
    assert.equal(
      fs.existsSync(path.join(dir, ".lock.lock")),
      false,
      "no stale proper-lockfile lock directory is left behind",
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
