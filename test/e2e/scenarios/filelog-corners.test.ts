import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface FilelogRevision {
  cl: string;
  date: string;
  description: string;
}

interface FilelogFile {
  path: string;
  revisions: FilelogRevision[];
}

function json(res: { stdout: string }): { ok: boolean; command: string; data: { files: FilelogFile[] } } {
  return JSON.parse(res.stdout);
}

describe("sd filelog", () => {
  it("shows the latest revisions for a tracked file in newest-first order", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "one"]] });
    try {
      r.writeFile("a.txt", "two\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "second"]);

      r.writeFile("a.txt", "three\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "third"]);

      const out = await r.runSd(["filelog", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const parsed = json(out);
      assert.equal(parsed.data.files.length, 1);
      assert.equal(parsed.data.files[0].path, "a.txt");
      const revisions = parsed.data.files[0].revisions;
      assert.ok(revisions.length >= 2);
      assert.equal(revisions[0].description, "third");
      assert.equal(revisions[1].description, "second");
    } finally {
      r.destroy();
    }
  });

  it("honors the -m limit for file history", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "one"]] });
    try {
      r.writeFile("a.txt", "two\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "second"]);

      r.writeFile("a.txt", "three\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "third"]);

      r.writeFile("a.txt", "four\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "fourth"]);

      const out = await r.runSd(["filelog", "-m", "1", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const parsed = json(out);
      const revisions = parsed.data.files[0].revisions;
      assert.equal(revisions.length, 1);
      assert.equal(revisions[0].description, "fourth");
    } finally {
      r.destroy();
    }
  });
});
