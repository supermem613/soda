/**
 * One-shot: autocrlf-phantom tip plus a dangling origin-advance commit that
 * rewrites conf.txt to "a\\nb\\nc\\n" so phantom-dirty-fast-forward can FS-point
 * bare main without commit/push SETUP.
 *
 * Run once: node scripts/build-phantom-ff-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const phantom = path.join(root, "test/fixtures/autocrlf-phantom-seed");
const out = path.join(root, "test/fixtures/phantom-ff-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "phantom-ff-seed-build-"));

function git(args) {
  return execFileSync("git", args, {
    cwd: tmp,
    encoding: "utf8",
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
fs.writeFileSync(path.join(tmp, "conf.txt"), "a\r\nb\r\n");

const parent = git(["rev-parse", "HEAD"]).trim();
// Match the contract advance: autocrlf off path writes clean LF blob a\nb\nc\n.
fs.appendFileSync(path.join(tmp, ".git", "config"), "\n[core]\n\tautocrlf = false\n");
fs.writeFileSync(path.join(tmp, "conf.txt"), "a\nb\nc\n");
git(["add", "conf.txt"]);
git(["commit", "-qm", "advance origin"]);
const advance = git(["rev-parse", "HEAD"]).trim();
const advanceBlob = git(["rev-parse", "HEAD:conf.txt"]).trim();

// Restore phantom parent tip + CRLF worktree for materialize.
git(["update-ref", "refs/heads/main", parent]);
git(["reset", "--hard", parent]);
// Restore autocrlf=true like the phantom seed (builder flipped it off for the tip).
const cfg = fs.readFileSync(path.join(tmp, ".git", "config"), "utf8");
fs.writeFileSync(
  path.join(tmp, ".git", "config"),
  cfg.replace(/\n\[core\]\n\tautocrlf = false\n/g, "\n").replace(
    /autocrlf = .*/g,
    "autocrlf = true",
  ),
);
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
  `${JSON.stringify({ parent, advance, advanceBlob }, null, 2)}\n`,
);

console.log(
  JSON.stringify(
    {
      out,
      parent,
      advance,
      advanceBlob,
      main: fs.readFileSync(path.join(out, "dot-git/refs/heads/main"), "utf8").trim(),
    },
    null,
    2,
  ),
);
