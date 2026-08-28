import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import {
  attribStdoutHasHidden,
  ensureWorkspaceFsParity,
  inspectWorkspaceFsParity,
} from "../../src/workspace/fsParity.js";

function tmpRepo(): string {
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-fs-parity-")));
  fs.mkdirSync(path.join(tmp, ".git"));
  return tmp;
}

describe("fsParity", () => {
  it("attribStdoutHasHidden reads the attribute field, not the path", () => {
    assert.equal(attribStdoutHasHidden("    H                C:\\Users\\hidden\\.sd\r\n"), true);
    assert.equal(attribStdoutHasHidden("A                  C:\\Users\\hidden\\.sd\r\n"), false);
    assert.equal(attribStdoutHasHidden("A  SH              C:\\repo\\.sd\r\n"), true);
  });

  it("ensureWorkspaceFsParity writes /.sd/ exclude idempotently", () => {
    const tmp = tmpRepo();
    try {
      const first = ensureWorkspaceFsParity(tmp, { platform: "linux" });
      assert.equal(first.excludePresent, true);
      assert.equal(first.ok, true);

      const second = ensureWorkspaceFsParity(tmp, { platform: "linux" });
      const body = fs.readFileSync(path.join(tmp, ".git", "info", "exclude"), "utf8");
      const count = body.split(/\r?\n/).filter((line) => line.trim() === "/.sd/").length;
      assert.equal(count, 1);
      assert.equal(second.excludePresent, true);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("on non-Windows platforms never requests Hidden", () => {
    const tmp = tmpRepo();
    try {
      fs.mkdirSync(path.join(tmp, ".sd"));
      let setCalls = 0;
      const report = ensureWorkspaceFsParity(tmp, {
        platform: "linux",
        setHidden: () => {
          setCalls += 1;
          return { ok: true };
        },
      });
      assert.equal(setCalls, 0);
      assert.equal(report.hiddenRequired, false);
      assert.equal(report.hiddenPresent, true);
      assert.equal(report.ok, true);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("on Windows sets Hidden once when the workspace root is a real directory", () => {
    const tmp = tmpRepo();
    try {
      fs.mkdirSync(path.join(tmp, ".sd"));
      let hidden = false;
      let setCalls = 0;
      const deps = {
        platform: "win32" as const,
        readAttrib: () => ({
          ok: true,
          stdout: hidden
            ? `    H                ${path.join(tmp, ".sd")}\r\n`
            : `                     ${path.join(tmp, ".sd")}\r\n`,
        }),
        setHidden: () => {
          setCalls += 1;
          hidden = true;
          return { ok: true };
        },
      };

      const first = ensureWorkspaceFsParity(tmp, deps);
      assert.equal(setCalls, 1);
      assert.equal(first.hiddenRequired, true);
      assert.equal(first.hiddenPresent, true);
      assert.equal(first.ok, true);

      const second = ensureWorkspaceFsParity(tmp, deps);
      assert.equal(setCalls, 1, "already-hidden workspace must not re-run attrib +H");
      assert.equal(second.ok, true);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("skips Hidden for symlink workspaces and reports the issue", () => {
    const tmp = tmpRepo();
    const target = fs.mkdtempSync(path.join(os.tmpdir(), "soda-fs-parity-link-target-"));
    const linkPath = path.join(tmp, ".sd");
    try {
      try {
        fs.symlinkSync(target, linkPath, "dir");
      } catch (error) {
        // Windows without Developer Mode cannot create symlinks; skip cleanly.
        const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ error as NodeJS.ErrnoException).code;
        if (code === "EPERM" || code === "ENOTSUP" || code === "EACCES") {
          return;
        }
        throw error;
      }

      let setCalls = 0;
      const report = ensureWorkspaceFsParity(tmp, {
        platform: "win32",
        setHidden: () => {
          setCalls += 1;
          return { ok: true };
        },
      });
      assert.equal(setCalls, 0);
      assert.equal(report.workspaceIsSymlink, true);
      assert.equal(report.hiddenRequired, false);
      assert.equal(report.ok, false);
      assert.match(report.issues.join(" "), /symlink|reparse/i);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
      fs.rmSync(target, { recursive: true, force: true });
    }
  });

  it("inspectWorkspaceFsParity reports missing exclude without mutating", () => {
    const tmp = tmpRepo();
    try {
      fs.mkdirSync(path.join(tmp, ".sd"));
      const before = inspectWorkspaceFsParity(tmp, { platform: "linux" });
      assert.equal(before.excludePresent, false);
      assert.equal(before.ok, false);
      assert.equal(fs.existsSync(path.join(tmp, ".git", "info", "exclude")), false);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("handles workspace paths that contain spaces on Windows hide", () => {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda fs parity ")));
    const tmp = path.join(root, "my repo");
    fs.mkdirSync(tmp, { recursive: true });
    fs.mkdirSync(path.join(tmp, ".git"));
    fs.mkdirSync(path.join(tmp, ".sd"));
    try {
      let seenPath = "";
      let hidden = false;
      const report = ensureWorkspaceFsParity(tmp, {
        platform: "win32",
        readAttrib: (targetPath) => {
          seenPath = targetPath;
          return {
            ok: true,
            stdout: hidden
              ? `    H                ${targetPath}\r\n`
              : `                     ${targetPath}\r\n`,
          };
        },
        setHidden: (targetPath) => {
          seenPath = targetPath;
          hidden = true;
          return { ok: true };
        },
      });
      assert.ok(seenPath.includes("my repo"));
      assert.equal(hidden, true);
      assert.equal(report.ok, true);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("treats missing attrib as a soft failure after ensure", () => {
    const tmp = tmpRepo();
    try {
      fs.mkdirSync(path.join(tmp, ".sd"));
      const report = ensureWorkspaceFsParity(tmp, {
        platform: "win32",
        readAttrib: () => ({ ok: false, stdout: "", error: "spawn attrib ENOENT" }),
        setHidden: () => ({ ok: false, error: "spawn attrib ENOENT" }),
      });
      assert.equal(report.excludePresent, true);
      assert.equal(report.ok, false);
      assert.match(report.issues.join(" "), /attributes|attrib|ENOENT/i);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
