/**
 * One-shot: plain tip + .gitattributes + committed src/thing.py + deps.lock
 * (OLD content) for gitattributes-drivers PRODUCT arm without add/commit SETUP.
 *
 * Run once: node scripts/build-gitattributes-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const plain = path.join(root, "test/fixtures/interlock-plain-seed");
const out = path.join(root, "test/fixtures/gitattributes-drivers-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gitattributes-seed-build-"));

const PYTHON_SOURCE = [
  "class Thing:",
  "    def outer(self):",
  "        return 1",
  "",
  "    def inner(self):",
  "        a = 1",
  "        b = 2",
  "        c = 3",
  "        d = 4",
  "        e = 5",
  "        f = 6",
  "        return OLD",
  "",
].join("\n");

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
for (const name of fs.readdirSync(plain)) {
  const from = path.join(plain, name);
  const to = path.join(tmp, name === "dot-git" ? ".git" : name);
  fs.cpSync(from, to, { recursive: true });
}

fs.writeFileSync(path.join(tmp, ".gitattributes"), "*.py diff=python\n*.lock -diff\n");
fs.mkdirSync(path.join(tmp, "src"), { recursive: true });
fs.writeFileSync(path.join(tmp, "src/thing.py"), PYTHON_SOURCE);
fs.writeFileSync(path.join(tmp, "deps.lock"), "alpha\nbeta\n");
git(["add", "-A"]);
git(["commit", "-qm", "seed attribute-driven paths"]);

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

console.log(
  JSON.stringify(
    {
      out,
      head: git(["rev-parse", "HEAD"]).trim(),
      status: git(["status", "--porcelain"]),
    },
    null,
    2,
  ),
);
