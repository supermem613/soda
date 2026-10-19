// Component tests for `sd pack <cl>` and `sd apply <dpk>`.
//
// Pack semantics:
//   - Default CL, numbered pending CL, and submitted CL all packable.
//   - Output is a PKZIP archive containing _MANIFEST + facet entries.
//   - Always emits OCD "oc_" for edits, "_c_" for adds, "o__"/"___" for deletes.
//   - Deterministic seqno via lexicographic depot path sort.
//   - Refuses empty CLs.
//
// Apply semantics:
//   - Mints a new pending CL containing the applied files with appropriate actions.
//   - Preflight refuses: already-opened files, staged-index changes, conflicting
//     working-tree state, non-//depot/ prefixes, branch/integrate actions,
//     apple/symlink types, missing changed facets.
//   - On preflight failure no disk or workspace state changes.
//   - On mid-apply failure working tree rolls back from in-memory backups.
//   - `-f` bypasses the base-rev mismatch check on edit records.
//
// Round-trip invariants:
//   - pack -> apply -> working tree byte-for-byte equal to source repo state.
//   - Binary content survives a round trip without encoding mangling.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { readArchive, writeArchive } from "../../src/pack/zip.js";
import { decodeManifest } from "../../src/pack/manifest.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function values(v: JsonScalar | JsonScalar[] | undefined): string[] {
  if (Array.isArray(v)) {
    return v.map(String);
  }
  return v === undefined ? [] : [String(v)];
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = /* SAFETY: asserted as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> }. */ json(res).data as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

async function packToTemp(r: TestRepo, cl: string, name = "out.dpk"): Promise<string> {
  const outPath = path.join(r.cwd, name);
  const result = await r.runSd(["pack", cl, "-o", outPath]);
  assert.equal(result.status, 0, `pack failed: ${result.stderr || result.stdout}`);
  assert.ok(fs.existsSync(outPath), `expected ${outPath} to exist`);
  return outPath;
}

