import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type SdResult = Awaited<ReturnType<TestRepo["runSd"]>>;

interface RestoreRecord {
  path?: string;
  status?: string;
  rev?: string;
  commit?: string;
}

function parseRecords(res: SdResult): RestoreRecord[] {
  assert.equal(res.status, 0, res.stderr);
  const parsed = JSON.parse(res.stdout) as { ok: boolean; data?: RestoreRecord[] };
  assert.equal(parsed.ok, true, res.stdout);
  return parsed.data ?? [];
}

function errorOf(res: SdResult): string {
  assert.notEqual(res.status, 0, "command must fail");
  const parsed = JSON.parse(res.stdout) as { ok: boolean; error?: string; hint?: string };
  assert.equal(parsed.ok, false, res.stdout);
  return `${parsed.error ?? ""}${parsed.hint ? ` (${parsed.hint})` : ""}`;
}

describe("sd restore", () => {
  it("defaults a single-file restore to HEAD when no rev is supplied", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      r.writeFile("a.txt", "work\n");
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const out = await r.runSd(["restore", "-f", "a.txt"]);
      const records = parseRecords(out);
      assert.equal(records.length, 1);
      assert.equal(records[0]?.path, "a.txt");
      assert.equal(records[0]?.status, "restored");
      assert.equal(records[0]?.rev, "HEAD");
      assert.equal(r.readFile("a.txt"), "base\n");
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), headBefore, "HEAD should not move");
    } finally {
      r.destroy();
    }
  });

  it("expands . and ... across all tracked files, with and without @rev", { skip: skipAll }, async () => {
    for (const spec of [".", "..."]) {
      const r = new TestRepo({
        seed: [
          ["a.txt", "base-a\n", "c1"],
          ["b.txt", "base-b\n", "c2"],
        ],
      });
      try {
        r.writeFile("a.txt", "later-a\n");
        r.writeFile("b.txt", "later-b\n");
        r.runGit(["add", "a.txt", "b.txt"]);
        r.runGit(["commit", "-qm", "later"]);

        r.writeFile("a.txt", "work-a\n");
        r.writeFile("b.txt", "work-b\n");

        const defaultOut = await r.runSd(["restore", "-f", spec]);
        const defaultRecords = parseRecords(defaultOut);
        assert.equal(defaultRecords.length, 2);
        assert.deepEqual(defaultRecords.map((record) => record.path), ["a.txt", "b.txt"]);
        assert.equal(r.readFile("a.txt"), "later-a\n");
        assert.equal(r.readFile("b.txt"), "later-b\n");

        r.writeFile("a.txt", "new-a\n");
        r.writeFile("b.txt", "new-b\n");

        const oldOut = await r.runSd(["restore", "-f", `${spec}@HEAD~1`]);
        const oldRecords = parseRecords(oldOut);
        assert.equal(oldRecords.length, 2);
        assert.deepEqual(oldRecords.map((record) => record.path), ["a.txt", "b.txt"]);
        assert.equal(r.readFile("a.txt"), "base-a\n");
        assert.equal(r.readFile("b.txt"), "base-b\n");
      } finally {
        r.destroy();
      }
    }
  });

  it("expands dir/ and glob pathspecs across matched tracked files, with and without @rev", { skip: skipAll }, async () => {
    for (const [spec, expected] of [
      ["src/", ["src/a.ts", "src/b.ts"]],
      ["*.ts", ["a.ts", "b.ts"]],
    ] as Array<[string, string[]]>) {
      const r = new TestRepo({
        seed: [
          ["src/a.ts", "base-a\n", "c1"],
          ["src/b.ts", "base-b\n", "c2"],
          ["a.ts", "base-root-a\n", "c3"],
          ["b.ts", "base-root-b\n", "c4"],
        ],
      });
      try {
        r.writeFile("src/a.ts", "later-a\n");
        r.writeFile("src/b.ts", "later-b\n");
        r.writeFile("a.ts", "later-root-a\n");
        r.writeFile("b.ts", "later-root-b\n");
        r.runGit(["add", "src/a.ts", "src/b.ts", "a.ts", "b.ts"]);
        r.runGit(["commit", "-qm", "later"]);

        r.writeFile("src/a.ts", "work-a\n");
        r.writeFile("src/b.ts", "work-b\n");
        r.writeFile("a.ts", "work-root-a\n");
        r.writeFile("b.ts", "work-root-b\n");

        const defaultOut = await r.runSd(["restore", "-f", spec]);
        const defaultRecords = parseRecords(defaultOut);
        assert.equal(defaultRecords.length, expected.length);
        assert.deepEqual(defaultRecords.map((record) => record.path), expected);
        if (spec === "src/") {
          assert.equal(r.readFile("src/a.ts"), "later-a\n");
          assert.equal(r.readFile("src/b.ts"), "later-b\n");
          assert.equal(r.readFile("a.ts"), "work-root-a\n");
          assert.equal(r.readFile("b.ts"), "work-root-b\n");
        } else {
          assert.equal(r.readFile("src/a.ts"), "work-a\n");
          assert.equal(r.readFile("src/b.ts"), "work-b\n");
          assert.equal(r.readFile("a.ts"), "later-root-a\n");
          assert.equal(r.readFile("b.ts"), "later-root-b\n");
        }

        r.writeFile("src/a.ts", "new-a\n");
        r.writeFile("src/b.ts", "new-b\n");
        r.writeFile("a.ts", "new-root-a\n");
        r.writeFile("b.ts", "new-root-b\n");

        const oldOut = await r.runSd(["restore", "-f", `${spec}@HEAD~1`]);
        const oldRecords = parseRecords(oldOut);
        assert.equal(oldRecords.length, expected.length);
        assert.deepEqual(oldRecords.map((record) => record.path), expected);
        assert.equal(r.readFile("src/a.ts"), spec === "*.ts" ? "new-a\n" : "base-a\n");
        assert.equal(r.readFile("src/b.ts"), spec === "*.ts" ? "new-b\n" : "base-b\n");
        assert.equal(r.readFile("a.ts"), spec === "*.ts" ? "base-root-a\n" : "new-root-a\n");
        assert.equal(r.readFile("b.ts"), spec === "*.ts" ? "base-root-b\n" : "new-root-b\n");
      } finally {
        r.destroy();
      }
    }
  });

  it("shows the full matched set in preview mode", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["src/a.ts", "one\n", "c1"],
        ["src/b.ts", "two\n", "c2"],
        ["top.ts", "top\n", "c3"],
      ],
    });
    try {
      const out = await r.runSd(["restore", "-n", "src/"]);
      const records = parseRecords(out);
      assert.equal(records.length, 2);
      assert.deepEqual(records.map((record) => record.path), ["src/a.ts", "src/b.ts"]);
      assert.equal(records.every((record) => record.status === "preview"), true);
      assert.equal(r.readFile("src/a.ts"), "one\n");
      assert.equal(r.readFile("src/b.ts"), "two\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses a multi-file restore when any matched file is opened without -f and leaves all matches unchanged", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base-a\n", "c1"], ["b.txt", "base-b\n", "c2"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "work-a\n" });
      r.writeFile("b.txt", "work-b\n");

      const out = await r.runSd(["restore", "."]);
      assert.notEqual(out.status, 0, "restore must fail if any matched file is opened without -f");
      assert.match(errorOf(out), /opened|revert|-f/i);
      assert.equal(r.readFile("a.txt"), "work-a\n");
      assert.equal(r.readFile("b.txt"), "work-b\n");
    } finally {
      r.destroy();
    }
  });

  it("expands a bare directory path without a trailing slash", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["src/a.ts", "base-a\n", "c1"],
        ["src/b.ts", "base-b\n", "c2"],
        ["top.ts", "top\n", "c3"],
      ],
    });
    try {
      r.writeFile("src/a.ts", "later-a\n");
      r.writeFile("src/b.ts", "later-b\n");
      r.runGit(["add", "src/a.ts", "src/b.ts"]);
      r.runGit(["commit", "-qm", "later"]);
      r.writeFile("src/a.ts", "work-a\n");
      r.writeFile("src/b.ts", "work-b\n");

      const out = await r.runSd(["restore", "-f", "src@HEAD~1"]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.readFile("src/a.ts"), "base-a\n");
      assert.equal(r.readFile("src/b.ts"), "base-b\n");
      assert.equal(r.readFile("top.ts"), "top\n");
    } finally {
      r.destroy();
    }
  });

  it("resolves relative paths from a subdirectory for ordinary files and dot scopes", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["sub/alpha.txt", "base-a\n", "c1"],
        ["sub/beta.txt", "base-b\n", "c2"],
        ["root.txt", "root\n", "c3"],
      ],
    });
    try {
      const subdir = path.join(r.cwd, "sub");

      r.writeFile("sub/alpha.txt", "work-a\n");
      r.writeFile("sub/beta.txt", "work-b\n");

      const fileOut = await r.runSdIn(subdir, ["restore", "-f", "alpha.txt"]);
      assert.equal(fileOut.status, 0, fileOut.stderr);
      assert.equal(r.readFile("sub/alpha.txt"), "base-a\n");
      assert.equal(r.readFile("sub/beta.txt"), "work-b\n");

      r.writeFile("sub/alpha.txt", "work-a-2\n");
      r.writeFile("sub/beta.txt", "work-b-2\n");

      const dotOut = await r.runSdIn(subdir, ["restore", "-f", "."]);
      assert.equal(dotOut.status, 0, dotOut.stderr);
      assert.equal(r.readFile("sub/alpha.txt"), "base-a\n");
      assert.equal(r.readFile("sub/beta.txt"), "base-b\n");
      assert.equal(r.readFile("root.txt"), "root\n");
    } finally {
      r.destroy();
    }
  });

  it("restores only the named file after a prior mass restore", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "base-a\n", "c1"],
        ["b.txt", "base-b\n", "c2"],
      ],
    });
    try {
      r.writeFile("a.txt", "later-a\n");
      r.writeFile("b.txt", "later-b\n");
      r.runGit(["add", "a.txt", "b.txt"]);
      r.runGit(["commit", "-qm", "later"]);

      r.writeFile("a.txt", "work-a\n");
      r.writeFile("b.txt", "work-b\n");

      const massOut = await r.runSd(["restore", "-f", "*.txt"]);
      assert.equal(parseRecords(massOut).length, 2);
      assert.equal(r.readFile("a.txt"), "later-a\n");
      assert.equal(r.readFile("b.txt"), "later-b\n");

      r.writeFile("a.txt", "again-a\n");
      const singleOut = await r.runSd(["restore", "-f", "a.txt"]);
      assert.equal(parseRecords(singleOut).length, 1);
      assert.equal(r.readFile("a.txt"), "later-a\n");
      assert.equal(r.readFile("b.txt"), "later-b\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses a per-file restore when the file is opened without -f", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "work\n" });
      const out = await r.runSd(["restore", "a.txt"]);
      assert.notEqual(out.status, 0, "restore must fail without -f when the file is opened");
      assert.match(errorOf(out), /opened|revert|-f/i);
      assert.equal(r.readFile("a.txt"), "work\n");
    } finally {
      r.destroy();
    }
  });
});
