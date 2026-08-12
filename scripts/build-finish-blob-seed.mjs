/**
 * One-shot builder: autocrlf-phantom tip plus a second commit (not on main)
 * with conf.txt = "sidequest\\r\\nkeep\\r\\n" (LF blob). Objects stay in the
 * fixture so finish-blob can FS-point refs/sd/streams/* at that tip without
 * add/commit SETUP.
 *
 * Run once: node scripts/build-finish-blob-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const phantom = path.join(root, "test/fixtures/autocrlf-phantom-seed");
const out = path.join(root, "test/fixtures/finish-blob-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "finish-blob-seed-build-"));

function git(args, opts = {}) {
  return execFileSync("git", args, {
    cwd: tmp,
    encoding: "utf8",
    input: opts.input,
    env: {
      ...process.env,
      GIT_CONFIG_GLOBAL: path.join(tmp, "empty-global"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
      GIT_AUTHOR_NAME: "Soda Fixture",
      GIT_AUTHOR_EMAIL: "fixture@soda.test",
      GIT_COMMITTER_NAME: "Soda Fixture",
      GIT_COMMITTER_EMAIL: "fixture@soda.test",
    },
  });
}

fs.writeFileSync(path.join(tmp, "empty-global"), "");
for (const name of fs.readdirSync(phantom)) {
  const from = path.join(phantom, name);
  const to = path.join(tmp, name === "dot-git" ? ".git" : name);
  fs.cpSync(from, to, { recursive: true });
}

// Match materializeAutocrlfPhantomSeed worktree force.
fs.writeFileSync(path.join(tmp, "conf.txt"), "a\r\nb\r\n");
const parent = git(["rev-parse", "HEAD"]).trim();

fs.writeFileSync(path.join(tmp, "conf.txt"), "sidequest\r\nkeep\r\n");
git(["add", "conf.txt"]);
git(["commit", "-qm", "sidequest work"]);
const tipCommit = git(["rev-parse", "HEAD"]).trim();
const tipBlob = git(["rev-parse", "HEAD:conf.txt"]).trim();
const tipBlobBytes = Buffer.from(git(["cat-file", "-p", "HEAD:conf.txt"]), "binary");
// Keep tip index so finish-blob can FS-place a worktree on the tip without reset --hard.
fs.copyFileSync(path.join(tmp, ".git", "index"), path.join(tmp, ".git", "soda-tip-index"));

// Leave main at the phantom parent so RealSdRepo origin matches prior tests.
// reset --hard restores index + worktree; tip commit objects stay reachable.
git(["update-ref", "refs/heads/main", parent]);
git(["reset", "--hard", parent]);
fs.writeFileSync(path.join(tmp, "conf.txt"), "a\r\nb\r\n");

if (fs.existsSync(out)) {
  fs.rmSync(out, { recursive: true, force: true });
}
fs.mkdirSync(out, { recursive: true });
for (const name of fs.readdirSync(tmp)) {
  if (name === "empty-global") {
    continue;
  }
  const from = path.join(tmp, name);
  const to = path.join(out, name === ".git" ? "dot-git" : name);
  fs.cpSync(from, to, { recursive: true });
}

fs.writeFileSync(
  path.join(out, "meta.json"),
  `${JSON.stringify(
    {
      parent,
      tipCommit,
      tipBlob,
      tipBlobHex: tipBlobBytes.toString("hex"),
      confCrlf: "sidequest\\r\\nkeep\\r\\n",
    },
    null,
    2,
  )}\n`,
);

console.log(
  JSON.stringify(
    {
      out,
      parent,
      tipCommit,
      tipBlob,
      tipBlobHex: tipBlobBytes.toString("hex"),
      main: fs.readFileSync(path.join(out, "dot-git/refs/heads/main"), "utf8").trim(),
      status: git(["status", "--porcelain"]),
    },
    null,
    2,
  ),
);
