import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

import { runCommand } from "../../src/runtime.js";
import { registerConfig } from "../../src/commands/config.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";
import { ResultSet } from "../../src/domain/ResultSet.js";
import { SodaError } from "../../src/errors.js";
import { fs } from "../../src/platform/hostFs.js";
import { testGitBackend } from "../support/testBackend.js";
import { installMemFs } from "../support/memfs.js";
import { readRecords } from "../../src/journal/log.js";
import { journalDir } from "../../src/journal/paths.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import type { JournalRecord } from "../../src/journal/types.js";
import type { SdGlobalOpts } from "../../src/domain/types.js";

installMemFs();

class ExitIntercept extends Error {
  constructor(readonly code: string | number | null | undefined) {
    super(`process.exit(${String(code)})`);
  }
}

function tmpDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

function removeSandbox(dir: string): void {
  fs.rmSync(dir, { recursive: true, force: true });
}

async function tmpRepo(): Promise<string> {
  const repo = tmpDir("sd-journal-capture-");
  testGitBackend.run(["init"], { cwd: repo });
  fs.writeFileSync(path.join(repo, "README.md"), "seed\n");
  testGitBackend.run(["add", "README.md"], { cwd: repo });
  testGitBackend.run(["commit", "-qm", "seed"], { cwd: repo });
  // The command funnel now gates uninitialized repos, so establish the
  // workspace exactly as the establishing verbs do before driving runCommand.
  await initializeOrAdopt(repo);
  return repo;
}

function journalRecords(repo: string): JournalRecord[] {
  return readRecords(journalDir(repoWorkspaceDir(repo))).reverse();
}

async function withProcessHarness<T>(
  cwd: string,
  argv: string[],
  fn: (writes: { stdout: string; stderr: string; globals: SdGlobalOpts }) => Promise<T>,
): Promise<T> {
  const originalArgv = [...process.argv];
  const originalStdoutWrite = process.stdout.write;
  const originalStderrWrite = process.stderr.write;
  let stdout = "";
  let stderr = "";

  process.argv.splice(0, process.argv.length, ...argv);
  process.stdout.write = /* SAFETY: asserted as typeof process.stdout.write. */ ((chunk: string | Uint8Array): boolean => {
    const text = isRuntimeString(chunk) ? chunk : Buffer.from(chunk).toString("utf8");
    if (text.startsWith("{")) {
      stdout += text;
      return true;
    }
    return originalStdoutWrite.call(process.stdout, chunk);
  }) as typeof process.stdout.write;
  process.stderr.write = /* SAFETY: asserted as typeof process.stderr.write. */ ((chunk: string | Uint8Array): boolean => {
    const text = isRuntimeString(chunk) ? chunk : Buffer.from(chunk).toString("utf8");
    if (text.startsWith("soda:")) {
      stderr += text;
      return true;
    }
    return originalStderrWrite.call(process.stderr, chunk);
  }) as typeof process.stderr.write;

  try {
    return await fn({
      get stdout() {
        return stdout;
      },
      get stderr() {
        return stderr;
      },
      globals: {
        workingDir: cwd,
        host: {
          out: (s) => {
            stdout += s;
          },
          err: (s) => {
            stderr += s;
          },
          setExitCode: () => {},
          exit: (code) => {
            throw new ExitIntercept(code);
          },
          exitCode: () => 0,
          homeDir: () => cwd,
        },
      },
    });
  } finally {
    process.stdout.write = originalStdoutWrite;
    process.stderr.write = originalStderrWrite;
    process.argv.splice(0, process.argv.length, ...originalArgv);
  }
}

async function withExitIntercept<T>(fn: () => Promise<T>): Promise<T> {
  const originalExit = process.exit;
  process.exit = /* SAFETY: asserted as typeof process.exit. */ ((code?: string | number | null | undefined): never => {
    throw new ExitIntercept(code);
  }) as typeof process.exit;
  try {
    return await fn();
  } finally {
    process.exit = originalExit;
  }
}

