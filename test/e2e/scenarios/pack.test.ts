// E2E tests for `sd pack <cl>` and `sd apply <dpk>`.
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
//   - On preflight failure no disk or sidecar state changes.
//   - On mid-apply failure working tree rolls back from in-memory backups.
//   - `-f` bypasses the base-rev mismatch check on edit records.
//
// Round-trip invariants:
//   - pack -> apply -> working tree byte-for-byte equal to source repo state.
//   - Binary content survives a round trip without encoding mangling.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo } from "../harness.js";
import { readArchive } from "../../../src/pack/zip.js";
import { decodeManifest } from "../../../src/pack/manifest.js";

const skipAll = false;

function packToTemp(r: TestRepo, cl: string, name = "out.dpk"): string {
  const outPath = path.join(r.cwd, name);
  const result = r.runSd(["pack", cl, "-o", outPath]);
  assert.equal(result.status, 0, `pack failed: ${result.stderr || result.stdout}`);
  assert.ok(fs.existsSync(outPath), `expected ${outPath} to exist`);
  return outPath;
}

describe("sd pack / basic", () => {
  it("packs a single-file pending edit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      r.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = packToTemp(r, "default");
      const buf = fs.readFileSync(dpk);
      assert.equal(buf.slice(0, 4).toString("hex"), "504b0304", "expected PKZIP magic");
      assert.ok(buf.length > 50);
    } finally {
      r.destroy();
    }
  });

  it("refuses to pack a CL with no files", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = r.runSd(["pack", "default", "-o", path.join(r.cwd, "out.dpk")]);
      assert.notEqual(result.status, 0);
      assert.match(result.stderr + result.stdout, /no files/i);
    } finally {
      r.destroy();
    }
  });

  it("packs a numbered pending CL with mixed actions", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a1\n", "init a"],
        ["b.txt", "b1\n", "add b"],
      ],
    });
    try {
      const cl = r.newCl("mixed CL");
      r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      r.open("add", ["c.txt"], { cl, content: "c-new\n" });
      r.open("delete", ["b.txt"], { cl });

      const dpk = packToTemp(r, cl);
      const stat = fs.statSync(dpk);
      assert.ok(stat.size > 0);
    } finally {
      r.destroy();
    }
  });

  it("packs a submitted CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "init"]] });
    try {
      r.open("edit", ["a.txt"], { content: "a2\n" });
      const sub = r.runSd(["submit", "-d", "second"]);
      const m = sub.stdout.match(/submitted as\s+([0-9a-f]{7,40})/);
      assert.ok(m, sub.stdout);
      const cl = m![1];

      const dpk = packToTemp(r, cl);
      const out = fs.readFileSync(dpk);
      assert.equal(out.slice(0, 4).toString("hex"), "504b0304");
    } finally {
      r.destroy();
    }
  });

  it("packs binary files without mangling", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["doc.bin", "anchor\n", "init"]] });
    try {
      const bytes = Buffer.from([0x00, 0x01, 0x02, 0xff, 0xfe, 0xfd, 0x10, 0x00, 0x20]);
      r.writeBytes("doc.bin", bytes);
      // Binary content cannot go through open()'s string content path. Write
      // the bytes, then force auto-discovery to open the file before packing.
      r.runSd(["opened"]);
      packToTemp(r, "default");
    } finally {
      r.destroy();
    }
  });
});

