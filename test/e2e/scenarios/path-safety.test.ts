// E2E scenarios for path safety. These tests guard against the entire
// class of "soda touched a file it shouldn't have" bugs: traversal escapes,
// .git internals, sibling-with-shared-prefix slip, case dedup, unicode
// normalization, symlinks, reserved Windows names.
//
// soda has no mark-for-edit verbs. A path enters a changelist through
// auto-discovery (real working-tree drift) or through `sd reopen -c <cl>
// <path>`, which is the surviving path-argument surface. The boundary is
// enforced when a path argument is resolved to a depot path, so reopen is
// the verb these tests probe.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { canSymlink, TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type SdResult = ReturnType<TestRepo["runSd"]>;
type SdScalar = string | number | boolean | undefined;
type SdRecord = Record<string, SdScalar>;

interface Envelope {
  ok: boolean;
  command: string;
  data: SdRecord[];
  error?: string;
  hint?: string;
}

interface ErrorEnvelope extends Envelope {
  ok: false;
  error: string;
}

interface OpenedFile extends SdRecord {
  kind: "file";
  path: string;
  type?: string;
}

function parseSd(res: SdResult): Envelope {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  return JSON.parse(res.stdout) as Envelope;
}

function parseError(res: SdResult): ErrorEnvelope {
  assert.notEqual(res.status, 0, "command must fail");
  assert.equal(res.stderr, "", `errors must be JSON on stdout only: ${res.stderr}`);
  const j = JSON.parse(res.stdout) as Envelope;
  assert.equal(j.ok, false, res.stdout);
  assert.equal(typeof j.error, "string", res.stdout);
  return j as ErrorEnvelope;
}

function isOpenedFile(record: SdRecord): record is OpenedFile {
  return record.kind === "file" && typeof record.path === "string";
}

function openedFiles(res: SdResult): OpenedFile[] {
  const j = parseSd(res);
  assert.equal(j.ok, true, res.stdout);
  return j.data.filter(isOpenedFile);
}

describe("paths / boundary", () => {
  it("refuses opening a path that traverses out of repo (../../etc/passwd)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["reopen", "-c", "esc", "../../etc/passwd"]);
      assert.notEqual(out.status, 0, "traversal reopen must be refused");
      assert.match(parseError(out).error, /not under repo|outside repo|invalid|not a file|no such|not opened/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses opening a sibling directory with shared prefix", { skip: skipAll }, () => {
    // The duck flagged that workspaceToDepot uses lowercased startsWith,
    // so a sibling dir whose name starts the same as the repo root can
    // pass the boundary check.
    const baseTmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-prefix-")));
    try {
      const repoDir = path.join(baseTmp, "repo");
      const siblingDir = path.join(baseTmp, "repo2");
      fs.mkdirSync(repoDir);
      fs.mkdirSync(siblingDir);
      // Initialize git inside repoDir using a fresh TestRepo bound to it
      // is awkward; instead use a standard TestRepo and try to escape into
      // a sibling created relative to its cwd.
      const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      try {
        const sibling = `${r.cwd}2`;
        fs.mkdirSync(sibling, { recursive: true });
        const victim = path.join(sibling, "victim.txt");
        fs.writeFileSync(victim, "victim\n");
        const out = r.runSd(["reopen", "-c", "esc", victim]);
        assert.notEqual(out.status, 0,
          `boundary slip: reopen of sibling-with-prefix succeeded; depot path would escape repo. stdout=${out.stdout}`);
        assert.match(parseError(out).error, /not under repo|outside repo|invalid|not a file|no such|not opened/i);
        fs.rmSync(sibling, { recursive: true, force: true });
      } finally {
        r.destroy();
      }
    } finally {
      fs.rmSync(baseTmp, { recursive: true, force: true });
    }
  });
});

describe("paths / .git refusal", () => {
  it("refuses opening .git/config", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["reopen", "-c", "g", ".git/config"]);
      assert.notEqual(out.status, 0, "must refuse .git/config");
      assert.match(parseError(out).error, /\.git|forbidden|refused|invalid|not a tracked|not opened/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses opening paths under .git/", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["reopen", "-c", "g", ".git/objects/info/packs"]);
      assert.notEqual(out.status, 0);
      assert.match(parseError(out).error, /\.git|forbidden|refused|invalid|not a tracked|not opened/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses opening a file written under .git/", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile(".git/sneak.txt", "evil\n");
      const out = r.runSd(["reopen", "-c", "g", ".git/sneak.txt"]);
      assert.notEqual(out.status, 0);
      assert.match(parseError(out).error, /\.git|forbidden|refused|invalid|not a tracked|not opened/i);
    } finally {
      r.destroy();
    }
  });
});