describe("journal capture in the command funnel", { concurrency: false }, () => {
  it("records begin then ok end for a successful command with verbatim argv", async () => {
    const repo = await tmpRepo();
    try {
      await withProcessHarness(
        repo,
        ["node", "sd", "sample", "--token", "secret-value", "--safe", "visible"],
        async (writes) => {
          await withExitIntercept(() => runCommand("sample", writes.globals, async () => new ResultSet("sample")));
        },
      );

      const records = journalRecords(repo);
      assert.equal(records.length, 2);
      assert.equal(records[0]?.type, "begin");
      assert.equal(records[1]?.type, "end");
      assert.equal(records[0]?.eventId, records[1]?.eventId);

      const begin = records[0];
      assert.equal(begin.type, "begin");
      assert.equal(begin.command, "sample");
      assert.deepEqual(begin.argv, ["sample", "--token", "secret-value", "--safe", "visible"]);

      const end = records[1];
      assert.equal(end.type, "end");
      assert.equal(end.status, "ok");
      assert.equal(end.exitCode, 0);
      assert.equal(runtimeTypeName(end.durationMs), "number");

      const exclude = fs.readFileSync(path.join(repo, ".git", "info", "exclude"), "utf8");
      assert.match(exclude, /^\/\.sd\/$/m);
    } finally {
      removeSandbox(repo);
    }
  });

  it("captures the command output preview in the ok end record", async () => {
    const repo = await tmpRepo();
    try {
      let written = "";
      await withProcessHarness(repo, ["node", "sd", "sample"], async (writes) => {
        await withExitIntercept(() => runCommand("sample", writes.globals, async () => new ResultSet("sample")));
        written = writes.stdout;
      });

      assert.ok(written.startsWith("{"));
      const records = journalRecords(repo);
      const end = records[1];
      assert.ok(end.type === "end");
      assert.equal(end.outputPreview, written);
    } finally {
      removeSandbox(repo);
    }
  });

  it("records a SodaError end with the command exit code", async () => {
    const repo = await tmpRepo();
    try {
      await withProcessHarness(repo, ["node", "sd", "fail"], async (writes) => {
        await assert.rejects(
          withExitIntercept(() =>
            runCommand("fail", writes.globals, async () => {
              throw new SodaError({ sdMessage: "boom --token secret-value", exitCode: 7 });
            }),
          ),
          <TUnparsed>(err: TUnparsed) => err instanceof ExitIntercept && err.code === 7,
        );
      });

      const records = journalRecords(repo);
      assert.equal(records.length, 2);
      assert.equal(records[0]?.type, "begin");
      assert.equal(records[1]?.type, "end");
      const end = records[1];
      assert.equal(end.type, "end");
      assert.equal(end.status, "error");
      assert.equal(end.exitCode, 7);
      assert.equal(end.errorMessage, "boom --token secret-value");
    } finally {
      removeSandbox(repo);
    }
  });

  it("writes begin before the command function resolves", async () => {
    const repo = await tmpRepo();
    try {
      await withProcessHarness(repo, ["node", "sd", "slow"], async (writes) => {
        await withExitIntercept(() =>
          runCommand("slow", writes.globals, async () => {
            const records = journalRecords(repo);
            assert.equal(records.length, 1);
            assert.equal(records[0]?.type, "begin");
            assert.equal(records[0]?.command, "slow");
            return new ResultSet("slow");
          }),
        );
      });

      const records = journalRecords(repo);
      assert.equal(records.length, 2);
      assert.equal(records[1]?.type, "end");
    } finally {
      removeSandbox(repo);
    }
  });

  it("records begin then ok end for config list", async () => {
    const repo = await tmpRepo();
    try {
      await withProcessHarness(repo, ["node", "sd", "config", "list"], async (writes) => {
        await withExitIntercept(() => registerConfig(writes.globals)("list", [], {}));
      });

      const records = journalRecords(repo);
      const begin = records.find((record) => record.type === "begin" && record.command === "config");
      assert.ok(begin, "config list produced no journal begin record");
      const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
      assert.ok(end, "config list produced no matching journal end record");
      assert.equal(end.type, "end");
      assert.equal(end.status, "ok");
      assert.equal(end.exitCode, 0);
    } finally {
      removeSandbox(repo);
    }
  });

  it("skips capture without changing the existing not-in-repo failure", async () => {
    const dir = tmpDir("sd-journal-not-repo-");
    try {
      await withProcessHarness(dir, ["node", "sd", "outside"], async (writes) => {
        await assert.rejects(
          withExitIntercept(() => runCommand("outside", writes.globals, async () => new ResultSet("outside"))),
          <TUnparsed>(err: TUnparsed) => err instanceof ExitIntercept && err.code === 1,
        );

        assert.equal(writes.stderr, "");
        const parsed = JSON.parse(writes.stdout);
        assert.equal(parsed.ok, false);
        assert.equal(parsed.command, "outside");
      });
    } finally {
      removeSandbox(dir);
    }
  });
});
