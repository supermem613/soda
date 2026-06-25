import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();
const sleep = (ms: number) => new Promise((res) => setTimeout(res, ms));

async function pollUntil(pred: () => boolean, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (pred()) {
      return true;
    }
    await sleep(25);
  }
  return pred();
}

interface PromptEnvelope {
  ok: boolean;
  command: string;
  data: [PromptRecord];
}

interface PromptRecord {
  kind: string;
  branch: string;
  stream: string;
  head: string;
  upstream: string;
  ahead: number;
  behind: number;
  clean: boolean;
  changelists: number;
  defaultOpened: number;
  opened: number;
  added: number;
  changed: number;
  deleted: number;
  conflicts: number;
  shelves: number;
}

function parsePrompt(stdout: string): PromptRecord {
  const js = JSON.parse(stdout) as PromptEnvelope;
  assert.equal(js.ok, true);
  assert.equal(js.command, "prompt");
  return js.data[0];
}

describe("prompt / shell integration summary", () => {
  it("reports a compact soda-native prompt schema", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const rec = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      assert.deepEqual(Object.keys(rec), [
        "kind",
        "branch",
        "stream",
        "head",
        "upstream",
        "ahead",
        "behind",
        "clean",
        "changelists",
        "defaultOpened",
        "opened",
        "added",
        "changed",
        "deleted",
        "conflicts",
        "shelves",
      ]);
      assert.deepEqual(
        {
          kind: rec.kind,
          branch: rec.branch,
          stream: rec.stream,
          clean: rec.clean,
          changelists: rec.changelists,
          defaultOpened: rec.defaultOpened,
          opened: rec.opened,
          added: rec.added,
          changed: rec.changed,
          deleted: rec.deleted,
          conflicts: rec.conflicts,
          shelves: rec.shelves,
        },
        {
          kind: "prompt",
          branch: "main",
          stream: "default",
          clean: true,
          changelists: 0,
          defaultOpened: 0,
          opened: 0,
          added: 0,
          changed: 0,
          deleted: 0,
          conflicts: 0,
          shelves: 0,
        },
      );
      assert.match(rec.head, /^[0-9a-f]{40,64}$/);
    } finally {
      r.destroy();
    }
  });

  it("recomputes prompt data on every invocation", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const clean = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      assert.equal(clean.clean, true);

      r.writeFile("a.txt", "a2\n");

      const current = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      assert.equal(current.clean, false);
      assert.ok(current.opened > 0, "prompt should surface opened files");
      assert.ok(current.changed > 0, "prompt should surface changed files");
    } finally {
      r.destroy();
    }
  });

  it("preserves pending workspace state while reading worktree changes", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.runSd(["change", "kept"]).status, 0);
      const pendingBefore = fs.readFileSync(r.workspacePendingPath(), "utf8");
      r.writeFile("a.txt", "a2\n");
      const rec = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      const pendingAfter = fs.readFileSync(r.workspacePendingPath(), "utf8");

      assert.equal(rec.opened, 1);
      assert.equal(rec.changed, 1);
      assert.equal(pendingAfter, pendingBefore);
    } finally {
      r.destroy();
    }
  });

  it("ignores stale default auto entries without mutating pending state", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.open("edit", ["a.txt"], { content: "a2\n" }).status, 0);
      const pendingBefore = fs.readFileSync(r.workspacePendingPath(), "utf8");

      r.runGit(["checkout", "--", "a.txt"]);

      const rec = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      const pendingAfter = fs.readFileSync(r.workspacePendingPath(), "utf8");

      assert.equal(rec.clean, true);
      assert.equal(rec.opened, 0);
      assert.equal(rec.changed, 0);
      assert.equal(pendingAfter, pendingBefore);
    } finally {
      r.destroy();
    }
  });

  it("reports compact soda file action counts and active changelists", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["edit.txt", "old\n", "first"], ["delete.txt", "old\n", "second"]] });
    try {
      r.writeFile("edit.txt", "new\n");
      r.writeFile("add.txt", "new\n");
      fs.rmSync(r.abs("delete.txt"), { force: true });

      const rec = parsePrompt(r.runSdRaw(["prompt"]).stdout);

      assert.equal(rec.clean, false);
      assert.equal(rec.changelists, 1);
      assert.equal(rec.defaultOpened, 3);
      assert.equal(rec.opened, 3);
      assert.equal(rec.added, 1);
      assert.equal(rec.changed, 1);
      assert.equal(rec.deleted, 1);
    } finally {
      r.destroy();
    }
  });

  it("collapses stale index delete plus worktree add for the same path into one edit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("a.txt", "a2\n");
      const removed = r.runGit(["update-index", "--force-remove", "a.txt"]);
      assert.equal(removed.status, 0, removed.stderr);
      assert.match(r.runGit(["status", "--porcelain=v1", "--", "a.txt"]).stdout, /D.*a\.txt[\s\S]*\?\?.*a\.txt/);

      const rec = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      assert.equal(rec.opened, 1);
      assert.equal(rec.added, 0);
      assert.equal(rec.changed, 1);
      assert.equal(rec.deleted, 0);

      const opened = JSON.parse(r.runSd(["opened"]).stdout) as { data: Array<Record<string, unknown>> };
      const openedFiles = opened.data.filter((row) => row.kind === "file");
      assert.equal(openedFiles.length, 1);
      assert.equal(openedFiles[0].action, "edit");
    } finally {
      r.destroy();
    }
  });

  it("does not show submitted files as opened after observing submit's new HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    let release: (() => void) | null = null;
    let submitDone: Promise<number | null> | null = null;
    try {
      r.open("edit", ["a.txt"], { content: "b\n" });
      assert.equal(r.runSd(["change", "prompt-submit"]).status, 0);
      assert.equal(r.runSd(["reopen", "-c", "prompt-submit", "a.txt"]).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      const submit = r.spawnSdRaw(["submit", "-c", "prompt-submit", "-d", "commit a"]);
      submit.stdout?.resume();
      submit.stderr?.resume();
      submitDone = new Promise((resolve) => submit.once("close", (code) => resolve(code)));

      assert.ok(
        await pollUntil(() => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead, 20_000),
        "submit committed and reached the barrier",
      );
      let promptReturnedBeforeRelease = false;
      const promptDone = r.runSdAsync(["prompt"]).then((out) => {
        promptReturnedBeforeRelease = release !== null;
        return out;
      });
      await pollUntil(() => promptReturnedBeforeRelease, 5_000);

      release();
      release = null;
      const prompt = await promptDone;
      assert.equal(prompt.status, 0, prompt.stderr);
      const rec = parsePrompt(prompt.stdout);
      assert.notEqual(rec.head, beforeHead, "prompt observed the new submit commit");
      assert.equal(rec.opened, 0, `prompt must not show submitted files as opened: ${JSON.stringify(rec)}`);

      assert.equal(await submitDone, 0, "submit exited cleanly");
    } finally {
      if (release) {
        release();
      }
      if (submitDone) {
        await submitDone;
      }
      r.destroy();
    }
  });

  it("rejects removed prompt cache flags", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      for (const flag of ["--refresh", "--no-cache"]) {
        const out = r.runSdRaw(["prompt", flag]);
        assert.notEqual(out.status, 0, `${flag} should be rejected`);
        assert.match(out.stdout + out.stderr, new RegExp(flag.replace("-", "\\-")));
      }
    } finally {
      r.destroy();
    }
  });
});
