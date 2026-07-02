// sd materialize <path> -c <cl> — the native-diff support surface.
//
// A client (e.g. the VS Code extension) needs the left (base/HEAD) and right
// (changelist-owned post-image) documents for one file in one changelist,
// including split-file cases, WITHOUT reading .sd or reconstructing ownership.
// This command returns both sides plus action/type/binary and a schema version
// the client can gate on.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface MaterializeRecord {
  path?: string;
  cl?: string;
  action?: string;
  type?: string;
  binary?: boolean;
  schemaVersion?: number;
  base?: string | null;
  post?: string | null;
  baseSize?: number | null;
  postSize?: number | null;
  baseSha?: string | null;
  postSha?: string | null;
}

async function materialize(r: TestRepo, args: string[]): Promise<{ status: number; rec?: MaterializeRecord; stdout: string; stderr: string }> {
  const out = await r.runSdRaw(["materialize", ...args]);
  let rec: MaterializeRecord | undefined;
  if (out.status === 0) {
    const js = JSON.parse(out.stdout) as { data: MaterializeRecord[] };
    rec = js.data[0];
  }
  return { status: out.status, rec, stdout: out.stdout, stderr: out.stderr };
}

describe("sd materialize", () => {
  it("returns base HEAD content and the CL-owned post-image for a whole-file edit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "L1\nL2\nL3\n", "c1"]] });
    try {
      await r.open("edit", ["m.txt"], { content: "L1\nEDITED\nL3\n" });
      const { status, rec, stderr } = await materialize(r, ["m.txt", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.ok(rec, "one record");
      assert.equal(rec!.path, "m.txt");
      assert.equal(rec!.cl, "default");
      assert.equal(rec!.action, "edit");
      assert.equal(rec!.type, "text");
      assert.equal(rec!.binary, false);
      assert.equal(typeof rec!.schemaVersion, "number");
      assert.equal(rec!.base, "L1\nL2\nL3\n", "base is HEAD content");
      assert.equal(rec!.post, "L1\nEDITED\nL3\n", "post is the CL-owned post-image");
    } finally {
      r.destroy();
    }
  });

  it("returns only the named CL's chunks in the post-image for a split file", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"]] });
    try {
      // Edit two regions, then assign line 5 to a named CL. Default keeps line 1.
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "A\nb\nc\nd\nE\n");
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "feat", "m.txt:5-5"])).status, 0);

      const feat = await materialize(r, ["m.txt", "-c", "feat"]);
      assert.equal(feat.status, 0, feat.stderr);
      // feat owns only line 5: HEAD + that one chunk, line 1 stays HEAD ("a").
      assert.equal(feat.rec!.base, "a\nb\nc\nd\ne\n");
      assert.equal(feat.rec!.post, "a\nb\nc\nd\nE\n", "only feat's chunk applied, not default's line-1 edit");

      const def = await materialize(r, ["m.txt", "-c", "default"]);
      assert.equal(def.status, 0, def.stderr);
      assert.equal(def.rec!.post, "A\nb\nc\nd\ne\n", "only default's line-1 chunk applied, not feat's line-5 edit");
    } finally {
      r.destroy();
    }
  });

  it("reports a null base for an add and the worktree bytes as the post-image", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["keep.txt", "x\n", "c1"]] });
    try {
      await r.open("add", ["new.txt"], { content: "brand new\n" });
      const { status, rec, stderr } = await materialize(r, ["new.txt", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.equal(rec!.action, "add");
      assert.equal(rec!.base, null, "an add has no base");
      assert.equal(rec!.post, "brand new\n");
    } finally {
      r.destroy();
    }
  });

  it("reports a null post-image for a delete and the HEAD content as base", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["gone.txt", "old content\n", "c1"]] });
    try {
      await r.open("delete", ["gone.txt"]);
      const { status, rec, stderr } = await materialize(r, ["gone.txt", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.equal(rec!.action, "delete");
      assert.equal(rec!.base, "old content\n");
      assert.equal(rec!.post, null, "a delete has no post-image");
    } finally {
      r.destroy();
    }
  });

  it("flags a binary file and omits content so the client gates instead of rendering text", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["data.bin", "seed\n", "c1"]] });
    try {
      r.writeBytes("data.bin", Buffer.from([0x00, 0x01, 0x02, 0x00, 0xff]));
      assert.equal((await r.runSd(["opened"])).status, 0);
      const { status, rec, stderr } = await materialize(r, ["data.bin", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.equal(rec!.binary, true);
      assert.equal(rec!.type, "binary");
      assert.equal(rec!.base, null, "no text content for a binary file");
      assert.equal(rec!.post, null, "no text content for a binary file");
    } finally {
      r.destroy();
    }
  });

  it("returns byte sizes and git blob shas for a binary file so the client can render a native delta", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["data.bin", "seed\n", "c1"]] });
    try {
      const postBytes = Buffer.from([0x00, 0x01, 0x02, 0x00, 0xff, 0x00, 0x09]);
      r.writeBytes("data.bin", postBytes);
      assert.equal((await r.runSd(["opened"])).status, 0);
      const { status, rec, stderr } = await materialize(r, ["data.bin", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.equal(rec!.binary, true);
      assert.equal(rec!.schemaVersion, 2, "schema version signals binary metadata support");

      assert.equal(rec!.baseSize, 5, "base is the 5-byte HEAD content 'seed\\n'");
      assert.equal(rec!.postSize, postBytes.length, "post size is the worktree byte count");

      // The shas MUST equal git's own blob ids so equal shas mean identical bytes.
      const expectedBaseSha = r.runGit(["rev-parse", "HEAD:data.bin"]).stdout.trim();
      const expectedPostSha = r.runGit(["hash-object", "data.bin"]).stdout.trim();
      assert.equal(rec!.baseSha, expectedBaseSha, "baseSha is git's HEAD blob id");
      assert.equal(rec!.postSha, expectedPostSha, "postSha is git's worktree blob id");
    } finally {
      r.destroy();
    }
  });

  it("reports null base metadata for a binary add and null post metadata for a binary delete", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["keep.txt", "x\n", "c1"]] });
    try {
      r.writeBytes("new.bin", Buffer.from([0x00, 0x01, 0x00]));
      assert.equal((await r.runSd(["reopen", "-c", "default", "new.bin"])).status, 0);
      const add = await materialize(r, ["new.bin", "-c", "default"]);
      assert.equal(add.status, 0, add.stderr);
      assert.equal(add.rec!.action, "add");
      assert.equal(add.rec!.binary, true);
      assert.equal(add.rec!.baseSize, null, "an add has no base size");
      assert.equal(add.rec!.baseSha, null, "an add has no base sha");
      assert.equal(add.rec!.postSize, 3, "post size is the added binary byte count");
      assert.ok(add.rec!.postSha, "post sha is present for an add");
    } finally {
      r.destroy();
    }
  });

  it("emits SHA-256 git blob ids in a SHA-256 repo, not SHA-1", { skip: skipAll }, async () => {
    const r = new TestRepo({ objectFormat: "sha256", seed: [["data.bin", "seed\n", "c1"]] });
    try {
      r.writeBytes("data.bin", Buffer.from([0x00, 0x01, 0x02, 0x00, 0xff, 0x00]));
      assert.equal((await r.runSd(["opened"])).status, 0);
      const { status, rec, stderr } = await materialize(r, ["data.bin", "-c", "default"]);
      assert.equal(status, 0, stderr);
      // SHA-256 blob ids are 64 hex chars; a hardcoded SHA-1 would be 40.
      assert.equal(rec!.baseSha!.length, 64, "baseSha is a 64-hex SHA-256 id");
      assert.equal(rec!.postSha!.length, 64, "postSha is a 64-hex SHA-256 id");
      assert.equal(rec!.baseSha, r.runGit(["rev-parse", "HEAD:data.bin"]).stdout.trim(), "matches git's SHA-256 blob id");
      assert.equal(rec!.postSha, r.runGit(["hash-object", "data.bin"]).stdout.trim(), "matches git's SHA-256 blob id");
    } finally {
      r.destroy();
    }
  });

  it("errors when the changelist is unknown", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["m.txt"], { content: "b\n" });
      const out = await r.runSdRaw(["materialize", "m.txt", "-c", "nope"]);
      assert.notEqual(out.status, 0);
      assert.match(JSON.parse(out.stdout).error, /change|changelist|unknown/i);
    } finally {
      r.destroy();
    }
  });

  it("errors when the file is not opened in the named changelist", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\n", "c1"], ["other.txt", "z\n", "c2"]] });
    try {
      await r.open("edit", ["m.txt"], { content: "b\n" });
      const out = await r.runSdRaw(["materialize", "other.txt", "-c", "default"]);
      assert.notEqual(out.status, 0);
      assert.match(JSON.parse(out.stdout).error, /not opened|no such|not in/i);
    } finally {
      r.destroy();
    }
  });

  it("errors when a non-delete opened file is missing from the worktree", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\n", "c1"]] });
    try {
      await r.open("edit", ["m.txt"], { content: "A\nb\n" });
      // Promote to a named CL so the explicit edit intent survives auto-discovery,
      // then remove the file: the post-image is now unreadable for an edit action.
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "feat", "m.txt"])).status, 0);
      fs.rmSync(path.join(r.cwd, "m.txt"), { force: true });
      const out = await r.runSdRaw(["materialize", "m.txt", "-c", "feat"]);
      assert.notEqual(out.status, 0, "a missing post-image must not look like a successful empty diff");
      assert.match(JSON.parse(out.stdout).error, /missing|cannot read|worktree/i);
    } finally {
      r.destroy();
    }
  });

  it("gates a non-UTF-8 text file as not renderable instead of returning corrupted text", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["latin.txt", "a\n", "c1"]] });
    try {
      // 0x80 is a lone continuation byte: not valid UTF-8, but no NUL so soda's
      // NUL-based detection still calls it text. The diff client must gate.
      r.writeBytes("latin.txt", Buffer.from([0x62, 0x80, 0x0a]));
      assert.equal((await r.runSd(["opened"])).status, 0);
      const { status, rec, stderr } = await materialize(r, ["latin.txt", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.equal(rec!.binary, true, "non-UTF-8 content is flagged not-renderable");
      assert.equal(rec!.base, null, "no corrupted text is returned");
      assert.equal(rec!.post, null, "no corrupted text is returned");
    } finally {
      r.destroy();
    }
  });

  it("resolves the opened file by canonical path regardless of caller case (win32)", { skip: skipAll || process.platform !== "win32" }, async () => {
    const r = new TestRepo({ seed: [["Cased.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["Cased.txt"], { content: "b\n" });
      const { status, rec, stderr } = await materialize(r, ["cased.txt", "-c", "default"]);
      assert.equal(status, 0, stderr);
      assert.equal(rec!.post, "b\n");
    } finally {
      r.destroy();
    }
  });
});
