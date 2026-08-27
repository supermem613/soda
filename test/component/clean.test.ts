import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

import { TestRepo } from "./harness.js";
import { readArchive } from "../../src/pack/zip.js";

type CleanData = {
  dryRun: boolean;
  includeIgnored: boolean;
  removed: string[];
  planned: string[];
  recovery: string | null;
  count: number;
};

function cleanData(stdout: string): CleanData {
  return (/* SAFETY: asserted as { data: CleanData }. */ JSON.parse(stdout) as { data: CleanData }).data;
}

describe("sd clean", () => {
  it("previews untracked files and a recovery path with -n without deleting anything", async () => {
    const repo = new TestRepo({ seed: [["tracked.txt", "kept\n", "seed"]] });
    try {
      repo.writeFile("junk.txt", "JUNK\n");
      repo.writeFile("sub/nested.txt", "NESTED\n");

      const res = await repo.runSdRaw(["clean", "-n"]);
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const data = cleanData(res.stdout);

      assert.equal(data.dryRun, true);
      assert.ok(data.planned.includes("junk.txt"), `planned should list junk.txt: ${JSON.stringify(data.planned)}`);
      assert.ok(data.planned.includes("sub/nested.txt"), "planned should list nested untracked file");
      assert.equal(data.removed.length, 0, "dry-run removes nothing");
      assert.equal(runtimeTypeName(data.recovery), "string", "dry-run reports the planned recovery path");

      assert.equal(repo.exists("junk.txt"), true, "dry-run leaves the untracked file on disk");
      assert.equal(repo.exists("sub/nested.txt"), true);
      assert.equal(fs.existsSync(/* SAFETY: asserted as string. */ data.recovery as string), false, "dry-run does not write the recovery archive");
    } finally {
      repo.destroy();
    }
  });

  it("removes untracked files and writes a recoverable snapshot", async () => {
    const repo = new TestRepo({ seed: [["tracked.txt", "kept\n", "seed"]] });
    try {
      repo.writeFile("junk.txt", "JUNK\n");
      repo.writeFile("sub/nested.txt", "NESTED\n");

      const res = await repo.runSdRaw(["clean"]);
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const data = cleanData(res.stdout);

      assert.equal(data.dryRun, false);
      assert.ok(data.removed.includes("junk.txt"), `removed should list junk.txt: ${JSON.stringify(data.removed)}`);
      assert.ok(data.removed.includes("sub/nested.txt"));
      assert.equal(repo.exists("junk.txt"), false, "the untracked file is gone");
      assert.equal(repo.exists("sub/nested.txt"), false);
      assert.equal(repo.exists("tracked.txt"), true, "tracked files are never touched");

      const recovery = /* SAFETY: asserted as string. */ data.recovery as string;
      assert.equal(runtimeTypeName(recovery), "string");
      assert.equal(fs.existsSync(recovery), true, "the recovery archive was written");

      const archive = await readArchive(recovery);
      assert.equal(archive.get("junk.txt")?.toString("utf8"), "JUNK\n", "recovery holds the removed bytes");
      assert.equal(archive.get("sub/nested.txt")?.toString("utf8"), "NESTED\n");

      // A recovery snapshot is only real if it round-trips: restoring the bytes
      // brings the removed file back byte-for-byte.
      fs.writeFileSync(repo.abs("junk.txt"), archive.get("junk.txt")!);
      assert.equal(repo.readFile("junk.txt"), "JUNK\n", "the removed file is fully recoverable");
    } finally {
      repo.destroy();
    }
  });

  it("keeps ignored files without -x and removes them with -x", async () => {
    const repo = new TestRepo({ seed: [["tracked.txt", "kept\n", "seed"]] });
    try {
      repo.appendGitignore("debug.log");
      repo.writeFile("keep-me.txt", "KEEP\n");
      repo.writeFile("debug.log", "LOG\n");

      const noX = await repo.runSdRaw(["clean"]);
      assert.equal(noX.status, 0, noX.stderr || noX.stdout);
      const noXData = cleanData(noX.stdout);
      assert.equal(noXData.includeIgnored, false);
      assert.ok(noXData.removed.includes("keep-me.txt"), "untracked non-ignored file is removed");
      assert.equal(repo.exists("debug.log"), true, "ignored file survives a plain clean");
      assert.ok(!noXData.planned.includes("debug.log"), "ignored file is not even a candidate without -x");

      // Re-create the ignored file, then prove -x removes it.
      repo.writeFile("debug.log", "LOG\n");
      const withX = await repo.runSdRaw(["clean", "-x"]);
      assert.equal(withX.status, 0, withX.stderr || withX.stdout);
      const withXData = cleanData(withX.stdout);
      assert.equal(withXData.includeIgnored, true);
      assert.ok(withXData.removed.includes("debug.log"), `-x removes the ignored file: ${JSON.stringify(withXData.removed)}`);
      assert.equal(repo.exists("debug.log"), false, "ignored file is gone after clean -x");
    } finally {
      repo.destroy();
    }
  });

  it("never removes .sd or .git even with -x", async () => {
    const repo = new TestRepo({ seed: [["tracked.txt", "kept\n", "seed"]] });
    try {
      // Force the soda workspace to exist so .sd holds real state to protect.
      assert.equal((await repo.runSdRaw(["opened"])).status, 0);
      assert.equal(repo.exists(".sd"), true, "precondition: soda workspace present");
      assert.equal(repo.exists(".git"), true, "precondition: git store present");

      repo.writeFile("junk.txt", "JUNK\n");

      const res = await repo.runSdRaw(["clean", "-x"]);
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const data = cleanData(res.stdout);

      assert.ok(!data.removed.some((p) => p === ".sd" || p.startsWith(".sd/")), "clean must never remove .sd");
      assert.ok(!data.removed.some((p) => p === ".git" || p.startsWith(".git/")), "clean must never remove .git");
      assert.equal(repo.exists(".sd"), true, "the soda workspace survives clean -x");
      assert.equal(repo.exists(".git"), true, "the git store survives clean -x");
      assert.equal(repo.exists("junk.txt"), false, "ordinary junk is still removed");
    } finally {
      repo.destroy();
    }
  });
});
