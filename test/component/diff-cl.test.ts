import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  action?: string;
  cl?: string;
  commit?: string;
  diff?: string;
  oldPath?: string;
  newPath?: string;
  format?: string;
  additions?: number;
  deletions?: number;
}

function diffData(stdout: string): DiffRecord[] {
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: DiffRecord[] }. */ JSON.parse(stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

function appliedCl(stdout: string): string {
  const payload = /* SAFETY: asserted as { ok: boolean; data: Array<{ cl?: string }> }. */ JSON.parse(stdout) as { ok: boolean; data: Array<{ cl?: string }> };
  assert.equal(payload.ok, true);
  const cl = payload.data[0]?.cl;
  if (!isRuntimeString(cl)) {
    assert.fail("apply output includes a changelist name");
  }
  return cl;
}

async function applyPackedDefault(source: TestRepo, target: TestRepo, fileName: string): Promise<string> {
  const packPath = path.join(source.cwd, fileName);
  const pack = await source.runSd(["pack", "default", "-o", packPath]);
  assert.equal(pack.status, 0, pack.stderr || pack.stdout);
  const apply = await target.runSd(["apply", packPath]);
  assert.equal(apply.status, 0, apply.stderr || apply.stdout);
  return appliedCl(apply.stdout);
}

describe("sd diff changelist scope", () => {
  it("sd diff -c <cl> diffs only files opened in that changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"], ["b.txt", "b1\n", "b"]] });
    try {
      const cl = await r.newCl("review a only");

      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      r.writeFile("b.txt", "b2\n");

      const out = await r.runSd(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      const files = diffData(out.stdout).filter((d) => d.kind === "file");
      assert.equal(files.length, 1);
      assert.equal(files[0].cl, cl);
      assert.equal(files[0].path, "a.txt");
    } finally {
      r.destroy();
    }
  });

  it("sd diff -c <submitted-sha> emits canonical committed bundle records", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      const cl = await r.newCl("submitted a");
      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);
      const submit = await r.runSd(["submit", "-c", cl, "-d", "submitted a"]);
      assert.equal(submit.status, 0, submit.stderr);
      const sha = (/* SAFETY: asserted as { data: Array<{ submittedChange: string }> }. */ JSON.parse(submit.stdout) as { data: Array<{ submittedChange: string }> }).data[0].submittedChange;

      const out = await r.runSdRaw(["diff", "-c", sha]);
      assert.equal(out.status, 0, out.stderr);
      const payload = /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(out.stdout) as { data: Array<JsonObject> };
      const meta = payload.data.find((d) => d.kind === "meta");
      const rec = payload.data.find((d) => d.kind === "file" && d.path === "a.txt");
      assert.ok(meta, "meta record present");
      assert.equal((/* SAFETY: asserted as { kind?: string }. */ meta as { kind?: string }).kind, "meta");
      assert.equal((/* SAFETY: asserted as { head?: string }. */ meta as { head?: string }).head, sha);
      assert.ok(rec, "a.txt file record present");
      assert.equal((/* SAFETY: asserted as { kind?: string }. */ rec as { kind?: string }).kind, "file");
      assert.equal((/* SAFETY: asserted as { path?: string }. */ rec as { path?: string }).path, "a.txt");
      assert.equal((/* SAFETY: asserted as { action?: string }. */ rec as { action?: string }).action, "edit");
      assert.equal((/* SAFETY: asserted as { cl?: string }. */ rec as { cl?: string }).cl, sha);
      assert.equal((/* SAFETY: asserted as { oldPath?: string }. */ rec as { oldPath?: string }).oldPath, "a.txt");
      assert.equal((/* SAFETY: asserted as { newPath?: string }. */ rec as { newPath?: string }).newPath, "a.txt");
      assert.equal((/* SAFETY: asserted as { format?: string }. */ rec as { format?: string }).format, "unified");
      assert.equal((/* SAFETY: asserted as { readOnly?: boolean }. */ rec as { readOnly?: boolean }).readOnly, true);
      const orig = (/* SAFETY: asserted as { orig?: { content?: string } }. */ rec as { orig?: { content?: string } }).orig;
      const changed = (/* SAFETY: asserted as { changed?: { content?: string } }. */ rec as { changed?: { content?: string } }).changed;
      assert.equal(orig?.content, "a1\n");
      assert.equal(changed?.content, "a2\n");
    } finally {
      r.destroy();
    }
  });

  it("sd diff with no file args groups opened files by changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"], ["b.txt", "b1\n", "b"]] });
    try {
      const cl = await r.newCl("review a only");

      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      r.writeFile("b.txt", "b2\n");

      const out = await r.runSd(["diff"]);
      assert.equal(out.status, 0, out.stderr);
      const files = diffData(out.stdout).filter((d) => d.kind === "file");
      assert.ok(files.some((f) => f.path === "a.txt" && f.cl === cl));
      assert.ok(files.some((f) => f.path === "b.txt" && f.cl === "default"));
      assert.ok(files.findIndex((f) => f.cl === cl) < files.findIndex((f) => f.cl === "default"));
    } finally {
      r.destroy();
    }
  });

  it("sd diff -c <cl> emits unified diffs for add and delete actions", async () => {
    const r = new TestRepo({ seed: [["gone.txt", "old\n", "gone seed"]] });
    try {
      const cl = await r.newCl("add delete");
      const add = await r.open("add", ["new.txt"], { cl, content: "fresh\n" });
      assert.equal(add.status, 0, add.stderr);
      const del = await r.open("delete", ["gone.txt"], { cl });
      assert.equal(del.status, 0, del.stderr);

      const out = await r.runSd(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      const patch = diffData(out.stdout).filter((d) => d.kind === "file").map((d) => d.diff).join("\n");
      assert.match(patch, /\+fresh/);
      assert.match(patch, /-old/);
      assert.doesNotMatch(patch, /^> fresh/m);
      assert.doesNotMatch(patch, /^< old/m);
    } finally {
      r.destroy();
    }
  });

  it("sd diff <file> keeps positional output flat", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"], ["b.txt", "b1\n", "b"]] });
    try {
      const cl = await r.newCl("review a only");
      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);
      r.writeFile("b.txt", "b2\n");

      const out = await r.runSd(["diff", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const files = diffData(out.stdout).filter((d) => d.kind === "file");
      assert.equal(files.length, 1);
      assert.equal(files[0].path, "a.txt");
      assert.equal(files[0].cl, undefined);
    } finally {
      r.destroy();
    }
  });

  it("sd diff emits agent-ready JSON diff records with repo-relative metadata", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      r.writeFile("a.txt", "a2\n");
      const edit = await r.open("edit", ["a.txt"], { content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const out = await r.runSdRaw(["diff"]);
      assert.equal(out.status, 0, out.stderr);
      const payload = /* SAFETY: asserted as { data: Array<{ kind?: string; path?: string; action?: string; cl?: string; oldPath?: string; newPath?: string; format?: string; additions?: number; deletions?: number; diff?: string }> }. */ JSON.parse(out.stdout) as { data: Array<{ kind?: string; path?: string; action?: string; cl?: string; oldPath?: string; newPath?: string; format?: string; additions?: number; deletions?: number; diff?: string }> };
      const rec = payload.data.find((d) => d.kind === "file" && d.path === "a.txt")!;
      assert.ok(rec, "a.txt file record present");
      assert.equal(rec.oldPath, "a.txt");
      assert.equal(rec.newPath, "a.txt");
      assert.equal(rec.format, "unified");
      assert.equal(rec.cl, "default");
      assert.equal(rec.additions, 1);
      assert.equal(rec.deletions, 1);
      assert.match(rec.diff!, /^@@ /);
      assert.match(rec.diff!, /\+a2/);
      assert.doesNotMatch(rec.diff!, /soda-diff-/);
      assert.doesNotMatch(rec.diff!, /diff --git/);
    } finally {
      r.destroy();
    }
  });

  it("sd diff pending records include canonical full-content fields", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      const cl = await r.newCl("pending content");
      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const out = await r.runSdRaw(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      const payload = /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(out.stdout) as { data: Array<JsonObject> };
      const rec = payload.data.find((d) => d.kind === "file" && d.path === "a.txt")!;
      assert.ok(rec, "a.txt file record present");
      const orig = /* SAFETY: asserted as { content?: string } | undefined. */ rec.orig as { content?: string } | undefined;
      const changed = /* SAFETY: asserted as { content?: string } | undefined. */ rec.changed as { content?: string } | undefined;
      assert.equal(orig?.content, "a1\n");
      assert.equal(changed?.content, "a2\n");
      assert.equal(rec.action, "edit");
      assert.equal(rec.cl, cl);
      assert.equal(rec.oldPath, "a.txt");
      assert.equal(rec.newPath, "a.txt");
      assert.equal(rec.format, "unified");
    } finally {
      r.destroy();
    }
  });

  it("sd diff -c <applied-cl> diffs applied edit and delete records against HEAD", async () => {
    const source = new TestRepo({ seed: [["edit.txt", "old\n", "edit seed"], ["gone.txt", "remove me\n", "delete seed"]] });
    const target = new TestRepo({ seed: [["edit.txt", "old\n", "edit seed"], ["gone.txt", "remove me\n", "delete seed"]] });
    try {
      const edit = await source.open("edit", ["edit.txt"], { content: "new\n" });
      assert.equal(edit.status, 0, edit.stderr);
      const del = await source.open("delete", ["gone.txt"]);
      assert.equal(del.status, 0, del.stderr);

      const cl = await applyPackedDefault(source, target, "applied-head-sentinel.dpk");

      const out = await target.runSd(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const payload = /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(out.stdout) as { data: Array<JsonObject> };
      const files = diffData(out.stdout).filter((d) => d.kind === "file");
      const editRecord = files.find((d) => d.path === "edit.txt");
      const deleteRecord = files.find((d) => d.path === "gone.txt");
      const editBundleRecord = payload.data.find((d) => d.kind === "file" && d.path === "edit.txt")!;
      const deleteBundleRecord = payload.data.find((d) => d.kind === "file" && d.path === "gone.txt")!;
      assert.ok(editRecord, "applied edit record present");
      assert.ok(deleteRecord, "applied delete record present");
      assert.equal(editRecord.action, "edit");
      assert.equal(deleteRecord.action, "delete");
      assert.equal(editRecord.cl, cl);
      assert.equal(deleteRecord.cl, cl);
      assert.match(editRecord.diff ?? "", /-old/);
      assert.match(editRecord.diff ?? "", /\+new/);
      assert.match(deleteRecord.diff ?? "", /-remove me/);
      assert.equal(editBundleRecord.oldContent, "old\n");
      assert.equal(editBundleRecord.newContent, "new\n");
      assert.equal((/* SAFETY: asserted as { content?: string }. */ editBundleRecord.orig as { content?: string }).content, "old\n");
      assert.equal((/* SAFETY: asserted as { content?: string }. */ editBundleRecord.changed as { content?: string }).content, "new\n");
      assert.equal(deleteBundleRecord.oldContent, "remove me\n");
      assert.equal(deleteBundleRecord.newContent, null);
      assert.equal((/* SAFETY: asserted as { content?: string }. */ deleteBundleRecord.orig as { content?: string }).content, "remove me\n");
    } finally {
      source.destroy();
      target.destroy();
    }
  });

  it("sd diff with no file args includes applied changelists that use HEAD sentinels", async () => {
    const source = new TestRepo({ seed: [["applied.txt", "source old\n", "applied seed"]] });
    const target = new TestRepo({ seed: [["applied.txt", "source old\n", "applied seed"], ["local.txt", "local old\n", "local seed"]] });
    try {
      const edit = await source.open("edit", ["applied.txt"], { content: "source new\n" });
      assert.equal(edit.status, 0, edit.stderr);
      const cl = await applyPackedDefault(source, target, "applied-default-diff.dpk");
      const local = await target.open("edit", ["local.txt"], { content: "local new\n" });
      assert.equal(local.status, 0, local.stderr);

      const out = await target.runSd(["diff"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const files = diffData(out.stdout).filter((d) => d.kind === "file");
      const appliedIndex = files.findIndex((d) => d.path === "applied.txt" && d.cl === cl);
      const defaultIndex = files.findIndex((d) => d.path === "local.txt" && d.cl === "default");
      assert.notEqual(appliedIndex, -1, "applied changelist file is present");
      assert.notEqual(defaultIndex, -1, "default changelist file is present");
      assert.ok(appliedIndex < defaultIndex, "named applied changelist sorts before default");
      assert.match(files[appliedIndex].diff ?? "", /-source old/);
      assert.match(files[appliedIndex].diff ?? "", /\+source new/);
    } finally {
      source.destroy();
      target.destroy();
    }
  });

  it("sd diff -c <unknown> fails loudly", async () => {
    const r = new TestRepo();
    try {
      const out = await r.runSd(["diff", "-c", "12345"]);
      assert.notEqual(out.status, 0);
      assert.equal(out.stderr, "");
      const payload = /* SAFETY: asserted as { error: string }. */ JSON.parse(out.stdout) as { error: string };
      assert.match(payload.error, /Change 12345 unknown\./);
    } finally {
      r.destroy();
    }
  });

  it("sd diff refuses a stale opened file with staged index changes", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "base"]] });
    try {
      r.writeFile("f.txt", "worktree\n");
      assert.equal((await r.runSd(["opened"])).status, 0);
      r.writeFile("f.txt", "staged\n");
      assert.equal(r.runGit(["add", "f.txt"]).status, 0);
      r.writeFile("f.txt", "base\n");

      const out = await r.runSd(["diff", "f.txt"]);

      assert.notEqual(out.status, 0, "sd diff must not report success with an empty diff");
      assert.match(out.stdout, /has staged changes in the git index/);
    } finally {
      r.destroy();
    }
  });
});
