// sd conflicts / sd resolve — the first-class surface for carried conflicts.
// `sd conflicts` reads the structured conflicts store; `sd resolve` clears a
// conflict once the user has reconciled the file.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

/** Produce a single edit/edit carried conflict on conf.txt and stay on the stream. */
function makeConflict(r: TestRepo): void {
  r.runSd(["stream", "feature-x"]);
  r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  assert.equal(r.runSd(["submit", "-d", "stream edit"]).status, 0);

  r.runSd(["stream", "default"]);
  r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  assert.equal(r.runSd(["submit", "-d", "main edit"]).status, 0);

  r.runSd(["stream", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
  const pull = r.runSdRaw(["pull"]);
  assert.equal(pull.status, 0, pull.stderr);
}

describe("sd conflicts", () => {
  it("lists the structured carried conflicts as JSON", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const out = r.runSdRaw(["conflicts"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        ok: boolean;
        command: string;
        data: Array<{ path?: string; cl?: string; base?: boolean; ours?: boolean; theirs?: boolean }>;
      };
      assert.equal(js.ok, true);
      assert.equal(js.command, "conflicts");
      const rec = js.data.find((d) => d.path === "conf.txt");
      assert.ok(rec, "conf.txt is listed as a conflict");
      assert.equal(rec!.cl, "default");
      assert.equal(rec!.ours, true, "our side is present");
      assert.equal(rec!.theirs, true, "their side is present");
    } finally {
      r.destroy();
    }
  });

  it("reports every owning changelist of a chunk-split conflicted file, not just the first seen", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"], ["other.txt", "x\n", "c2"]] });
    try {
      // Stream with a disjoint commit.
      r.runSd(["stream", "feature-x"]);
      r.open("edit", ["other.txt"], { content: "x2\n" });
      assert.equal(r.runSd(["submit", "-d", "stream edit"]).status, 0);

      // Default changes m.txt's first line (will conflict with our line-1 edit).
      r.runSd(["stream", "default"]);
      r.open("edit", ["m.txt"], { content: "MAIN1\nb\nc\nd\ne\n" });
      assert.equal(r.runSd(["submit", "-d", "main edit"]).status, 0);

      // Back on the stream: edit two regions of m.txt and split them across CLs.
      r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "MINE1\nb\nc\nd\nE\n");
      assert.equal(r.runSd(["change", "feat"]).status, 0);
      assert.equal(r.runSd(["chunk", "-c", "feat", "m.txt:5-5"]).status, 0);

      assert.equal(r.runSdRaw(["pull"]).status, 0);

      const js = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as {
        data: Array<{ path?: string; cl?: string | string[] }>;
      };
      const rec = js.data.find((d) => d.path === "m.txt");
      assert.ok(rec, "m.txt is listed as a conflict");
      const owners = ([] as string[]).concat(rec!.cl ?? []);
      assert.ok(owners.includes("default"), `default owner reported: ${JSON.stringify(rec)}`);
      assert.ok(owners.includes("feat"), `feat owner reported: ${JSON.stringify(rec)}`);
    } finally {
      r.destroy();
    }
  });

  it("reports the live owning changelist after a reopen, not the stale recorded one", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      assert.equal(r.runSd(["change", "feat"]).status, 0);
      assert.equal(r.runSd(["reopen", "-c", "feat", "conf.txt"]).status, 0);

      const js = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as {
        data: Array<{ path?: string; cl?: string | string[] }>;
      };
      const rec = js.data.find((d) => d.path === "conf.txt");
      assert.ok(rec, "conf.txt still listed as a conflict");
      const owners = ([] as string[]).concat(rec!.cl ?? []);
      assert.ok(owners.includes("feat"), `live owner feat reported: ${JSON.stringify(rec)}`);
      assert.ok(!owners.includes("default"), `stale owner default not reported: ${JSON.stringify(rec)}`);
    } finally {
      r.destroy();
    }
  });

  it("returns an empty list when there are no conflicts", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const out = r.runSdRaw(["conflicts"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as { ok: boolean; command: string; data: unknown[] };
      assert.equal(js.ok, true);
      assert.equal(js.command, "conflicts");
      assert.deepEqual(js.data, []);
    } finally {
      r.destroy();
    }
  });
});