describe("sd pack / apply round-trip", () => {
  it("round-trips a single edit between two clones", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      a.open("edit", ["a.txt"], { content: "v2-from-a\n" });
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.match(ap.stdout, /Change\s+\S+\s+created with 1 open file\(s\)/);
      assert.match(ap.stdout, /\/\/depot\/a\.txt\S* - opened for edit/);
      assert.equal(b.readFile("a.txt"), "v2-from-a\n");

      const op = b.runSd(["opened", "-a"]);
      assert.match(op.stdout, /\/\/depot\/a\.txt#\S+ - edit/);
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips an add", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      a.open("add", ["brand-new.txt"], { content: "hello world\n" });
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.match(ap.stdout, /\/\/depot\/brand-new\.txt\S* - opened for add/);
      assert.equal(b.readFile("brand-new.txt"), "hello world\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips a delete", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["doomed.txt", "bye\n", "init"]] });
    const b = new TestRepo({ seed: [["doomed.txt", "bye\n", "init"]] });
    try {
      a.open("delete", ["doomed.txt"]);
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.match(ap.stdout, /\/\/depot\/doomed\.txt\S* - opened for delete/);
      assert.ok(!b.exists("doomed.txt"), "delete must remove from working tree");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips a binary file byte-for-byte", { skip: skipAll }, () => {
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
      a.runSd(["opened"]);
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      const got = b.readBytes("img.bin");
      assert.equal(got.length, payload.length);
      assert.ok(got.equals(payload), "binary content must survive round trip");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("round-trips a multi-file mixed CL", { skip: skipAll }, () => {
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
      a.open("edit", ["a.txt"], { content: "a2\n" });
      a.open("delete", ["doomed.txt"]);
      a.open("add", ["brand-new.txt"], { content: "hi\n" });

      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));
      const ap = b.runSd(["apply", "in.dpk"]);
      assert.equal(ap.status, 0, ap.stderr);
      assert.match(ap.stdout, /3 open file\(s\)/);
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
  it("refuses to apply when target file is already opened", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      a.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      b.open("edit", ["a.txt"], { content: "b-local\n" });

      const ap = b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0);
      assert.match(ap.stderr + ap.stdout, /already opened/i);
      // Working tree untouched by preflight failure: b's own opened content
      // survives, the pack's v2 bytes were not written.
      assert.equal(b.readFile("a.txt"), "b-local\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply add when target already exists", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      a.open("add", ["new.txt"], { content: "hello\n" });
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      b.writeFile("new.txt", "squat\n");
      const ap = b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0);
      // Either the auto-discovery marks the squatter as opened for add
      // (already opened error) or the add-target-exists guard fires.
      // Both messages contain the offending path.
      assert.match(ap.stderr + ap.stdout, /new\.txt.*(already exists|already opened)/i);
      assert.equal(b.readFile("new.txt"), "squat\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply edit when base-rev mismatches; -f bypasses", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      a.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      // Diverge b's HEAD blob from the pack's orig.
      b.externalCommit("a.txt", "v1-different\n", "diverge");

      const fail = b.runSd(["apply", "in.dpk"]);
      assert.notEqual(fail.status, 0);
      assert.match(fail.stderr + fail.stdout, /base revision mismatch/i);
      assert.equal(b.readFile("a.txt"), "v1-different\n", "tree untouched on refusal");

      const force = b.runSd(["apply", "-f", "in.dpk"]);
      assert.equal(force.status, 0, force.stderr);
      assert.equal(b.readFile("a.txt"), "v2\n");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses to apply edit when target does not exist", { skip: skipAll }, () => {
    const a = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    const b = new TestRepo({ seed: [["seed.txt", "s\n", "init"]] });
    try {
      a.open("edit", ["a.txt"], { content: "v2\n" });
      const dpk = packToTemp(a, "default", "out.dpk");
      fs.copyFileSync(dpk, path.join(b.cwd, "in.dpk"));

      const ap = b.runSd(["apply", "in.dpk"]);
      assert.notEqual(ap.status, 0);
      assert.match(ap.stderr + ap.stdout, /does not exist/i);
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("refuses a corrupt archive (missing _MANIFEST)", { skip: skipAll }, () => {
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
      const ap = r.runSd(["apply", bogus]);
      assert.notEqual(ap.status, 0);
      assert.match(ap.stderr + ap.stdout, /_MANIFEST|valid \.dpk|invalid/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to apply a non-existent .dpk file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const ap = r.runSd(["apply", path.join(r.cwd, "nope.dpk")]);
      assert.notEqual(ap.status, 0);
      assert.match(ap.stderr + ap.stdout, /does not exist/i);
    } finally {
      r.destroy();
    }
  });
});

describe("sd pack / output stability", () => {
  it("emits deterministic seqno order via lexicographic sort", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["zeta.txt", "z\n", "init z"],
        ["alpha.txt", "a\n", "init a"],
        ["middle.txt", "m\n", "init m"],
      ],
    });
    try {
      r.open("edit", ["zeta.txt"], { content: "z2\n" });
      r.open("edit", ["alpha.txt"], { content: "a2\n" });
      r.open("edit", ["middle.txt"], { content: "m2\n" });

      const out = r.runSd(["pack", "default", "-o", path.join(r.cwd, "first.dpk")]);
      assert.equal(out.status, 0, out.stderr);
      // The body after the "Packed change ..." header lists files in
      // lexicographic depot order. Filter to file lines only.
      const lines = out.stdout
        .trim()
        .split("\n")
        .filter((l) => /\/\/depot\/[^ ]+#\d+ - (edit|add|delete)/.test(l));
      assert.equal(lines.length, 3, `expected 3 file lines, got:\n${out.stdout}`);
      assert.match(lines[0], /\/\/depot\/alpha\.txt/);
      assert.match(lines[1], /\/\/depot\/middle\.txt/);
      assert.match(lines[2], /\/\/depot\/zeta\.txt/);
    } finally {
      r.destroy();
    }
  });
});

