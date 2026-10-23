// opened/chunks display of per-chunk ownership: a chunk-split file shows which
// worktree lines each changelist owns. status deliberately stays lightweight.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

interface FileRecord {
  kind?: string;
  path?: string;
  cl?: string;
  chunks?: string;
}

function openedFileRecords(stdout: string): FileRecord[] {
  const data = (/* SAFETY: asserted as { data: { changelists?: Array<{ cl: string; files?: FileRecord[] }> } }. */ JSON.parse(stdout) as { data: { changelists?: Array<{ cl: string; files?: FileRecord[] }> } }).data;
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

function statusFileRecords(stdout: string): FileRecord[] {
  return (/* SAFETY: asserted as { data: { files?: FileRecord[] } }. */ JSON.parse(stdout) as { data: { files?: FileRecord[] } }).data.files ?? [];
}

interface StatusResult {
  data: {
    files?: FileRecord[];
    summary?: { changed?: number };
  };
}

function diffText(stdout: string): string {
  return JSON.stringify(JSON.parse(stdout));
}

describe("chunk-display / opened shows per-chunk line ranges", () => {
  it("annotates each CL's entry with the worktree lines it owns", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0); // B -> cl-a; D stays default

      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      // cl-a owns the line-2 chunk; default owns the line-4 chunk.
      const files = openedFileRecords(out.stdout);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, "2");
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, "4");
    } finally {
      r.destroy();
    }
  });

  it("status omits line ranges to keep the local snapshot lightweight", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      const out = await r.runSd(["status"]);
      assert.equal(out.status, 0, out.stderr);
      const files = statusFileRecords(out.stdout);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, undefined);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, undefined);
    } finally {
      r.destroy();
    }
  });

  it("exposes edited fallback chunks after default submit", async () => {
    const initial = "1\n2\n3\n4\n5\n6\n7\n";
    const afterDefaultSubmit = "1\n2\n3\n4\n5\nF\n7\n";
    const expected = "1\nC\n3\n4\n5\nF\n7\n";
    const r = new TestRepo({ seed: [["f.txt", initial, "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n4\n5\nF\n7\n");
      const a = await r.newCl("cl-a");
      const chunk = await r.runSd(["chunk", "-c", a, "f.txt:2-2"]);
      assert.equal(chunk.status, 0, chunk.stderr || chunk.stdout);

      const submitDefault = await r.runSd(["submit", "-c", "default", "-d", "Commit unassigned fixture changes"]);
      assert.equal(submitDefault.status, 0, submitDefault.stderr || submitDefault.stdout);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, afterDefaultSubmit);

      r.writeFile("f.txt", expected);
      const worktreeBeforeReads = r.readFile("f.txt");

      const summary = await r.runSd(["status", "-s"]);
      assert.equal(summary.status, 0, summary.stderr || summary.stdout);
      // SAFETY: status -s succeeded immediately above, and successful status -s output has data.summary.
      const summaryData = (JSON.parse(summary.stdout) as StatusResult).data;
      assert.equal(summaryData.summary?.changed, 1, "unassigned chunks must be counted as changed");

      const fullStatus = await r.runSd(["status"]);
      assert.equal(fullStatus.status, 0, fullStatus.stderr || fullStatus.stdout);
      assert.ok(
        statusFileRecords(fullStatus.stdout).some((f) => f.path === "f.txt" && f.cl === "default"),
        "full status must expose f.txt under default",
      );
      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);
      assert.ok(
        openedFileRecords(opened.stdout).some((f) => f.path === "f.txt" && f.cl === "default"),
        "opened must expose f.txt under default",
      );
      const openedDefault = await r.runSd(["opened", "-c", "default"]);
      assert.equal(openedDefault.status, 0, openedDefault.stderr || openedDefault.stdout);
      assert.ok(
        openedFileRecords(openedDefault.stdout).some((f) => f.path === "f.txt" && f.cl === "default"),
        "opened -c default must expose f.txt",
      );

      const diff = await r.runSd(["diff"]);
      assert.equal(diff.status, 0, diff.stderr || diff.stdout);
      assert.ok(diffText(diff.stdout).includes("+C"), "diff must contain the real C edit");
      const defaultDiff = await r.runSd(["diff", "-c", "default"]);
      assert.equal(defaultDiff.status, 0, defaultDiff.stderr || defaultDiff.stdout);
      assert.ok(diffText(defaultDiff.stdout).includes("+C"), "diff -c default must contain the real C edit");
      assert.equal(r.readFile("f.txt"), worktreeBeforeReads, "status, opened, and diff reads must preserve the exact worktree content");

      const finalSubmit = await r.runSd(["submit", "-c", "default", "-d", "Commit edited fallback fixture changes"]);
      assert.equal(finalSubmit.status, 0, finalSubmit.stderr || finalSubmit.stdout);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, expected);
    } finally {
      r.destroy();
    }
  });

  it("keeps sibling ownership when a stale chunk falls back to default", async () => {
    const initial = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    const afterDefaultSubmit = "1\n2\n3\n4\n5\n6\n7\nH\n9\n";
    const expected = "1\nB\n3\n4\nE2\n6\n7\nH\n9\n";
    const r = new TestRepo({ seed: [["f.txt", initial, "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n4\nE\n6\n7\nH\n9\n");
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      const chunkA = await r.runSd(["chunk", "-c", a, "f.txt:2-2"]);
      assert.equal(chunkA.status, 0, chunkA.stderr || chunkA.stdout);
      const chunkB = await r.runSd(["chunk", "-c", b, "f.txt:5-5"]);
      assert.equal(chunkB.status, 0, chunkB.stderr || chunkB.stdout);

      const submitDefault = await r.runSd(["submit", "-c", "default", "-d", "Commit unassigned fixture changes"]);
      assert.equal(submitDefault.status, 0, submitDefault.stderr || submitDefault.stdout);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, afterDefaultSubmit);

      r.writeFile("f.txt", "1\nB\n3\n4\nE2\n6\n7\nH\n9\n");
      const worktreeBeforeReads = r.readFile("f.txt");

      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr || status.stdout);
      const statusFiles = statusFileRecords(status.stdout);
      assert.ok(statusFiles.some((f) => f.path === "f.txt" && f.cl === a), "status must retain cl-a's edit");
      assert.ok(statusFiles.some((f) => f.path === "f.txt" && f.cl === "default"), "status must expose the default edit");

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);
      const openedFiles = openedFileRecords(opened.stdout);
      assert.equal(openedFiles.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, "2");
      assert.equal(openedFiles.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, "5");

      const clADiff = await r.runSd(["diff", "-c", a]);
      assert.equal(clADiff.status, 0, clADiff.stderr || clADiff.stdout);
      assert.ok(diffText(clADiff.stdout).includes("+B"), "cl-a diff must contain its B contribution");
      const defaultDiff = await r.runSd(["diff", "-c", "default"]);
      assert.equal(defaultDiff.status, 0, defaultDiff.stderr || defaultDiff.stdout);
      assert.ok(diffText(defaultDiff.stdout).includes("+E2"), "default diff must contain its E2 contribution");
      assert.equal(r.readFile("f.txt"), worktreeBeforeReads, "status, opened, and diff reads must preserve the exact worktree content");

      const submitDefaultAgain = await r.runSd(["submit", "-c", "default", "-d", "Commit edited fallback fixture changes"]);
      assert.equal(submitDefaultAgain.status, 0, submitDefaultAgain.stderr || submitDefaultAgain.stdout);
      const afterDefault = r.runGit(["show", "HEAD:f.txt"]).stdout;
      assert.equal(afterDefault, "1\n2\n3\n4\nE2\n6\n7\nH\n9\n");

      const pending = await r.runSd(["opened", "-c", a]);
      assert.equal(pending.status, 0, pending.stderr || pending.stdout);
      assert.ok(
        openedFileRecords(pending.stdout).some((f) => f.path === "f.txt" && f.cl === a && f.chunks === "2"),
        "cl-a must remain pending with B",
      );
      const submitA = await r.runSd(["submit", "-c", a]);
      assert.equal(submitA.status, 0, submitA.stderr || submitA.stdout);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, expected);
    } finally {
      r.destroy();
    }
  });

});