describe("sd status / sd opened surface carried conflicts", () => {
  it("sd status flags a carried conflict inline and counts it in the summary", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const out = r.runSdRaw(["status"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        data: Array<{ kind?: string; path?: string; cl?: string; conflicts?: number }>;
      };
      const summary = js.data.find((d) => d.kind === "branch");
      assert.ok(summary, "branch summary present");
      assert.equal(summary!.conflicts, 1, "summary counts the carried conflict");
      const rec = js.data.find((d) => d.kind === "conflict" && d.path === "conf.txt");
      assert.ok(rec, "conf.txt surfaced as a conflict record in sd status");
      assert.equal(rec!.cl, "default", "owning changelist reported");
    } finally {
      r.destroy();
    }
  });

  it("sd opened flags a carried conflict inline", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const out = r.runSdRaw(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        data: Array<{ kind?: string; path?: string; cl?: string }>;
      };
      const rec = js.data.find((d) => d.kind === "conflict" && d.path === "conf.txt");
      assert.ok(rec, "conf.txt surfaced as a conflict record in sd opened");
      assert.equal(rec!.cl, "default", "owning changelist reported");
    } finally {
      r.destroy();
    }
  });

  it("sd status is not clean while a carried conflict outlives its opened entry", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // Resolve the file content back to HEAD by hand, but do NOT run `sd resolve`.
      // Auto-discovery drops conf.txt from pending (it now matches HEAD), yet the
      // carried conflict record remains until `sd resolve`.
      const headContent = r.runGit(["show", "HEAD:conf.txt"]).stdout;
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), headContent);

      const js = JSON.parse(r.runSdRaw(["status"]).stdout) as {
        data: Array<{ kind?: string; path?: string; clean?: boolean; conflicts?: number }>;
      };
      const summary = js.data.find((d) => d.kind === "branch");
      assert.ok(summary, "branch summary present");
      assert.equal(summary!.conflicts, 1, "carried conflict still recorded");
      assert.equal(summary!.clean, false, "an unresolved carried conflict means the tree is not clean");
      assert.ok(
        js.data.find((d) => d.kind === "conflict" && d.path === "conf.txt"),
        "conf.txt still surfaced as a conflict",
      );
    } finally {
      r.destroy();
    }
  });

  it("sd opened -c <cl> surfaces a conflict under the CL it was reopened into, not its stale owner", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // Move the conflicted file into a new changelist after the conflict was
      // recorded. The stored owner (default) is now stale; the live owner is feat.
      assert.equal(r.runSd(["change", "feat"]).status, 0);
      assert.equal(r.runSd(["reopen", "-c", "feat", "conf.txt"]).status, 0);

      const scoped = JSON.parse(r.runSdRaw(["opened", "-c", "feat"]).stdout) as {
        data: Array<{ kind?: string; path?: string; cl?: string }>;
      };
      const rec = scoped.data.find((d) => d.kind === "conflict" && d.path === "conf.txt");
      assert.ok(rec, "conflict surfaced under its live owning CL feat");

      const status = JSON.parse(r.runSdRaw(["status"]).stdout) as {
        data: Array<{ kind?: string; path?: string; cl?: string }>;
      };
      const srec = status.data.find((d) => d.kind === "conflict" && d.path === "conf.txt");
      assert.ok(srec, "status surfaces the conflict");
      assert.equal(srec!.cl, "feat", "status reports the live owning CL, not the stale one");
    } finally {
      r.destroy();
    }
  });
});

