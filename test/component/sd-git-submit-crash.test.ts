import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

type JsonRecord = JsonObject;

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const parsed = /* SAFETY: asserted as { data: { changelists?: Array<{ cl: string; files?: JsonRecord[] }> }; }. */ JSON.parse(res.stdout) as {
    data: { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  };
  return (parsed.data.changelists ?? []).flatMap((cl) =>
    (cl.files ?? []).map((file) => ({ ...file, cl: cl.cl })),
  );
}

function pendingHasFile(r: TestRepo, rel: string): boolean {
  return Object.values(r.readPending().changelists).some((changelist) =>
    changelist.files.some((file) => file.workspacePath.endsWith(path.join("", rel))),
  );
}

async function openInCl(r: TestRepo, cl: string, rel: string, content: string): Promise<void> {
  r.writeFile(rel, content);
  assert.equal((await r.runSd(["change", cl])).status, 0);
  const assigned = await r.runSd(["assign", "-c", cl, rel]);
  assert.equal(assigned.status, 0, assigned.stderr || assigned.stdout);
}

function commitWorktreeFile(r: TestRepo, rel: string, message: string): void {
  const add = r.runGit(["add", rel]);
  assert.equal(add.status, 0, add.stderr);
  const commit = r.runGit(["commit", "-qm", message]);
  assert.equal(commit.status, 0, commit.stderr);
}

function movePendingEntryToCl(r: TestRepo, targetCl: string, rel: string): void {
  const pending = /* SAFETY: asserted as { version: 2; changelists: Record<string, { description: string; files: JsonRecord[]; createdAt: string; updatedAt: string }>; chunkOwnership?: Record<string, unknown[]>; }. */ r.readPending() as {
    version: 2;
    changelists: Record<string, { description: string; files: JsonRecord[]; createdAt: string; updatedAt: string }>;
    chunkOwnership?: Record<string, unknown[]>;
  };
  const now = new Date().toISOString();
  let moved: JsonRecord | undefined;
  for (const changelist of Object.values(pending.changelists)) {
    const kept: JsonRecord[] = [];
    for (const file of changelist.files) {
      if (isRuntimeString(file.workspacePath) && file.workspacePath.endsWith(path.join("", rel))) {
        moved = file;
      } else {
        kept.push(file);
      }
    }
    changelist.files = kept;
    changelist.updatedAt = now;
  }
  assert.ok(moved, `expected ${rel} to be opened before stale-state rewrite`);
  pending.changelists[targetCl] = {
    description: "",
    files: [moved],
    createdAt: now,
    updatedAt: now,
  };
  r.writePendingRaw(`${JSON.stringify(pending, null, 2)}\n`);
}

async function triggerMutation(r: TestRepo): Promise<void> {
  const result = await r.runSd(["change", `heal-trigger-${Date.now()}`]);
  assert.equal(result.status, 0, result.stderr || result.stdout);
}

describe("submit cleanup recovery from durable-commit stale pending state", () => {
  it("self-heals a committed-but-uncleaned changelist on the next mutating command", async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    try {
      await openInCl(r, "cl1", "m.txt", "v2\n");
      commitWorktreeFile(r, "m.txt", "commit m");

      assert.ok(pendingHasFile(r, "m.txt"), "precondition: stale pending entry exists");

      await triggerMutation(r);

      const ghost = openedFiles(await r.runSdRaw(["opened"])).find((file) => file.path === "m.txt");
      assert.equal(ghost, undefined, "m.txt must not stay opened after the next mutating command");
    } finally {
      r.destroy();
    }
  });

  it("prunes a stale entry that moved changelists after the durable commit", async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    try {
      await openInCl(r, "cl1", "m.txt", "v2\n");
      commitWorktreeFile(r, "m.txt", "commit m");
      movePendingEntryToCl(r, "cl2", "m.txt");

      await triggerMutation(r);

      const ghost = openedFiles(await r.runSdRaw(["opened"])).find((file) => file.path === "m.txt");
      assert.equal(ghost, undefined, "consumed file must not stay opened after moving changelists");
    } finally {
      r.destroy();
    }
  });

  it("prunes a split file when HEAD contains the whole pending post-image", async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\n", "c1"]] });
    try {
      r.writeFile("m.txt", "A\nB\nC\n");
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      const chunked = await r.runSd(["chunk", "-c", "cl1", "m.txt:1-3"]);
      assert.equal(chunked.status, 0, chunked.stderr || chunked.stdout);
      commitWorktreeFile(r, "m.txt", "commit all chunks");

      await triggerMutation(r);

      const ghost = openedFiles(await r.runSdRaw(["opened"])).find((file) => file.path === "m.txt");
      assert.equal(ghost, undefined, "fully consumed split-file work must not stay opened");
    } finally {
      r.destroy();
    }
  });

  it("keeps a file re-edited after the durable commit", async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    try {
      await openInCl(r, "cl1", "m.txt", "v2\n");
      commitWorktreeFile(r, "m.txt", "commit v2");
      movePendingEntryToCl(r, "cl2", "m.txt");
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "v3\n");

      await triggerMutation(r);

      const entry = openedFiles(await r.runSdRaw(["opened"])).find((file) => file.path === "m.txt");
      assert.ok(entry, "the re-edited file must stay opened");
      assert.equal(fs.readFileSync(path.join(r.cwd, "m.txt"), "utf8"), "v3\n", "new content preserved");
    } finally {
      r.destroy();
    }
  });
});
