// E2E scenarios for the Phase 5 git-wrapper daily-loop verbs:
//   sd status  — unified working-tree + changelist view
//
// These let soda be a full git wrapper for the daily loop so you never drop to
// raw `git` for routine navigation. soda is JSON-only, so output assertions
// parse the JSON envelope.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface StatusData {
  summary: Record<string, string | number | boolean | string[] | null>;
  files: Array<Record<string, string | number | boolean>>;
  conflicts: Array<{ path: string; cls: string[] }>;
}

function parseStatus(stdout: string): { ok: boolean; command: string; data: StatusData } {
  return JSON.parse(stdout) as { ok: boolean; command: string; data: StatusData };
}

describe("status / unified working-tree + CL view", () => {
  it("reports the branch and a clean local snapshot", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const js = parseStatus((await r.runSdRaw(["status"])).stdout);
      assert.equal(js.ok, true);
      assert.equal(js.command, "status");
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.branch, "main");
      assert.equal(summary.clean, true);
      assert.equal(summary.opened, 0);
      assert.equal(summary.added, 0);
      assert.equal(summary.changed, 0);
      assert.equal(summary.deleted, 0);
      assert.equal(summary.changelists, 0);
      assert.equal(summary.defaultOpened, 0);
      assert.equal(typeof summary.snapshotToken, "string");
      assert.notEqual(summary.snapshotToken, "");
    } finally {
      r.destroy();
    }
  });

  it("lists an external edit under the default changelist without mutating pending state", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.runSd(["change", "kept"])).status, 0);
      const pendingBefore = r.readFile(".sd/worktrees/main/pending.json");
      r.writeFile("a.txt", "a2\n");
      const js = parseStatus((await r.runSdRaw(["status"])).stdout);
      const pendingAfter = r.readFile(".sd/worktrees/main/pending.json");

      assert.equal(pendingAfter, pendingBefore, "status must not mutate pending.json");
      assert.equal(js.ok, true);
      assert.equal(js.command, "status");
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.branch, "main");
      assert.equal(summary.clean, false);
      assert.equal(summary.opened, 1);
      assert.equal(summary.changed, 1);
      assert.equal(summary.defaultOpened, 1);
      const file = js.data.files.find((f) => f.path === "a.txt");
      assert.ok(file, "expected a file record");
      assert.equal(file.cl, "default");
      assert.equal(file.action, "edit");
      assert.equal(file.path, "a.txt");
    } finally {
      r.destroy();
    }
  });

  it("ignores stale default auto entries without mutating pending state", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.open("edit", ["a.txt"], { content: "a2\n" })).status, 0);
      const pendingBefore = r.readFile(".sd/worktrees/main/pending.json");

      r.runGit(["checkout", "--", "a.txt"]);

      const js = parseStatus((await r.runSdRaw(["status"])).stdout);
      const pendingAfter = r.readFile(".sd/worktrees/main/pending.json");
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.clean, true);
      assert.equal(summary.opened, 0);
      assert.equal(summary.changed, 0);
      assert.equal(pendingAfter, pendingBefore, "status must not prune stale auto entries from pending.json");
    } finally {
      r.destroy();
    }
  });

  it("collapses stale index delete plus worktree add for the same path into one edit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("a.txt", "a2\n");
      const removed = r.runGit(["update-index", "--force-remove", "a.txt"]);
      assert.equal(removed.status, 0, removed.stderr);

      const js = parseStatus((await r.runSdRaw(["status"])).stdout);
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.opened, 1);
      assert.equal(summary.added, 0);
      assert.equal(summary.changed, 1);
      assert.equal(summary.deleted, 0);
      const file = js.data.files.find((f) => f.path === "a.txt");
      assert.ok(file, "expected a.txt file record");
      assert.equal(file.action, "edit");
    } finally {
      r.destroy();
    }
  });

  it("groups a file under its named changelist", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      await r.open("edit", ["a.txt"], { cl: "feat", content: "a2\n" });
      const js = parseStatus((await r.runSdRaw(["status"])).stdout);
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.changelists, 1);
      assert.equal(summary.opened, 1);
      const file = js.data.files.find((f) => f.path === "a.txt");
      assert.ok(file, "expected a.txt file record");
      assert.equal(file.cl, "feat");
    } finally {
      r.destroy();
    }
  });

  it("reports ahead/behind against a tracked upstream", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // Make `main` track a local branch sitting at the first commit, then
      // advance `main` by one commit so it is exactly one ahead.
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/up", baseSha]);
      r.runGit(["config", "branch.main.merge", "refs/heads/up"]);
      r.externalCommit("b.txt", "b\n", "second");
      const js = parseStatus((await r.runSdRaw(["status"])).stdout);
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.upstream, "up");
      assert.equal(summary.ahead, 1);
      assert.equal(summary.behind, 0);
    } finally {
      r.destroy();
    }
  });
});