describe("sd submit refuses carried conflicts", () => {
  it("refuses to submit a file whose worktree still holds conflict markers", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // conf.txt is on feature-x with markers, owned by default CL.
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const res = r.runSdRaw(["submit", "-d", "should be refused"]);
      assert.notEqual(res.status, 0, "submit must fail while a carried conflict is unresolved");
      assert.match(JSON.parse(res.stdout).error, /conflict|resolve/i);

      // The commit must NOT have happened: HEAD is unchanged and the conflict
      // remains, so no `<<<<<<<` marker text was ever written into history.
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), headBefore, "HEAD did not advance");
      const conflicts = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] };
      assert.notEqual(conflicts.data.length, 0, "the conflict is still recorded");
    } finally {
      r.destroy();
    }
  });

  it("refuses to submit a hand-resolved file until sd resolve clears the record", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // User edits the markers away but forgets `sd resolve`, so the structured
      // conflict record still exists. Submit must not silently finalize and
      // orphan that record.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "HANDFIXED\n");
      const res = r.runSdRaw(["submit", "-d", "hand resolved but not sd resolve"]);
      assert.notEqual(res.status, 0, "submit must fail while the conflict record survives");
      assert.match(JSON.parse(res.stdout).error, /conflict|resolve/i);
    } finally {
      r.destroy();
    }
  });

  it("submits normally once sd resolve has cleared the conflict", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");
      assert.equal(r.runSdRaw(["resolve", "conf.txt"]).status, 0);

      const res = r.runSdRaw(["submit", "-d", "resolved then submitted"]);
      assert.equal(res.status, 0, res.stderr);
      assert.equal(r.runGit(["show", "HEAD:conf.txt"]).stdout, "RESOLVED\n", "the resolved bytes are committed");
    } finally {
      r.destroy();
    }
  });
});

describe("sd pack / sd shelve refuse carried conflicts", () => {
  it("sd pack refuses a CL holding an unresolved carried conflict", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const res = r.runSdRaw(["pack", "default", "-o", path.join(r.cwd, "out.dpk")]);
      assert.notEqual(res.status, 0, "pack must refuse while a carried conflict is unresolved");
      const env = JSON.parse(res.stdout) as { error: string; hint?: string };
      assert.match(env.error, /cannot pack/i, "error names the pack operation the user ran");
      assert.match(env.error, /conf\.txt/, "error names the conflicted file");
      assert.match(`${env.error} ${env.hint ?? ""}`, /sd resolve/, "next step points at sd resolve");
      assert.equal(fs.existsSync(path.join(r.cwd, "out.dpk")), false, "no artifact was written");
    } finally {
      r.destroy();
    }
  });

  it("sd shelve refuses a CL holding an unresolved carried conflict", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const res = r.runSdRaw(["shelve"]);
      assert.notEqual(res.status, 0, "shelve must refuse while a carried conflict is unresolved");
      const env = JSON.parse(res.stdout) as { error: string; hint?: string };
      assert.match(env.error, /cannot shelve/i, "error names the shelve operation the user ran, not pack");
      assert.doesNotMatch(env.error, /cannot pack/i, "shelve error must not say pack");
      assert.match(`${env.error} ${env.hint ?? ""}`, /sd resolve/, "next step points at sd resolve");
    } finally {
      r.destroy();
    }
  });

  it("sd pack succeeds once sd resolve has cleared the conflict", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");
      assert.equal(r.runSdRaw(["resolve", "conf.txt"]).status, 0);
      const out = path.join(r.cwd, "out.dpk");
      const res = r.runSdRaw(["pack", "default", "-o", out]);
      assert.equal(res.status, 0, res.stderr);
      assert.equal(fs.existsSync(out), true, "artifact written after resolve");
    } finally {
      r.destroy();
    }
  });
});

describe("sd resolve", () => {
  it("clears a conflict once the user has removed the markers", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // The user reconciles the file by hand (removes the markers).
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");

      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, res.stderr);

      const conflicts = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "the conflict is cleared after resolve");
    } finally {
      r.destroy();
    }
  });

  it("refuses to resolve a file that still contains conflict markers", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.notEqual(res.status, 0, "resolving an unresolved file must fail");
      assert.match(JSON.parse(res.stdout).error, /marker/i);
    } finally {
      r.destroy();
    }
  });

  it("errors when the path has no recorded conflict", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const res = r.runSdRaw(["resolve", "a.txt"]);
      assert.notEqual(res.status, 0);
      assert.match(JSON.parse(res.stdout).error, /no carried conflict|no conflict/i);
    } finally {
      r.destroy();
    }
  });
});
