import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runSelfUpdate, gitPullMadeNoChanges, updateCommand } from "../../src/commands/update.js";

function captureStdout(fn: () => Promise<void>): Promise<string> {
  const chunks: string[] = [];
  const orig = process.stdout.write.bind(process.stdout);
  (/* SAFETY: asserted as { write: (s: string) => boolean }. */ process.stdout as { write: (s: string) => boolean }).write = (s: string) => {
    chunks.push(String(s));
    return true;
  };
  return fn()
    .then(() => chunks.join(""))
    .finally(() => {
      process.stdout.write = orig;
    });
}

const upToDateDeps = {
  repoRoot: "repo",
  isGitRepo: () => true,
  execCommand: async () => ({ stdout: "abc123\n", stderr: "" }),
};

describe("update", () => {
  it("skips install and build when pull keeps the same revision", async () => {
    const calls: string[] = [];
    const result = await runSelfUpdate({
      repoRoot: "repo",
      isGitRepo: () => true,
      execCommand: async (command, args) => {
        calls.push([command, ...args].join(" "));
        if (command === "git" && args.join(" ") === "rev-parse HEAD") {
          return { stdout: "abc123\n", stderr: "" };
        }
        return { stdout: "Already up to date.\n", stderr: "" };
      },
    });
    assert.deepEqual(calls, ["git rev-parse HEAD", "git pull --ff-only", "git rev-parse HEAD"]);
    assert.equal(result.alreadyUpToDate, true);
    assert.equal(result.installed, false);
    assert.equal(result.built, false);
  });

  it("installs and builds when pull changes the revision", async () => {
    const revisions = ["abc123\n", "def456\n"];
    const calls: string[] = [];
    const result = await runSelfUpdate({
      repoRoot: "repo",
      isGitRepo: () => true,
      execCommand: async (command, args) => {
        calls.push([command, ...args].join(" "));
        if (command === "git" && args.join(" ") === "rev-parse HEAD") {
          return { stdout: revisions.shift() ?? "def456\n", stderr: "" };
        }
        return { stdout: "Fast-forward\n", stderr: "" };
      },
    });
    assert.deepEqual(calls, [
      "git rev-parse HEAD",
      "git pull --ff-only",
      "git rev-parse HEAD",
      "npm install --no-audit --no-fund",
      "npm run build",
    ]);
    assert.equal(result.installed, true);
    assert.equal(result.built, true);
  });

  it("fails clearly when install directory is not a git repo", async () => {
    await assert.rejects(
      () => runSelfUpdate({ repoRoot: "not-a-repo", isGitRepo: () => false }),
      /not a git repo/i,
    );
  });

  it("fails when git pull exits non-zero even if HEAD is unchanged", async () => {
    // Open/locked files on Windows leave HEAD alone and still fail the pull.
    // ok:true + alreadyUpToDate must not mask that failure.
    await assert.rejects(
      () =>
        runSelfUpdate({
          repoRoot: "repo",
          isGitRepo: () => true,
          execCommand: async (command, args) => {
            if (command === "git" && args.join(" ") === "rev-parse HEAD") {
              return { stdout: "abc123\n", stderr: "", status: 0 };
            }
            if (command === "git" && args[0] === "pull") {
              return {
                stdout: "",
                stderr: "error: unable to unlink old 'dist/sd.js': Invalid argument",
                status: 1,
              };
            }
            return { stdout: "", stderr: "", status: 0 };
          },
        }),
      /unable to unlink old 'dist\/sd\.js'|git pull/i,
    );
  });

  it("fails when npm install exits non-zero after a successful pull", async () => {
    const revisions = ["abc123\n", "def456\n"];
    await assert.rejects(
      () =>
        runSelfUpdate({
          repoRoot: "repo",
          isGitRepo: () => true,
          execCommand: async (command, args) => {
            if (command === "git" && args.join(" ") === "rev-parse HEAD") {
              return { stdout: revisions.shift() ?? "def456\n", stderr: "", status: 0 };
            }
            if (command === "git" && args[0] === "pull") {
              return { stdout: "Fast-forward\n", stderr: "", status: 0 };
            }
            if (command === "npm" && args[0] === "install") {
              return {
                stdout: "",
                stderr: "npm ERR! EBUSY: resource busy or locked",
                status: 1,
              };
            }
            return { stdout: "", stderr: "", status: 0 };
          },
        }),
      /EBUSY|npm install/i,
    );
  });

  it("emits ok:false when git pull fails with unchanged HEAD", async () => {
    const prevExit = process.exitCode;
    process.exitCode = undefined;
    try {
      const out = await captureStdout(() =>
        updateCommand({
          repoRoot: "repo",
          isGitRepo: () => true,
          execCommand: async (command, args) => {
            if (command === "git" && args.join(" ") === "rev-parse HEAD") {
              return { stdout: "abc123\n", stderr: "", status: 0 };
            }
            if (command === "git" && args[0] === "pull") {
              return {
                stdout: "",
                stderr: "error: unable to unlink old 'dist/sd.js': Invalid argument",
                status: 1,
              };
            }
            return { stdout: "", stderr: "", status: 0 };
          },
        }),
      );
      const parsed = JSON.parse(out);
      assert.equal(parsed.ok, false);
      assert.equal(parsed.command, "update");
      assert.match(String(parsed.hint ?? parsed.error ?? ""), /unable to unlink|git pull/i);
      assert.equal(process.exitCode, 1);
    } finally {
      process.exitCode = prevExit;
    }
  });

  it("recognizes legacy git no-change output", () => {
    assert.equal(gitPullMadeNoChanges("Already up-to-date."), true);
    assert.equal(gitPullMadeNoChanges("Fast-forward"), false);
  });

  it("emits a JSON envelope (soda is JSON-only)", async () => {
    const out = await captureStdout(() => updateCommand(upToDateDeps));
    const parsed = JSON.parse(out);
    assert.equal(parsed.ok, true);
    assert.equal(parsed.command, "update");
    assert.equal(parsed.data.alreadyUpToDate, true);
  });
});
