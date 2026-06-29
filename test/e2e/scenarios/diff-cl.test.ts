import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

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
  const payload = JSON.parse(stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

describe("sd diff changelist scope", () => {
  it("sd diff -c <cl> diffs only files opened in that changelist", { skip: skipAll }, async () => {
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

  it("sd diff -c <submitted-sha> emits canonical committed bundle records", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      const cl = await r.newCl("submitted a");
      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);
      const submit = await r.runSd(["submit", "-c", cl, "-d", "submitted a"]);
      assert.equal(submit.status, 0, submit.stderr);
      const sha = (JSON.parse(submit.stdout) as { data: Array<{ submittedChange: string }> }).data[0].submittedChange;

      const out = await r.runSdRaw(["diff", "-c", sha]);
      assert.equal(out.status, 0, out.stderr);
      const payload = JSON.parse(out.stdout) as { data: Array<Record<string, unknown>> };
      const meta = payload.data.find((d) => d.kind === "meta");
      const rec = payload.data.find((d) => d.kind === "file" && d.path === "a.txt");
      assert.ok(meta, "meta record present");
      assert.equal((meta as { kind?: string }).kind, "meta");
      assert.equal((meta as { head?: string }).head, sha);
      assert.ok(rec, "a.txt file record present");
      assert.equal((rec as { kind?: string }).kind, "file");
      assert.equal((rec as { path?: string }).path, "a.txt");
      assert.equal((rec as { action?: string }).action, "edit");
      assert.equal((rec as { cl?: string }).cl, sha);
      assert.equal((rec as { oldPath?: string }).oldPath, "a.txt");
      assert.equal((rec as { newPath?: string }).newPath, "a.txt");
      assert.equal((rec as { format?: string }).format, "unified");
      assert.equal((rec as { readOnly?: boolean }).readOnly, true);
      const orig = (rec as { orig?: { content?: string } }).orig;
      const changed = (rec as { changed?: { content?: string } }).changed;
      assert.equal(orig?.content, "a1\n");
      assert.equal(changed?.content, "a2\n");
    } finally {
      r.destroy();
    }
  });

  it("sd diff with no file args groups opened files by changelist", { skip: skipAll }, async () => {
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

  it("sd diff -c <cl> emits unified diffs for add and delete actions", { skip: skipAll }, async () => {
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

  it("sd diff <file> keeps positional output flat", { skip: skipAll }, async () => {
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

  it("sd diff emits agent-ready JSON diff records with repo-relative metadata", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      r.writeFile("a.txt", "a2\n");
      const edit = await r.open("edit", ["a.txt"], { content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const out = await r.runSdRaw(["diff"]);
      assert.equal(out.status, 0, out.stderr);
      const payload = JSON.parse(out.stdout) as { data: Array<{ kind?: string; path?: string; action?: string; cl?: string; oldPath?: string; newPath?: string; format?: string; additions?: number; deletions?: number; diff?: string }> };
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

  it("sd diff pending records include canonical full-content fields", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "a"]] });
    try {
      const cl = await r.newCl("pending content");
      const edit = await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const out = await r.runSdRaw(["diff", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      const payload = JSON.parse(out.stdout) as { data: Array<Record<string, unknown>> };
      const rec = payload.data.find((d) => d.kind === "file" && d.path === "a.txt")!;
      assert.ok(rec, "a.txt file record present");
      const orig = rec.orig as { content?: string } | undefined;
      const changed = rec.changed as { content?: string } | undefined;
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

  it("sd diff -c <unknown> fails loudly", { skip: skipAll }, async () => {
    const r = new TestRepo();
    try {
      const out = await r.runSd(["diff", "-c", "12345"]);
      assert.notEqual(out.status, 0);
      assert.equal(out.stderr, "");
      const payload = JSON.parse(out.stdout) as { error: string };
      assert.match(payload.error, /Change 12345 unknown\./);
    } finally {
      r.destroy();
    }
  });
});
