import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "../support/testRepo.js";
import { resolveSidequestRoot } from "../../src/workspace/sidequestReclaim.js";
import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, makeCaptureHost } from "../../src/platform/host.js";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

function removeProcessCwdArtifact(name: string): void {
  fs.rmSync(path.resolve(name), { recursive: true, force: true });
}

async function writeDiffBundle(repo: TestRepo, dir: string): Promise<void> {
  await repo.open("edit", ["a.txt"], { content: "changed\n" });
  const diff = await repo.runSd(["diff"]);
  assert.equal(diff.status, 0, diff.stdout || diff.stderr);
  fs.writeFileSync(path.join(dir, "diff.json"), diff.stdout);
}

function writePackableDiffBundle(dir: string): void {
  fs.writeFileSync(path.join(dir, "diff.json"), JSON.stringify([
    {
      kind: "file",
      path: "a.txt",
      action: "add",
      format: "text",
      type: "text",
      ocd: "_c_",
      depotSpec: "//depot/a.txt",
      baseRev: 0,
      mappedSpec: "//depot/a.txt",
      changed: { kind: "inline", content: "new\n", encoding: "utf8" },
    },
  ]));
}

async function runStandaloneCli(cwd: string, home: string, args: string[]): Promise<{ status: number; stdout: string; stderr: string }> {
  const cap = makeCaptureHost({ homeDir: home });
  const stdoutChunks: string[] = [];
  const origOut = process.stdout.write.bind(process.stdout);
  const origExit = process.exit.bind(process);

  process.stdout.write = /* SAFETY: asserted as typeof process.stdout.write. */ (<TUnparsed, TUnparsed1>(chunk: string | Uint8Array, enc?: TUnparsed, cb?: TUnparsed1): boolean => {
    stdoutChunks.push(isRuntimeString(chunk) ? chunk : Buffer.from(chunk).toString("utf8"));
    const done = isRuntimeFunction(enc) ? enc : cb;
    if (isRuntimeFunction(done)) {
      (/* SAFETY: asserted as () => void. */ done as () => void)();
    }
    return true;
  }) as typeof process.stdout.write;
  process.exit = /* SAFETY: asserted as typeof process.exit. */ ((code?: number) => {
    throw new ExitSignal(code ?? 0);
  }) as typeof process.exit;

  try {
    const status = await runCli(args, cap.host, { workingDir: cwd });
    return { status, stdout: stdoutChunks.join("") + cap.stdout(), stderr: cap.stderr() };
  } catch (err) {
    if (err instanceof ExitSignal) {
      return { status: err.code, stdout: stdoutChunks.join("") + cap.stdout(), stderr: cap.stderr() };
    }
    throw err;
  } finally {
    process.stdout.write = origOut;
    process.exit = origExit;
  }
}

describe("path policy artifact and worktree bases", () => {
  it("resolves captured vdiff input and html output from the invocation working directory", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      const nested = repo.abs("nested");
      fs.mkdirSync(nested, { recursive: true });
      await writeDiffBundle(repo, nested);

      const result = await runStandaloneCli(nested, repo.home, ["vdiff", "-p", "diff.json", "-o", "out.html"]);

      assert.equal(result.status, 0, result.stdout || result.stderr);
      assert.equal(fs.existsSync(path.join(nested, "out.html")), true);
    } finally {
      removeProcessCwdArtifact("out.html");
      repo.destroy();
    }
  });

  it("resolves pack from-diff input and output from the invocation working directory", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      const nested = repo.abs("nested");
      fs.mkdirSync(nested, { recursive: true });
      writePackableDiffBundle(nested);

      const result = await repo.runCliHarness(["pack", "-p", "diff.json", "-o", "out.dpk"], {
        cwd: nested,
        skipJournalContract: true,
      });

      assert.equal(result.status, 0, result.stdout || result.stderr);
      assert.equal(fs.existsSync(path.join(nested, "out.dpk")), true);
    } finally {
      removeProcessCwdArtifact("out.dpk");
      repo.destroy();
    }
  });

  it("resolves journal and recovery archive paths from the invocation working directory", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      const nested = repo.abs("nested");
      fs.mkdirSync(nested, { recursive: true });

      const journal = await repo.runCliHarness(["journal", "export", "-o", "journal.zip"], {
        cwd: nested,
        skipJournalContract: true,
      });
      assert.equal(journal.status, 0, journal.stdout || journal.stderr);
      assert.equal(fs.existsSync(path.join(nested, "journal.zip")), true);

      const recovery = await repo.runCliHarness(["recovery", "export", "-o", "recovery.zip"], {
        cwd: nested,
        skipJournalContract: true,
      });
      assert.equal(recovery.status, 0, recovery.stdout || recovery.stderr);
      assert.equal(fs.existsSync(path.join(nested, "recovery.zip")), true);
    } finally {
      removeProcessCwdArtifact("journal.zip");
      removeProcessCwdArtifact("recovery.zip");
      repo.destroy();
    }
  });

  it("resolves explicit sidequest roots from the invocation working directory", () => {
    const repoRoot = path.resolve("repo");
    const workspaceDir = path.join(repoRoot, ".sd");
    const homeDir = path.resolve("home");
    const invocationCwd = path.join(repoRoot, "nested");

    const root = (/* SAFETY: asserted as (...args: unknown[]) => string. */ resolveSidequestRoot as (...args: unknown[]) => string)(repoRoot, workspaceDir, "sidequests", homeDir, invocationCwd);

    assert.equal(root, path.join(invocationCwd, "sidequests"));
  });
});