describe("sd pack / inspect and verify", () => {
  it("pack inspect and verify report a single DPK without mutating workspace", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = path.join(r.cwd, "single.dpk");
      const packed = await r.runSd(["pack", "default", "-o", dpk]);
      assert.equal(packed.status, 0, packed.stderr || packed.stdout);
      assert.ok(fs.existsSync(dpk), `expected ${dpk} to exist`);

      await r.runSd(["opened"]);
      const pendingBeforePreview = r.readPending();
      r.writeFile("unrelated.txt", "drift\n");

      const inspect = await r.runSd(["pack", "-i", dpk]);
      assert.equal(inspect.status, 0, inspect.stderr || inspect.stdout);
      const inspectText = `${inspect.stdout}\n${inspect.stderr}`.toLowerCase();
      assert.ok(inspectText.includes("manifest") || inspectText.includes("identity") || inspectText.includes("package"), "inspect output should identify the package manifest");
      assert.ok(inspectText.includes("a.txt"), "inspect output should include the changed path");
      assert.match(inspectText, /edit|add|delete/, "inspect output should include the file action");
      assert.match(inspectText, /byte|size|length|count/, "inspect output should include byte count or equivalent metadata");

      const verify = await r.runSd(["pack", "-v", dpk]);
      assert.equal(verify.status, 0, verify.stderr || verify.stdout);
      const verifyText = `${verify.stdout}\n${verify.stderr}`.toLowerCase();
      assert.match(verifyText, /\bvalid\b/, "verify output should report the archive as valid");

      assert.deepEqual(r.readPending(), pendingBeforePreview, "inspect and verify should not auto-discover unrelated workspace drift");
    } finally {
      r.destroy();
    }
  });

  it("pack verify rejects a package whose manifest advertises a missing diff payload", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = await packToTemp(r, "default", "with-missing-diff.dpk");
      const entries = await readArchive(dpk);
      const manifest = entries.get("_MANIFEST");
      assert.ok(manifest, "archive must contain a _MANIFEST entry");
      const corruptManifest = manifest.toString("utf8").replace(":oc_:", ":ocd:");
      const corruptPath = path.join(r.cwd, "missing-diff.dpk");
      await writeArchive(corruptPath, [
        { name: "_MANIFEST", data: Buffer.from(corruptManifest, "utf8") },
        ...Array.from(entries.entries())
          .filter(([name]) => name !== "_MANIFEST")
          .map(([name, data]) => ({ name, data })),
      ]);

      const verify = await r.runSd(["pack", "-v", corruptPath]);
      assert.notEqual(verify.status, 0, verify.stdout);
      assert.match(json(verify).error ?? "", /missing diff payload/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sd pack / basic", () => {
  it("packs all changelists and shared-file chunks into one applied CL without changing source ownership", async () => {
    const seed: [string, string, string][] = [
      ["shared.txt", "a\nb\nc\nd\ne\n", "seed"],
      ["gone.txt", "gone\n", "seed"],
    ];
    const a = new TestRepo({ seed });
    const b = new TestRepo({ seed });
    try {
      const first = await a.newCl("first change");
      const second = await a.newCl("second change");
      await a.open("edit", ["shared.txt"], { content: "A\nb\nC\nd\nE\n" });
      assert.equal((await a.runSd(["chunk", "-c", first, "shared.txt:1-1"])).status, 0);
      assert.equal((await a.runSd(["chunk", "-c", second, "shared.txt:5-5"])).status, 0);
      await a.open("delete", ["gone.txt"], { cl: first });
      await a.open("add", ["new.txt"], { cl: second, content: "new\n" });
      const payload = Buffer.from([0, 255, 1, 128]);
      a.writeBytes("new.bin", payload);
      assert.equal((await a.runSd(["assign", "-c", "default", "new.bin"])).status, 0);
      const before = a.readPending();

      const packed = await a.runSd(["pack", "-a"]);
      assert.equal(packed.status, 0, packed.stdout || packed.stderr);
      assert.equal(json(packed).data[0].file, path.join(a.cwd, "all.dpk"));
      assert.deepEqual(values(json(packed).data[0].paths), ["gone.txt", "new.bin", "new.txt", "shared.txt"]);
      assert.deepEqual(a.readPending(), before);
      assert.equal(a.readFile("shared.txt"), "A\nb\nC\nd\nE\n");
      assert.deepEqual(a.readBytes("new.bin"), payload);

      fs.copyFileSync(path.join(a.cwd, "all.dpk"), path.join(b.cwd, "in.dpk"));
      const applied = await b.runSd(["apply", "in.dpk"]);
      assert.equal(applied.status, 0, applied.stdout || applied.stderr);
      assert.equal(json(applied).data[0].fileCount, 4);
      const files = openedFiles(await b.runSd(["opened", "-a"]))
        .filter((file) => ["gone.txt", "new.bin", "new.txt", "shared.txt"].includes(String(file.path)));
      assert.equal(new Set(files.map((file) => file.cl)).size, 1);
      assert.equal(files.find((file) => file.path === "gone.txt")?.action, "delete");
      assert.equal(b.readFile("shared.txt"), "A\nb\nC\nd\nE\n");
      assert.equal(b.readFile("new.txt"), "new\n");
      assert.deepEqual(b.readBytes("new.bin"), payload);
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("packs all named CLs with an empty default and honors the output path", async () => {
    const r = new TestRepo({ seed: [["seed.txt", "seed\n", "seed"]] });
    try {
      await r.open("add", ["a.txt"], { cl: await r.newCl("one"), content: "one\n" });
      await r.open("add", ["b.txt"], { cl: await r.newCl("two"), content: "two\n" });
      const output = path.join(r.cwd, "combined.dpk");
      const result = await r.runSd(["pack", "-a", "-o", output]);
      assert.equal(result.status, 0, result.stdout);
      assert.equal(json(result).data[0].file, output);
      assert.deepEqual(values(json(result).data[0].paths), ["a.txt", "b.txt"]);
    } finally {
      r.destroy();
    }
  });

  it("reports an empty union and rejects incompatible all-mode selectors", async () => {
    const r = new TestRepo({ seed: [["seed.txt", "seed\n", "seed"]] });
    try {
      const empty = await r.runSd(["pack", "-a"]);
      assert.match(json(empty).error ?? "", /no files/);
      for (const args of [["default"], ["-p", "diff.json"], ["-i", "input.dpk"], ["-v", "input.dpk"]]) {
        const result = await r.runSd(["pack", "-a", ...args]);
        assert.match(json(result).error ?? "", /Usage: pack/);
      }
    } finally {
      r.destroy();
    }
  });

  it("refuses to pack a CL with no files", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = await r.runSd(["pack", "default", "-o", path.join(r.cwd, "out.dpk")]);
      assert.notEqual(result.status, 0);
      assert.match(json(result).error ?? "", /no files/i);
    } finally {
      r.destroy();
    }
  });

  it("packs a numbered pending CL with mixed actions", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a1\n", "init a"],
        ["b.txt", "b1\n", "add b"],
      ],
    });
    try {
      const cl = await r.newCl("mixed CL");
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      await r.open("add", ["c.txt"], { cl, content: "c-new\n" });
      await r.open("delete", ["b.txt"], { cl });

      const dpk = await packToTemp(r, cl);
      const stat = fs.statSync(dpk);
      assert.ok(stat.size > 0);
    } finally {
      r.destroy();
    }
  });

  it("packs a submitted CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "a2\n" });
      const sub = await r.runSd(["submit", "-d", "second"]);
      assert.equal(sub.status, 0, sub.stderr);
      const cl = String(json(sub).data[0].submittedChange);
      assert.match(cl, /^[0-9a-f]{7,40}$/);

      const dpk = await packToTemp(r, cl);
      const out = fs.readFileSync(dpk);
      assert.equal(out.slice(0, 4).toString("hex"), "504b0304");
    } finally {
      r.destroy();
    }
  });

});

