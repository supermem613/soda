// A file whose content is byte-identical to HEAD can still be reported " M" by
// git when the index carries a stale NON-ZERO cached size: git trusts the size
// mismatch and skips the content read. soda's change discovery must not treat
// such a phantom as an opened edit. `sd diff` is empty for it, so an opened
// record is a no-op that `sd revert` clears yet the next command re-discovers.
// This is a real-git interop test: the stale-index condition cannot arise under
// the in-memory PAL.
//
// Deterministic construction: commit an LF file under `* text=auto`, then
// `git add` a CRLF copy so the index blob stays the normalized LF oid while the
// cached stat size records the larger CRLF byte length, then write the raw LF
// bytes back to disk. git status now reports " M" though the filtered content
// hashes to the HEAD blob. A sibling file is given genuinely different content
// to prove the guard does not hide real edits.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runGitTrusted, runSd } from "./support/real-interop.js";

interface StatusFileRec {
  path: string;
  action?: string;
}

function statusFiles(stdout: string): StatusFileRec[] {
  const payload = JSON.parse(stdout) as { data?: { files?: StatusFileRec[] } };
  return payload.data?.files ?? [];
}

function openedPaths(stdout: string): string[] {
  const payload = JSON.parse(stdout) as {
    data?: { changelists?: Array<{ files?: Array<{ path: string }> }> };
  };
  const cls = payload.data?.changelists ?? [];
  return cls.flatMap((cl) => (cl.files ?? []).map((f) => f.path));
}

describe("sd change discovery ignores phantom (stale-index) edits", () => {
  it("does not open a file whose content equals HEAD despite git status ' M'", async () => {
    const root = mkTempDir("soda-phantom-");
    const home = mkTempDir("soda-phantom-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);

      // `* text=auto` makes git normalize CRLF -> LF into the blob, so a CRLF
      // working copy and an LF working copy hash to the SAME oid.
      fs.writeFileSync(path.join(repoDir, ".gitattributes"), "* text=auto\n");
      const lf = "alpha\nbeta\ngamma\ndelta\n";
      fs.writeFileSync(path.join(repoDir, "phantom.txt"), lf);
      fs.writeFileSync(path.join(repoDir, "real.txt"), lf);
      assert.equal((await runGit(["add", "."], repoDir, env)).status, 0, "git add base");
      assert.equal((await runGit(["commit", "-qm", "base"], repoDir, env)).status, 0, "base commit");

      assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

      // Seed the stale NON-ZERO index size: stage the CRLF copy (index blob is
      // still the normalized LF oid; cached size is the larger CRLF length),
      // then write the raw LF bytes back. runGitTrusted bypasses the git
      // interlock that sd init installed.
      const crlf = lf.replace(/\n/g, "\r\n");
      fs.writeFileSync(path.join(repoDir, "phantom.txt"), crlf);
      assert.equal((await runGitTrusted(["add", "phantom.txt"], repoDir, env)).status, 0, "stage CRLF copy");
      fs.writeFileSync(path.join(repoDir, "phantom.txt"), lf);

      // Precondition: git flags the phantom modified but its diff is EMPTY.
      const porcelain = await runGitTrusted(["status", "--porcelain=v1"], repoDir, env);
      assert.ok(
        porcelain.stdout.includes("phantom.txt"),
        `precondition: git status must flag the phantom: ${JSON.stringify(porcelain.stdout)}`,
      );
      const diff = await runGitTrusted(["diff", "--", "phantom.txt"], repoDir, env);
      assert.equal(diff.stdout.trim(), "", "precondition: the phantom has an empty git diff");

      // A genuine change on the sibling proves the guard does not over-suppress.
      fs.writeFileSync(path.join(repoDir, "real.txt"), "alpha\nBETA-CHANGED\ngamma\ndelta\n");

      const statusRes = await runSd(["status"], repoDir, env);
      assert.equal(statusRes.status, 0, `sd status: ${statusRes.stderr || statusRes.stdout}`);
      const sf = statusFiles(statusRes.stdout);
      assert.equal(
        sf.filter((f) => f.path === "phantom.txt").length,
        0,
        `sd status must NOT open the phantom (content == HEAD): ${JSON.stringify(sf)}`,
      );
      assert.equal(
        sf.filter((f) => f.path === "real.txt").length,
        1,
        `sd status MUST open the genuinely modified sibling: ${JSON.stringify(sf)}`,
      );

      const openedRes = await runSd(["opened"], repoDir, env);
      assert.equal(openedRes.status, 0, `sd opened: ${openedRes.stderr || openedRes.stdout}`);
      const opened = openedPaths(openedRes.stdout);
      assert.equal(
        opened.includes("phantom.txt"),
        false,
        `sd opened must NOT list the phantom: ${JSON.stringify(opened)}`,
      );
      assert.equal(
        opened.includes("real.txt"),
        true,
        `sd opened MUST list the genuinely modified sibling: ${JSON.stringify(opened)}`,
      );
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
