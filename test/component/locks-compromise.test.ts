import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

import { SodaError } from "../../src/errors.js";
import { fs } from "../../src/platform/hostFs.js";
import { runProcessCommand } from "../../src/platform/proc.js";
import { withUnsubmitGuard } from "../../src/workspace/carryJournal.js";
import {
  LOCK_STALE_MS,
  runGuarded,
  safeRelease,
} from "../../src/workspace/locks.js";
import { unsubmitGuardDir } from "../../src/workspace/paths.js";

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

test("exclusive and shared unsubmit guard heartbeats survive a blocked main thread", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "unsubmit-guard-long-submit-"));
  const workspaceDir = path.join(root, "workspace");
  const contenderResult = path.join(root, "contender.json");
  try {
    // Independent workspaces can share the same blocked-thread observation.
    await withUnsubmitGuard(path.join(workspaceDir, "exclusive"), async () => {
      await withUnsubmitGuard(path.join(workspaceDir, "shared"), async () => {
        // Journal event 6a6d618b-5688-4098-aea3-acefae3316dc records a valid
        // submit that ran for 1,189,461 ms while synchronous undo snapshot work
        // blocked the main event loop. The contender polls for either a heartbeat
        // or actual staleness while runProcessCommand keeps this thread blocked.

        const carryJournalModule = pathToFileURL(path.join(process.cwd(), "dist", "workspace", "carryJournal.js")).href;
        const contender = runProcessCommand(
          process.execPath,
          [
            "--input-type=module",
            "-e",
            [
              "import fs from 'node:fs';",
              "import path from 'node:path';",
              "const { withUnsubmitGuard } = await import(process.argv[1]);",
              "const results = await Promise.all(['exclusive', 'shared'].map(async (mode) => {",
              "const workspaceDir = path.join(process.argv[2], mode);",
              "const guard = path.join(workspaceDir, 'unsubmit-guard');",
              "const marker = mode === 'shared'",
              "  ? path.join(guard, 'readers', fs.readdirSync(path.join(guard, 'readers'))[0], '.lock.lock')",
              "  : path.join(guard, '.lock.lock');",
              "const staleMs = Number(process.argv[4]);",
              "const initialMtimeMs = fs.statSync(marker).mtimeMs;",
              "let heartbeatAdvanced = false;",
              "for (;;) {",
              "  const mtimeMs = fs.statSync(marker).mtimeMs;",
              "  if (mtimeMs > initialMtimeMs) { heartbeatAdvanced = true; break; }",
              "  if (Date.now() - mtimeMs > staleMs) { break; }",
              "  await new Promise((resolve) => setTimeout(resolve, 25));",
              "}",
              "let entered = false;",
              "let code = null;",
              "let message = null;",
              "try {",
              "  await withUnsubmitGuard(workspaceDir, async () => { entered = true; });",
              "} catch (err) {",
              "  code = err?.code ?? null;",
              "  message = err?.sdMessage ?? null;",
              "}",
              "return { mode, entered, code, message, heartbeatAdvanced };",
              "}));",
              "fs.writeFileSync(process.argv[3], JSON.stringify(results));",
            ].join("\n"),
            carryJournalModule,
            workspaceDir,
            contenderResult,
            String(LOCK_STALE_MS),
          ],
          process.cwd(),
        );
        assert.equal(contender.status, 0, contender.stderr);
      }, "shared");
    }, "exclusive");
    const result = /* SAFETY: asserted as the fixture result. */ JSON.parse(fs.readFileSync(contenderResult, "utf8")) as {
      mode: string;
      entered: boolean;
      code: string | null;
      message: string | null;
      heartbeatAdvanced: boolean;
    }[];
    assert.deepEqual(result, ["exclusive", "shared"].map((mode) => ({
      mode,
      entered: false,
      code: "ELOCKED",
      message: "soda: this repository is busy with another sd operation.",
      heartbeatAdvanced: true,
    })));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

for (const mode of ["exclusive", "shared"] as const) {
  test(`${mode} unsubmit guard recovers through the normal stale window after its owner exits`, async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "unsubmit-guard-crash-recovery-"));
    const workspaceDir = path.join(root, "workspace");
    try {
      const carryJournalModule = pathToFileURL(path.join(process.cwd(), "dist", "workspace", "carryJournal.js")).href;
      const crashedOwner = runProcessCommand(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          [
            "const { withUnsubmitGuard } = await import(process.argv[1]);",
            "await withUnsubmitGuard(process.argv[2], async () => { process.exit(0); }, process.argv[3]);",
          ].join("\n"),
          carryJournalModule,
          workspaceDir,
          mode,
        ],
        process.cwd(),
      );
      assert.equal(crashedOwner.status, 0, crashedOwner.stderr);

      const guardDir = unsubmitGuardDir(workspaceDir);
      const lockMarker = mode === "shared"
        ? path.join(guardDir, "readers", fs.readdirSync(path.join(guardDir, "readers"))[0], ".lock.lock")
        : path.join(guardDir, ".lock.lock");
      assert.equal(fs.existsSync(lockMarker), true, "the exited owner leaves its lock marker for stale recovery");
      const staleMtime = new Date(Date.now() - LOCK_STALE_MS - 1);
      fs.utimesSync(lockMarker, staleMtime, staleMtime);

      let entered = false;
      await withUnsubmitGuard(workspaceDir, async () => {
        entered = true;
      });
      assert.equal(entered, true, "a new command acquires the ownerless lock after the normal stale window");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
}