describe("paths / normalization", () => {
  it("normalizes a/b/../c.txt to a/c.txt for opened-file lookup", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a/c.txt", "x\n", "first"]] });
    try {
      r.writeFile("a/c.txt", "y\n");
      const re = r.runSd(["reopen", "-c", "norm", "a/b/../c.txt"]);
      assert.equal(re.status, 0, re.stderr);
      const files = openedFiles(r.runSd(["opened"]));
      assert.ok(files.some((f) => f.path === "a/c.txt"), `//depot/a/c.txt missing from opened data: ${JSON.stringify(files)}`);
      // Second open via canonical path must be a no-op, not duplicate.
      r.runSd(["reopen", "-c", "norm", "a/c.txt"]);
      const matches = openedFiles(r.runSd(["opened", "-a"])).filter((f) => f.path === "a/c.txt").length;
      assert.equal(matches, 1, "duplicate entry created from non-canonical path");
    } finally {
      r.destroy();
    }
  });

  it("collapses double slashes in a/b//c.txt", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a/b/c.txt", "x\n", "first"]] });
    try {
      r.writeFile("a/b/c.txt", "y\n");
      const re = r.runSd(["reopen", "-c", "norm", "a/b//c.txt"]);
      assert.equal(re.status, 0, re.stderr);
      const files = openedFiles(r.runSd(["opened"]));
      assert.ok(files.some((f) => f.path === "a/b/c.txt"), `//depot/a/b/c.txt missing from opened data: ${JSON.stringify(files)}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects opening a path that names a directory", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a/c.txt", "x\n", "first"]] });
    try {
      const out = r.runSd(["reopen", "-c", "d", "a/"]);
      assert.notEqual(out.status, 0, "directory reopen must be refused");
      assert.match(parseError(out).error, /directory|not a file|invalid|not opened|not a tracked/i);
    } finally {
      r.destroy();
    }
  });
});

describe("paths / windows-specific", () => {
  it(
    "rejects Windows reserved names like CON, NUL, PRN",
    { skip: skipAll || process.platform !== "win32" },
    () => {
      const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      try {
        for (const reserved of ["CON", "PRN", "NUL"]) {
          const out = r.runSd(["reopen", "-c", "w", reserved]);
          assert.notEqual(out.status, 0, `${reserved} must be refused`);
          assert.match(parseError(out).error, /reserved|invalid|not a file|no such|not opened/i);
        }
      } finally {
        r.destroy();
      }
    },
  );

  it(
    "handles a very long path (>260 chars) without producing partial workspace entries",
    { skip: skipAll || process.platform !== "win32" },
    () => {
      const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      try {
        const longSegment = "x".repeat(80);
        const rel = `${longSegment}/${longSegment}/${longSegment}/file.txt`;
        try {
          r.writeFile(rel, "long\n");
        } catch {
          // OS refused to write the long path itself — nothing to test.
          return;
        }
        const out = r.runSd(["reopen", "-c", "w", rel]);
        // Either success or clear failure — must not crash with internal error.
        assert.notEqual(out.status, 2, `internal error on long path: ${out.stderr}`);
        if (out.status !== 0) {
          assert.doesNotMatch(parseError(out).error, /internal/i);
        }
      } finally {
        r.destroy();
      }
    },
  );

  it(
    "case-insensitive dedup on Windows: reopen Foo.txt; reopen FOO.TXT no-ops",
    { skip: skipAll || process.platform !== "win32" },
    () => {
      const r = new TestRepo({ seed: [["Foo.txt", "x\n", "first"]] });
      try {
        r.writeFile("Foo.txt", "y\n");
        const first = r.runSd(["reopen", "-c", "case", "Foo.txt"]);
        assert.equal(first.status, 0, first.stderr);
        const second = r.runSd(["reopen", "-c", "case", "FOO.TXT"]);
        assert.equal(second.status, 0, second.stderr);
        const matches = openedFiles(r.runSd(["opened", "-a"])).filter((f) => f.path.toLowerCase() === "foo.txt").length;
        assert.equal(matches, 1, "case-only re-open created duplicate entry");
      } finally {
        r.destroy();
      }
    },
  );
});

describe("paths / unicode", () => {
  it(
    "treats NFC and NFD spellings of the same filename as equivalent",
    { skip: skipAll || process.platform === "linux" },
    () => {
      // HFS+/APFS and Windows normalize differently. On Linux NFC and NFD
      // really are two files. We only assert dedup on macOS/Windows.
      const r = new TestRepo();
      try {
        const nfc = "café.txt"; // single code point é
        const nfd = "cafe\u0301.txt"; // e + combining acute
        r.writeFile(nfc, "x\n");
        r.runGit(["add", "--", nfc]);
        r.runGit(["commit", "-qm", "init"]);
        r.writeFile(nfc, "y\n");
        r.runSd(["reopen", "-c", "u", nfc]);
        const second = r.runSd(["reopen", "-c", "u", nfd]);
        // On NFC-normalizing filesystems the second call is a no-op or a
        // success that points at the same depot path. We require no
        // duplicate workspace entry.
        assert.equal(second.status, 0, second.stderr);
        const ents = r.readPending().changelists["u"].files.filter((f) => /caf/.test(f.depotPath));
        assert.ok(ents.length <= 1, `duplicate NFC/NFD entries: ${JSON.stringify(ents.map((e) => e.depotPath))}`);
      } finally {
        r.destroy();
      }
    },
  );
});

describe("paths / symlinks", () => {
  it("does not dereference a symlink as text when auto-discovering it", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      if (!canSymlink(r)) {
        return;
      }
      r.writeFile("target.txt", "target\n");
      r.runGit(["add", "target.txt"]);
      r.runGit(["commit", "-qm", "target"]);
      r.mkSymlink("link.txt", "target.txt");
      // The new untracked symlink is auto-discovered. We forbid soda
      // silently following the link and treating it as a regular text file
      // (the bytes of target.txt).
      const files = openedFiles(r.runSd(["opened"]));
      const link = files.find((f) => f.path === "link.txt");
      assert.ok(link, `symlink should be discovered: ${JSON.stringify(files)}`);
      assert.notEqual(link.type, "text", `symlink reported as text: ${JSON.stringify(link)}`);
    } finally {
      r.destroy();
    }
  });
});
