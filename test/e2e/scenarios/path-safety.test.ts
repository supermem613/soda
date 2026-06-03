// E2E scenarios for path safety. These tests guard against the entire
// class of "soda touched a file it shouldn't have" bugs: traversal escapes,
// .git internals, sibling-with-shared-prefix slip, case dedup, unicode
// normalization, symlinks, reserved Windows names.
//
// Several of these are EXPECTED to fail today (path safety holes the duck
// flagged). They are deliberately written as red tests so the catalog
// makes them visible.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { canSymlink, TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("paths / boundary", () => {
  it("refuses sd edit of a path that traverses out of repo (../../etc/passwd)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["edit", "../../etc/passwd"]);
      assert.notEqual(out.status, 0, "traversal edit must be refused");
      assert.match(out.stderr + out.stdout, /not under repo|outside repo|invalid|not a file|no such/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses sd edit on a sibling directory with shared prefix", { skip: skipAll }, () => {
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
        const out = r.runSd(["edit", victim]);
        assert.notEqual(out.status, 0,
          `boundary slip: sd edit of sibling-with-prefix succeeded; depot path would escape repo. stdout=${out.stdout}`);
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
  it("refuses sd edit of .git/config", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["edit", ".git/config"]);
      assert.notEqual(out.status, 0, "must refuse .git/config");
      assert.match(out.stderr + out.stdout, /\.git|forbidden|refused|invalid|not a tracked/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses sd edit of paths under .git/", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["edit", ".git/objects/info/packs"]);
      assert.notEqual(out.status, 0);
    } finally {
      r.destroy();
    }
  });

  it("refuses sd add of a file written under .git/", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile(".git/sneak.txt", "evil\n");
      const out = r.runSd(["add", ".git/sneak.txt"]);
      assert.notEqual(out.status, 0);
    } finally {
      r.destroy();
    }
  });
});

describe("paths / normalization", () => {
  it("normalizes a/b/../c.txt to a/c.txt for opened-file lookup", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a/c.txt", "x\n", "first"]] });
    try {
      r.runSd(["edit", "a/b/../c.txt"]);
      const opened = r.runSd(["opened"]);
      assert.match(opened.stdout, /\/\/depot\/a\/c\.txt/);
      // Second open via canonical path must be a no-op, not duplicate.
      r.runSd(["edit", "a/c.txt"]);
      const matches = (r.runSd(["opened", "-a"]).stdout.match(/a\/c\.txt/g) ?? []).length;
      assert.equal(matches, 1, "duplicate entry created from non-canonical path");
    } finally {
      r.destroy();
    }
  });

  it("collapses double slashes in a/b//c.txt", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a/b/c.txt", "x\n", "first"]] });
    try {
      r.runSd(["edit", "a/b//c.txt"]);
      const opened = r.runSd(["opened"]);
      assert.match(opened.stdout, /\/\/depot\/a\/b\/c\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("rejects an edit of a path that names a directory", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a/c.txt", "x\n", "first"]] });
    try {
      const out = r.runSd(["edit", "a/"]);
      assert.notEqual(out.status, 0, "directory edit must be refused");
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
          const out = r.runSd(["edit", reserved]);
          assert.notEqual(out.status, 0, `${reserved} must be refused`);
        }
      } finally {
        r.destroy();
      }
    },
  );

  it(
    "handles a very long path (>260 chars) without producing partial sidecar entries",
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
        const out = r.runSd(["add", rel]);
        // Either success or clear failure — must not crash with internal error.
        assert.notEqual(out.status, 2, `internal error on long path: ${out.stderr}`);
      } finally {
        r.destroy();
      }
    },
  );

  it(
    "case-insensitive dedup on Windows: sd edit Foo.txt; sd edit FOO.TXT no-ops",
    { skip: skipAll || process.platform !== "win32" },
    () => {
      const r = new TestRepo({ seed: [["Foo.txt", "x\n", "first"]] });
      try {
        const first = r.runSd(["edit", "Foo.txt"]);
        assert.equal(first.status, 0, first.stderr);
        const second = r.runSd(["edit", "FOO.TXT"]);
        assert.equal(second.status, 0, second.stderr);
        const matches = (r.runSd(["opened", "-a"]).stdout.match(/foo\.txt/i) ?? []).length;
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
        r.runSd(["edit", nfc]);
        const second = r.runSd(["edit", nfd]);
        // On NFC-normalizing filesystems the second call is a no-op or a
        // success that points at the same depot path. We require no
        // duplicate sidecar entry.
        assert.equal(second.status, 0, second.stderr);
        const ents = r.readPending().changelists["default"].files.filter((f) => /caf/.test(f.depotPath));
        assert.ok(ents.length <= 1, `duplicate NFC/NFD entries: ${JSON.stringify(ents.map((e) => e.depotPath))}`);
      } finally {
        r.destroy();
      }
    },
  );
});

describe("paths / symlinks", () => {
  it("refuses sd edit on a symlink", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      if (!canSymlink(r)) {
        return;
      }
      r.writeFile("target.txt", "target\n");
      r.runGit(["add", "target.txt"]);
      r.runGit(["commit", "-qm", "target"]);
      r.mkSymlink("link.txt", "target.txt");
      r.runGit(["add", "link.txt"]);
      r.runGit(["commit", "-qm", "link"]);
      const out = r.runSd(["edit", "link.txt"]);
      // We accept either: refused explicitly, OR opened with link-aware
      // handling. What we forbid: silently following the link and treating
      // it as a regular file (the bytes of target.txt).
      if (out.status === 0) {
        const opened = r.runSd(["opened"]).stdout;
        assert.doesNotMatch(opened, /link\.txt.*\(text\)/, "symlink reported as text — soda dereferenced it");
      }
    } finally {
      r.destroy();
    }
  });
});