describe("sd pack / apply round-trip", () => {
  it("round-trips a single edit between two clones", async () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      await a.open("edit", ["a.txt"], { content: "v2-from-a\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.equal(json(ap).data[0].fileCount, 1);
      assert.deepEqual(values(json(ap).data[0].paths), ["a.txt"]);
      assert.equal(b.readFile("a.txt"), "v2-from-a\n");

      const op = await b.runSd(["opened", "-a"]);
      const files = openedFiles(op);
      assert.ok(files.some((f) => f.path === "a.txt" && f.action === "edit"));
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips an add", async () => {
    const a = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      await a.open("add", ["brand-new.txt"], { content: "hello world\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.deepEqual(values(json(ap).data[0].paths), ["brand-new.txt"]);
      assert.equal(openedFiles(await b.runSd(["opened", "-a"])).find((f) => f.path === "brand-new.txt")?.action, "add");
      assert.equal(b.readFile("brand-new.txt"), "hello world\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips a delete", async () => {
    const a = new TestRepo({ seed: [["doomed.txt", "bye\n", "init"]] });
    const b = new TestRepo({ seed: [["doomed.txt", "bye\n", "init"]] });
    try {
      await a.open("delete", ["doomed.txt"]);
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.deepEqual(values(json(ap).data[0].paths), ["doomed.txt"]);
      assert.equal(openedFiles(await b.runSd(["opened", "-a"])).find((f) => f.path === "doomed.txt")?.action, "delete");
      assert.ok(!b.exists("doomed.txt"), "delete must remove from working tree");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips a binary file byte-for-byte", async () => {
    const a = new TestRepo({ seed: [["img.bin", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["img.bin", "v1\n", "init"]] });
    try {
      const payload = Buffer.alloc(512);
      for (let i = 0; i < payload.length; i++) {
        payload[i] = i & 0xff;
      }
      a.writeBytes("img.bin", payload);
      // Binary content cannot go through open()'s string content path. Write
      // the bytes, then force auto-discovery to open the file before packing.
      await a.runSd(["opened"]);
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      const got = b.readBytes("img.bin");
      assert.equal(got.length, payload.length);
      assert.ok(got.equals(payload), "binary content must survive round trip");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips a multi-file mixed CL", async () => {
    const a = new TestRepo({
      seed: [
        ["a.txt", "a1\n", "init a"],
        ["doomed.txt", "die\n", "add doomed"],
      ],
    });
    const b = new TestRepo({
      seed: [
        ["a.txt", "a1\n", "init a"],
        ["doomed.txt", "die\n", "add doomed"],
      ],
    });
    try {
      await a.open("edit", ["a.txt"], { content: "a2\n" });
      await a.open("delete", ["doomed.txt"]);
      await a.open("add", ["brand-new.txt"], { content: "hi\n" });

      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));
      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.equal(json(ap).data[0].fileCount, 3);
      const paths = values(json(ap).data[0].paths);
      assert.ok(paths.includes("a.txt"));
      assert.ok(paths.includes("doomed.txt"));
      assert.ok(paths.includes("brand-new.txt"));
      assert.equal(b.readFile("a.txt"), "a2\n");
      assert.equal(b.readFile("brand-new.txt"), "hi\n");
      assert.ok(!b.exists("doomed.txt"));
    } finally {
      a.destroy();
      b.destroy();
    }
  });
});

describe("sd apply / refusals", () => {
  it("refuses to apply when same-path content is staged in the git index", async () => {
    const a = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      await a.open("edit", ["payload.txt"], { content: "v2\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      b.writeFile("payload.txt", "staged\n");
      assert.equal(b.runGit(["add", "payload.txt"]).status, 0, "failed to stage conflicting content");
      b.writeFile("payload.txt", "v1\n");
      assert.equal(b.readFile("payload.txt"), "v1\n");

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0, ap.stderr);
      assert.match(json(ap).error ?? "", /has staged changes in the git index|already opened/i);
      assert.equal(b.readFile("payload.txt"), "v1\n", "worktree should remain at pre-apply content");
      const stagedStillPresent = b.runGit(["diff", "--cached", "--quiet", "--", "payload.txt"]);
      assert.notEqual(stagedStillPresent.status, 0, "staged content should remain in the index after refusal");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply when target file is already opened", async () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      await a.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      await b.open("edit", ["a.txt"], { content: "b-local\n" });

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0);
      assert.match(json(ap).error ?? "", /already opened/i);
      // Working tree untouched by preflight failure: b's own opened content
      // survives, the pack's v2 bytes were not written.
      assert.equal(b.readFile("a.txt"), "b-local\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply add when target already exists", async () => {
    const a = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      await a.open("add", ["new.txt"], { content: "hello\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      b.writeFile("new.txt", "squat\n");
      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0);
      // Either the auto-discovery marks the squatter as opened for add
      // (already opened error) or the add-target-exists guard fires.
      // Both messages contain the offending path.
      assert.match(json(ap).error ?? "", /new\.txt.*(already exists|already opened)/i);
      assert.equal(b.readFile("new.txt"), "squat\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply edit when base-rev mismatches; -f bypasses", async () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      await a.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      // Diverge b's HEAD blob from the pack's orig.
      b.externalCommit("a.txt", "v1-different\n", "diverge");

      const fail = await b.runSd(["apply", "in.dpk"]);
      assert.notEqual(fail.status, 0);
      assert.match(json(fail).error ?? "", /base revision mismatch/i);
      assert.equal(b.readFile("a.txt"), "v1-different\n", "tree untouched on refusal");

      const force = await b.runSd(["apply", "-f", "in.dpk"]);
      assert.equal(force.status, 0, force.stderr);
      assert.equal(b.readFile("a.txt"), "v2\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply edit when target does not exist", async () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      await a.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = await packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = await b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0);
      assert.match(json(ap).error ?? "", /does not exist/i);
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses a corrupt archive (missing _MANIFEST)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const bogus = path.join(r.cwd, "bogus.dpk");
      // Minimal valid PKZIP central-directory-only archive (no entries).
      const eocd = Buffer.from([
        0x50, 0x4b, 0x05, 0x06,
        0, 0, 0, 0,
        0, 0, 0, 0,
        0, 0, 0, 0,
        0, 0, 0, 0,
        0, 0,
      ]);
      fs.writeFileSync(bogus, eocd);
      const ap = await r.runSd(["apply", bogus]);
      assert.notEqual(ap.status, 0);
      assert.match(json(ap).error ?? "", /_MANIFEST|valid \.dpk|invalid/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to apply a non-existent .dpk file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const ap = await r.runSd(["apply", path.join(r.cwd, "nope.dpk")]);
      assert.notEqual(ap.status, 0);
      assert.match(json(ap).error ?? "", /does not exist/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sd pack / output stability", () => {
  it("emits deterministic seqno order via lexicographic sort", async () => {
    const r = new TestRepo({
      seed: [
        ["zeta.txt", "z\n", "init z"],
        ["alpha.txt", "a\n", "init a"],
        ["middle.txt", "m\n", "init m"],
      ],
    });
    try {
      await r.open("edit", ["zeta.txt"], { content: "z2\n" });
      await r.open("edit", ["alpha.txt"], { content: "a2\n" });
      await r.open("edit", ["middle.txt"], { content: "m2\n" });

      const out = await r.runSd(["pack", "default", "-o", path.join(r.cwd, "first.dpk")]);
      assert.equal(out.status, 0, out.stderr);
      const paths = values(json(out).data[0].paths);
      assert.deepEqual(paths, ["alpha.txt", "middle.txt", "zeta.txt"]);
    } finally {
      r.destroy();
    }
  });
});

describe("sd apply -c <cl>", () => {
  // Build a source repo, pack default, then in a fresh repo apply into a
  // chosen target. Use the source-repo file content as a verified payload.
  async function makeSourceDpk(): Promise<{ dpk: string; cleanup: () => void }> {
    const src = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    await src.open("edit", ["payload.txt"], { content: "v2\n" });
    const dpk = path.join(src.cwd, "src.dpk");
    const out = await src.runSd(["pack", "default", "-o", dpk]);
    assert.equal(out.status, 0, out.stderr);
    const buf = fs.readFileSync(dpk);
    const stash = path.join(src.cwd, "stash.dpk");
    fs.writeFileSync(stash, buf);
    return { dpk: stash, cleanup: () => src.destroy() };
  }

  it("applies into default, fresh named, and existing pending CL targets", async () => {
    const src = await makeSourceDpk();
    try {
      const defaultTarget = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
      try {
        const out = await defaultTarget.runSd(["apply", "-c", "default", src.dpk]);
        assert.equal(out.status, 0, out.stderr);
        assert.equal(json(out).data[0].cl, "default");
        assert.equal(json(out).data[0].fileCount, 1);
        const opened = await defaultTarget.runSd(["opened", "-c", "default"]);
        assert.equal(opened.status, 0);
        assert.equal(openedFiles(opened).find((f) => f.path === "payload.txt")?.action, "edit");
      } finally {
        defaultTarget.destroy();
      }

      const freshNumericTarget = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
      try {
        const probe = await freshNumericTarget.newCl("probe");
        const prefix = probe.split(".")[0];
        const cl = `${prefix}.999`;
        const out = await freshNumericTarget.runSd(["apply", "-c", cl, src.dpk]);
        assert.equal(out.status, 0, out.stderr);
        assert.equal(json(out).data[0].cl, cl);
        assert.equal(json(out).data[0].fileCount, 1);
        const opened = await freshNumericTarget.runSd(["opened", "-c", cl]);
        assert.equal(opened.status, 0);
        assert.equal(openedFiles(opened).find((f) => f.path === "payload.txt")?.action, "edit");
      } finally {
        freshNumericTarget.destroy();
      }

      const freshNamedTarget = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
      try {
        const out = await freshNamedTarget.runSd(["apply", "-c", "fix-auth", src.dpk]);
        assert.equal(out.status, 0, out.stderr);
        assert.equal(json(out).data[0].cl, "fix-auth");
        assert.equal(json(out).data[0].fileCount, 1);
        const opened = await freshNamedTarget.runSd(["opened", "-c", "fix-auth"]);
        assert.equal(opened.status, 0);
        assert.equal(openedFiles(opened).find((f) => f.path === "payload.txt")?.action, "edit");
      } finally {
        freshNamedTarget.destroy();
      }

      const existingTarget = new TestRepo({
        seed: [
          ["payload.txt", "v1\n", "init"],
          ["other.txt", "o\n", "init"],
        ],
      });
      try {
        const cl = await existingTarget.newCl("handcrafted CL");
        await existingTarget.open("edit", ["other.txt"], { cl });
        const out = await existingTarget.runSd(["apply", "-c", cl, src.dpk]);
        assert.equal(out.status, 0, out.stderr);
        assert.equal(json(out).data[0].cl, cl);
        assert.equal(json(out).data[0].fileCount, 1);
        const opened = await existingTarget.runSd(["opened", "-c", cl]);
        assert.equal(opened.status, 0);
        const paths = openedFiles(opened).map((f) => f.path);
        assert.ok(paths.includes("payload.txt"));
        assert.ok(paths.includes("other.txt"));
      } finally {
        existingTarget.destroy();
      }
    } finally {
      src.cleanup();
    }
  });

  it("refuses a commit sha as a -c apply target (not a pending CL)", async () => {
    const src = await makeSourceDpk();
    const dst = new TestRepo({
      seed: [
        ["payload.txt", "v1\n", "init"],
        ["other.txt", "x\n", "init"],
      ],
    });
    try {
      await dst.open("edit", ["other.txt"], { content: "x2\n" });
      const submit = await dst.runSd(["submit", "-d", "submitted CL"]);
      assert.equal(submit.status, 0, submit.stderr);
      const submittedSha = String(json(submit).data[0].submittedChange);
      assert.match(submittedSha, /^[0-9a-f]{7,40}$/);

      // A submitted change is identified by its commit sha, which has no dot
      // and so cannot match the `-c` pending-CL name shape. apply must refuse.
      const out = await dst.runSd(["apply", "-c", submittedSha, src.dpk]);
      assert.notEqual(out.status, 0);
      assert.match(json(out).error ?? "", /not a valid pending changelist name/i);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("refuses an UPPERCASE / mixed-case commit-sha as a -c apply target and mints nothing", async () => {
    const src = await makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      // git emits lowercase shas, but an agent or a re-cased pack manifest can
      // hand apply an uppercase 40-hex string. Case-insensitive rejection keeps
      // it out of the pending namespace that pack assumes disjoint.
      const shas = [
        "A".repeat(40),
        "AbCdEf0123456789aBcDeF0123456789AbCdEf01",
        "F".repeat(64),
      ];
      for (const sha of shas) {
        const out = await dst.runSd(["apply", "-c", sha, src.dpk]);
        assert.notEqual(out.status, 0, `apply -c ${sha} must be rejected`);
        assert.match(json(out).error ?? "", /not a valid pending changelist name/i);
        const opened = await dst.runSd(["opened", "-c", sha]);
        assert.equal(openedFiles(opened).some((f) => f.path === "payload.txt"), false, `sha-shaped CL ${sha} must not be created`);
      }
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("refuses a malformed -c value", async () => {
    const src = await makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      const out = await dst.runSd(["apply", "-c", "not a cl", src.dpk]);
      assert.notEqual(out.status, 0);
      assert.match(json(out).error ?? "", /not a valid pending changelist name/i);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("defaults still mint a fresh CL when -c is omitted", async () => {
    const src = await makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      const out = await dst.runSd(["apply", src.dpk]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(json(out).data[0].fileCount, 1);
      assert.ok(json(out).data[0].cl);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });
});

// The user-facing surface is git-native (repo-relative paths), but the .dpk
// manifest is a frozen interop contract that must keep the //depot/<repo-rel>
// spec. These tests fail if that mapping leaks past the manifest adapter into
// the wire format produced by the live `sd pack`.
describe("sd pack / SDPack wire-format byte-compat (frozen)", () => {
  it("emits //depot/ depot+mapped specs in the _MANIFEST", async () => {
    const r = new TestRepo({ seed: [["src/foo.txt", "v1\n", "init"]] });
    try {
      await r.open("edit", ["src/foo.txt"], { content: "v2\n" });
      const dpk = await packToTemp(r, "default", "wire.dpk");

      const entries = await readArchive(dpk);
      const manifest = entries.get("_MANIFEST");
      assert.ok(manifest, "archive must contain a _MANIFEST entry");
      const dec = decodeManifest(manifest.toString("utf8"));

      assert.equal(dec.records.length, 1, "expected exactly one file record");
      const rec = dec.records[0];
      assert.equal(rec.depotSpec, "//depot/src/foo.txt");
      assert.equal(rec.mappedSpec, "//depot/src/foo.txt");
      assert.equal(rec.action, "edit");
      assert.equal(rec.ocd, "oc_");
      assert.equal(dec.meta.provenance?.sourceStream, "default");
      assert.ok(dec.meta.provenance?.sourceWorktree);
      assert.match(dec.meta.provenance?.sourceHead ?? "", /^[0-9a-f]{40}$/);
      assert.match(dec.meta.provenance?.journalEventId ?? "", /^[0-9a-f-]{36}$/i);
    } finally {
      r.destroy();
    }
  });

  it("round-trips the wire-format records through pack -> apply -> repack unchanged", async () => {
    const src = new TestRepo({ seed: [["src/foo.txt", "v1\n", "init"]] });
    await src.open("edit", ["src/foo.txt"], { content: "v2\n" });
    const firstDpk = await packToTemp(src, "default", "first.dpk");
    const firstBytes = fs.readFileSync(firstDpk);
    const firstManifest = (await readArchive(firstDpk)).get("_MANIFEST");
    assert.ok(firstManifest, "first archive must contain a _MANIFEST");
    const firstRecords = decodeManifest(firstManifest.toString("utf8")).records;
    src.destroy();

    const dst = new TestRepo({ seed: [["src/foo.txt", "v1\n", "init"]] });
    try {
      const stash = path.join(dst.cwd, "in.dpk");
      fs.writeFileSync(stash, firstBytes);
      const ap = await dst.runSd(["apply", "-c", "roundtrip", stash]);
      assert.equal(ap.status, 0, ap.stderr);

      const secondDpk = await packToTemp(dst, "roundtrip", "second.dpk");
      const secondManifest = (await readArchive(secondDpk)).get("_MANIFEST");
      assert.ok(secondManifest, "repacked archive must contain a _MANIFEST");
      const secondRecords = decodeManifest(secondManifest.toString("utf8")).records;

      assert.deepEqual(secondRecords, firstRecords, "wire-format records must survive pack -> apply -> repack unchanged");
    } finally {
      dst.destroy();
    }
  });
});
