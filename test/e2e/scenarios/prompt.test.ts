import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface PromptEnvelope {
  ok: boolean;
  command: string;
  data: [PromptRecord];
}

interface PromptRecord {
  schemaVersion: number;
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
  cache: string;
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
      const rec = parsePrompt(r.runSdRaw(["prompt", "--no-cache"]).stdout);
      assert.equal(rec.schemaVersion, 1);
      assert.equal(rec.kind, "prompt");
      assert.equal(rec.branch, "main");
      assert.equal(rec.stream, "default");
      assert.equal(rec.clean, true);
      assert.equal(rec.changelists, 0);
      assert.equal(rec.defaultOpened, 0);
      assert.equal(rec.opened, 0);
      assert.equal(rec.added, 0);
      assert.equal(rec.changed, 0);
      assert.equal(rec.deleted, 0);
      assert.equal(rec.conflicts, 0);
      assert.equal(rec.shelves, 0);
      assert.equal(rec.cache, "bypass");
      assert.match(rec.head, /^[0-9a-f]{40,64}$/);
    } finally {
      r.destroy();
    }
  });

  it("serves cached prompt data until refresh updates it", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const refreshed = parsePrompt(r.runSdRaw(["prompt", "--refresh"]).stdout);
      assert.equal(refreshed.cache, "refresh");
      assert.equal(refreshed.clean, true);

      r.writeFile("a.txt", "a2\n");

      const cached = parsePrompt(r.runSdRaw(["prompt"]).stdout);
      assert.equal(cached.cache, "hit");
      assert.equal(cached.clean, true);

      const current = parsePrompt(r.runSdRaw(["prompt", "--refresh"]).stdout);
      assert.equal(current.cache, "refresh");
      assert.equal(current.clean, false);
      assert.ok(current.opened > 0, "refresh should surface opened files");
      assert.ok(current.changed > 0, "refresh should surface changed files");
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
      const rec = parsePrompt(r.runSdRaw(["prompt", "--no-cache"]).stdout);
      const pendingAfter = fs.readFileSync(r.workspacePendingPath(), "utf8");

      assert.equal(rec.cache, "bypass");
      assert.equal(rec.opened, 1);
      assert.equal(rec.changed, 1);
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

      const rec = parsePrompt(r.runSdRaw(["prompt", "--refresh"]).stdout);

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

  it("writes prompt cache under the worktree workspace state", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      parsePrompt(r.runSdRaw(["prompt", "--refresh"]).stdout);
      const cachePath = path.join(r.workspaceWorktreeDir(), "prompt-cache.json");
      const cache = JSON.parse(fs.readFileSync(cachePath, "utf8")) as {
        version: number;
        view: { kind: string; schemaVersion: number };
      };
      assert.equal(cache.version, 1);
      assert.equal(cache.view.schemaVersion, 1);
      assert.equal(cache.view.kind, "prompt");
    } finally {
      r.destroy();
    }
  });
});
