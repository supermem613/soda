/**
 * One-shot builder: plain tip + committed f.txt (CRLF worktree bytes under
 * core.autocrlf=true). Checked in as test/fixtures/ftxt-autocrlf-seed for
 * zero-git SETUP in pack/shelf/materialize-eol contracts.
 *
 * Run once from repo root: node scripts/build-ftxt-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const plain = path.join(root, "test/fixtures/interlock-plain-seed");
const out = path.join(root, "test/fixtures/ftxt-autocrlf-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "ftxt-seed-build-"));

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
for (const name of fs.readdirSync(plain)) {
  const from = path.join(plain, name);
  const to = path.join(tmp, name === "dot-git" ? ".git" : name);
  fs.cpSync(from, to, { recursive: true });
}

// Enable autocrlf so the committed blob is LF-normalized while worktree stays CRLF.
fs.appendFileSync(path.join(tmp, ".git", "config"), "\n[core]\n\tautocrlf = true\n");
// Pin checkout form so soda's own `* text=auto eol=lf` cannot rewrite the fixture.
fs.writeFileSync(path.join(tmp, ".gitattributes"), "f.txt text eol=crlf\n");
// Match pack-facet / shelf / materialize-eol fixture body.
fs.writeFileSync(path.join(tmp, "f.txt"), "1\r\n2\r\n3\r\n");
git(["add", ".gitattributes", "f.txt"]);
git(["commit", "-qm", "seed f.txt under autocrlf"]);

// Force CRLF worktree bytes after commit (host checkout can land LF).
fs.writeFileSync(path.join(tmp, "f.txt"), "1\r\n2\r\n3\r\n");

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

const head = git(["rev-parse", "HEAD"]).trim();
const blob = git(["rev-parse", "HEAD:f.txt"]).trim();
const cat = git(["cat-file", "-p", "HEAD:f.txt"]);
const st = git(["status", "--porcelain"]);
console.log(
  JSON.stringify(
    {
      out,
      head,
      blob,
      blobBytes: Buffer.from(cat, "binary").toString("hex"),
      porcelain: st,
      worktreeHex: fs.readFileSync(path.join(out, "f.txt")).toString("hex"),
    },
    null,
    2,
  ),
);
fs.rmSync(tmp, { recursive: true, force: true });
