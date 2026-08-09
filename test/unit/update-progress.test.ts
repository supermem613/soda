import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runSelfUpdate } from "../../src/commands/update.js";
import type { ProgressEvent } from "../../src/cli/progress.js";

describe("update progress", () => {
  it("emits progress for pull when already up to date", async () => {
    const events: ProgressEvent[] = [];
    await runSelfUpdate({
      repoRoot: "repo",
      isGitRepo: () => true,
      onProgress: (event) => {
        events.push(event);
      },
      execCommand: async (command, args) => {
        if (command === "git" && args.join(" ") === "rev-parse HEAD") {
          return { stdout: "abc123\n", stderr: "" };
        }
        return { stdout: "Already up to date.\n", stderr: "" };
      },
    });

    assert.ok(
      events.some((e) => e.command === "update" && e.phase === "fetch" && /pulling/i.test(e.message)),
      `expected fetch/pulling progress; got ${JSON.stringify(events)}`,
    );
  });

  it("emits progress for pull, install, and build when revision advances", async () => {
    const events: ProgressEvent[] = [];
    const revisions = ["abc123\n", "def456\n"];
    await runSelfUpdate({
      repoRoot: "repo",
      isGitRepo: () => true,
      onProgress: (event) => {
        events.push(event);
      },
      execCommand: async (command, args) => {
        if (command === "git" && args.join(" ") === "rev-parse HEAD") {
          return { stdout: revisions.shift() ?? "def456\n", stderr: "" };
        }
        return { stdout: "Fast-forward\n", stderr: "" };
      },
    });

    const messages = events.map((e) => `${e.phase}:${e.message}`);
    assert.ok(
      events.some((e) => e.command === "update" && e.phase === "fetch" && /pulling/i.test(e.message)),
      `missing pull progress: ${messages.join(" | ")}`,
    );
    assert.ok(
      events.some((e) => e.command === "update" && e.phase === "install" && /install/i.test(e.message)),
      `missing install progress: ${messages.join(" | ")}`,
    );
    assert.ok(
      events.some((e) => e.command === "update" && e.phase === "build" && /build/i.test(e.message)),
      `missing build progress: ${messages.join(" | ")}`,
    );
  });
});