describe("sd apply -c <cl>", () => {
  // Build a source repo, pack default, then in a fresh repo apply into a
  // chosen target. Use the source-repo file content as a verified payload.
  function makeSourceDpk(): { dpk: string; cleanup: () => void } {
    const src = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    src.open("edit", ["payload.txt"], { content: "v2\n" });
    const dpk = path.join(src.cwd, "src.dpk");
    const out = src.runSd(["pack", "default", "-o", dpk]);
    assert.equal(out.status, 0, out.stderr);
    const buf = fs.readFileSync(dpk);
    const stash = path.join(src.cwd, "stash.dpk");
    fs.writeFileSync(stash, buf);
    return { dpk: stash, cleanup: () => src.destroy() };
  }

  it("applies into default CL and reports 'updated'", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      const out = dst.runSd(["apply", "-c", "default", src.dpk]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /Change\s+default\s+updated with 1 open file\(s\)/);
      const opened = dst.runSd(["opened", "-c", "default"]);
      assert.equal(opened.status, 0);
      assert.match(opened.stdout, /payload\.txt/);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("applies into a named pending CL, minting it if absent", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      // Mint a throwaway CL just to discover this repo's clonePrefix,
      // then target a fresh number that has not yet been allocated.
      const probe = dst.newCl("probe");
      const prefix = probe.split(".")[0];
      const cl = `${prefix}.999`;
      const out = dst.runSd(["apply", "-c", cl, src.dpk]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(`Change\\s+${cl}\\s+updated with 1 open file\\(s\\)`));
      const opened = dst.runSd(["opened", "-c", cl]);
      assert.equal(opened.status, 0);
      assert.match(opened.stdout, /payload\.txt/);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("applies into a named (non-numeric) CL", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      const out = dst.runSd(["apply", "-c", "fix-auth", src.dpk]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /Change\s+fix-auth\s+updated with 1 open file\(s\)/);
      const opened = dst.runSd(["opened", "-c", "fix-auth"]);
      assert.equal(opened.status, 0);
      assert.match(opened.stdout, /payload\.txt/);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("appends into an already-existing pending CL and preserves description", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({
      seed: [
        ["payload.txt", "v1\n", "init"],
        ["other.txt", "o\n", "init"],
      ],
    });
    try {
      const cl = dst.newCl("handcrafted CL");

      dst.open("edit", ["other.txt"], { cl });

      const out = dst.runSd(["apply", "-c", cl, src.dpk]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(`Change\\s+${cl}\\s+updated with 1 open file\\(s\\)`));

      const form = dst.runSd(["change", "-o", cl]);
      assert.equal(form.status, 0);
      assert.match(form.stdout, /handcrafted CL/);

      const opened = dst.runSd(["opened", "-c", cl]);
      assert.equal(opened.status, 0);
      assert.match(opened.stdout, /payload\.txt/);
      assert.match(opened.stdout, /other\.txt/);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("refuses a commit sha as a -c apply target (not a pending CL)", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({
      seed: [
        ["payload.txt", "v1\n", "init"],
        ["other.txt", "x\n", "init"],
      ],
    });
    try {
      dst.open("edit", ["other.txt"], { content: "x2\n" });
      const submit = dst.runSd(["submit", "-d", "submitted CL"]);
      assert.equal(submit.status, 0, submit.stderr);
      const clMatch = submit.stdout.match(/submitted as\s+([0-9a-f]{7,40})/i);
      assert.ok(clMatch, `no submitted sha: ${submit.stdout}`);
      const submittedSha = clMatch[1];

      // A submitted change is identified by its commit sha, which has no dot
      // and so cannot match the `-c` pending-CL name shape. apply must refuse.
      const out = dst.runSd(["apply", "-c", submittedSha, src.dpk]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /not a valid pending changelist name/i);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("refuses an UPPERCASE / mixed-case commit-sha as a -c apply target and mints nothing", { skip: skipAll }, () => {
    const src = makeSourceDpk();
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
        const out = dst.runSd(["apply", "-c", sha, src.dpk]);
        assert.notEqual(out.status, 0, `apply -c ${sha} must be rejected`);
        assert.match(out.stderr + out.stdout, /not a valid pending changelist name/i);
        const opened = dst.runSd(["opened", "-c", sha]);
        assert.doesNotMatch(opened.stdout, /payload\.txt/, `sha-shaped CL ${sha} must not be created`);
      }
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("refuses a malformed -c value", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      const out = dst.runSd(["apply", "-c", "not a cl", src.dpk]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /not a valid pending changelist name/i);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });

  it("defaults still mint a fresh CL when -c is omitted", { skip: skipAll }, () => {
    const src = makeSourceDpk();
    const dst = new TestRepo({ seed: [["payload.txt", "v1\n", "init"]] });
    try {
      const out = dst.runSd(["apply", src.dpk]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /Change\s+\S+\s+created with 1 open file\(s\)/);
    } finally {
      dst.destroy();
      src.cleanup();
    }
  });
});

// Phase 4 guard. The user-facing surface is git-native (repo-relative paths),
// but the .dpk manifest is a frozen SDPack interop contract that must keep the
// //depot/<repo-rel> spec so soda archives stay byte-compatible with real
// Source Depot. These tests fail if the //depot purge ever leaks past the
// manifest adapter into the wire format produced by the live `sd pack`.
describe("sd pack / SDPack wire-format byte-compat (frozen)", () => {
  it("emits //depot/ depot+mapped specs in the _MANIFEST", async () => {
    const r = new TestRepo({ seed: [["src/foo.txt", "v1\n", "init"]] });
    try {
      r.open("edit", ["src/foo.txt"], { content: "v2\n" });
      const dpk = packToTemp(r, "default", "wire.dpk");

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
    } finally {
      r.destroy();
    }
  });

  it("round-trips the wire-format records through pack -> apply -> repack unchanged", async () => {
    const src = new TestRepo({ seed: [["src/foo.txt", "v1\n", "init"]] });
    src.open("edit", ["src/foo.txt"], { content: "v2\n" });
    const firstDpk = packToTemp(src, "default", "first.dpk");
    const firstBytes = fs.readFileSync(firstDpk);
    const firstManifest = (await readArchive(firstDpk)).get("_MANIFEST");
    assert.ok(firstManifest, "first archive must contain a _MANIFEST");
    const firstRecords = decodeManifest(firstManifest.toString("utf8")).records;
    src.destroy();

    const dst = new TestRepo({ seed: [["src/foo.txt", "v1\n", "init"]] });
    try {
      const stash = path.join(dst.cwd, "in.dpk");
      fs.writeFileSync(stash, firstBytes);
      const ap = dst.runSd(["apply", "-c", "roundtrip", stash]);
      assert.equal(ap.status, 0, ap.stderr);

      const secondDpk = packToTemp(dst, "roundtrip", "second.dpk");
      const secondManifest = (await readArchive(secondDpk)).get("_MANIFEST");
      assert.ok(secondManifest, "repacked archive must contain a _MANIFEST");
      const secondRecords = decodeManifest(secondManifest.toString("utf8")).records;

      assert.deepEqual(secondRecords, firstRecords, "wire-format records must survive pack -> apply -> repack unchanged");
    } finally {
      dst.destroy();
    }
  });
});
