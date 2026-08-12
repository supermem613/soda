/**
 * One-shot: plain tip plus two dangling upstream-advance commits on README.md
 * so lifecycle-hook-boundary can FS-point a bare origin without add/commit/push.
 *
 * advance1: "base\nupstream\n" message "advance origin"
 * advance2: "base\nupstream\nsecond\n" message "advance origin again"
 *
 * Run once: node scripts/build-hook-advance-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const plain = path.join(root, "test/fixtures/interlock-plain-seed");
const out = path.join(root, "test/fixtures/hook-advance-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "hook-advance-seed-build-"));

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

const plainHead = git(["rev-parse", "HEAD"]).trim();

fs.writeFileSync(path.join(tmp, "README.md"), "base\nupstream\n");
git(["add", "README.md"]);
git(["commit", "-qm", "advance origin"]);
const advance1 = git(["rev-parse", "HEAD"]).trim();

fs.writeFileSync(path.join(tmp, "README.md"), "base\nupstream\nsecond\n");
git(["add", "README.md"]);
git(["commit", "-qm", "advance origin again"]);
const advance2 = git(["rev-parse", "HEAD"]).trim();

// Leave main at plain tip; advance commits stay reachable via objects only.
git(["update-ref", "refs/heads/main", plainHead]);
git(["reset", "--hard", plainHead]);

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
      plainHead,
      advance1,
      advance2,
    },
    null,
    2,
  )}\n`,
);

console.log(
  JSON.stringify(
    {
      out,
      plainHead,
      advance1,
      advance2,
      main: fs.readFileSync(path.join(out, "dot-git/refs/heads/main"), "utf8").trim(),
    },
    null,
    2,
  ),
);
