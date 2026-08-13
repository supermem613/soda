/**
 * One-shot builder: tip with only src/keep.txt + docs/skip.txt for sparse-cone contracts.
 * Run: node scripts/build-sparse-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const out = path.join(root, "test/fixtures/sparse-cone-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "sparse-seed-build-"));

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

const emptyGlobal = path.join(tmp, "empty-global");
fs.writeFileSync(emptyGlobal, "");
git(["init", "-b", "main"]);
fs.writeFileSync(
  path.join(tmp, ".git", "config"),
  `[core]
	repositoryformatversion = 0
	filemode = false
	bare = false
	logallrefupdates = true
	ignorecase = true
[user]
	name = Soda Fixture
	email = fixture@soda.test
[maintenance]
	auto = false
[gc]
	auto = 0
`,
);
fs.mkdirSync(path.join(tmp, "src"), { recursive: true });
fs.mkdirSync(path.join(tmp, "docs"), { recursive: true });
fs.writeFileSync(path.join(tmp, "src", "keep.txt"), "keep\n");
fs.writeFileSync(path.join(tmp, "docs", "skip.txt"), "skip\n");
// Stage only cone paths so empty-global never enters the tip tree.
git(["add", "src/keep.txt", "docs/skip.txt"]);
git(["commit", "-qm", "add files"]);
fs.rmSync(emptyGlobal, { force: true });

if (fs.existsSync(out)) {
  fs.rmSync(out, { recursive: true, force: true });
}
fs.mkdirSync(out, { recursive: true });
for (const name of fs.readdirSync(tmp)) {
  const from = path.join(tmp, name);
  const to = path.join(out, name === ".git" ? "dot-git" : name);
  fs.cpSync(from, to, { recursive: true });
}

console.log(
  JSON.stringify(
    {
      out,
      head: git(["rev-parse", "HEAD"]).trim(),
      tree: git(["ls-tree", "-r", "--name-only", "HEAD"]).trim().split(/\r?\n/),
    },
    null,
    2,
  ),
);
fs.rmSync(tmp, { recursive: true, force: true });
