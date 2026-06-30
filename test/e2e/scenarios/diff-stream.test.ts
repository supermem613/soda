import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface DiffRecord {
  kind?: string;
  path?: string;
  action?: string;
  cl?: string;
  oldPath?: string;
  newPath?: string;
  format?: string;
  additions?: number;
  deletions?: number;
  diff?: string;
  readOnly?: boolean;
  head?: string;
}

async function diffData(r: TestRepo, args: string[]): Promise<DiffRecord[]> {
  const out = await r.runSdRaw(["diff", ...args]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

function metaRecord(data: DiffRecord[]): DiffRecord {
  const rec = data.find((d) => d.kind === "meta");
  assert.ok(rec, "meta record present");
  return rec!;
}

function fileRecord(data: DiffRecord[], pathName: string): DiffRecord {
  const rec = data.find((d) => d.kind === "file" && d.path === pathName);
  assert.ok(rec, `file record for ${pathName} present`);
  return rec!;
}

function commitFile(r: TestRepo, rel: string, content: string, message: string): void {
  r.writeFile(rel, content);
  r.runGit(["add", rel]);
  r.runGit(["commit", "-qm", message]);
}

describe("diff / stream preview", () => {
  it("emits read-only canonical records for an aggregate base-to-tip stream preview", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/feature", baseSha]);
      r.runGit(["checkout", "feature"]);
      commitFile(r, "f.txt", "feature\n", "feature change");

      r.runGit(["checkout", "main"]);
      commitFile(r, "f.txt", "default\n", "default change");

      const data = await diffData(r, ["--stream", "feature"]);
      const meta = metaRecord(data);
      const file = fileRecord(data, "f.txt");
      const featureTip = r.runGit(["rev-parse", "feature"]).stdout.trim();

      assert.equal(meta.kind, "meta", "stream preview includes a meta anchor");
      assert.equal(meta.head, featureTip, "meta head points at the stream tip");

      assert.equal(file.kind, "file", "stream preview includes file records");
      assert.equal(file.path, "f.txt", "file record tracks the changed path");
      assert.equal(file.action, "edit", "stream preview records an edit");
      assert.equal(file.cl, "feature", "stream preview tags the file with the stream name");
      assert.equal(file.readOnly, true, "stream preview records are read-only");
      assert.equal(file.oldPath, "f.txt", "oldPath stays canonical");
      assert.equal(file.newPath, "f.txt", "newPath stays canonical");
      assert.equal(file.format, "unified", "stream preview uses unified diff bundles");
      assert.equal(file.additions, 1, "the preview diff counts the new line");
      assert.equal(file.deletions, 1, "the preview diff counts the removed line");
      assert.match(file.diff ?? "", /-base/, "the preview diff is anchored to the common base");
      assert.match(file.diff ?? "", /\+feature/, "the preview diff reflects the stream tip content");
      assert.doesNotMatch(file.diff ?? "", /default/, "the preview diff does not use the diverged default tip as the base");
    } finally {
      r.destroy();
    }
  });

  it("writes standalone HTML for a stream preview with read-only canonical records", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/feature", baseSha]);
      r.runGit(["checkout", "feature"]);
      commitFile(r, "f.txt", "feature\n", "feature change");

      r.runGit(["checkout", "main"]);
      commitFile(r, "f.txt", "default\n", "default change");

      const outFile = path.join(r.cwd, "stream-vdiff.html");
      const out = await r.runSdRaw(["vdiff", "--stream", "feature", "--html", outFile]);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /"kind":"meta"/);
      assert.match(html, /"kind":"file"/);
      assert.match(html, /"readOnly":true/);
      assert.match(html, /"path":"f.txt"/);
      assert.match(html, /feature/);
      assert.match(html, /base/);
    } finally {
      r.destroy();
    }
  });
});
