/**
 * One-shot: plain tip plus one dangling stream tip commit (stream.txt "stream\n")
 * so lifecycle-hook-checkout-boundary can FS-advance HEAD/stream without
 * add/commit/update-ref SETUP. Main stays at plain HEAD; stream tip objects
 * + a matching index live in the fixture for materialize.
 *
 * Run once: node scripts/build-hook-checkout-stream-seed.mjs
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = process.cwd();
const plain = path.join(root, "test/fixtures/interlock-plain-seed");
const out = path.join(root, "test/fixtures/hook-checkout-stream-seed");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "hook-checkout-stream-seed-build-"));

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

fs.writeFileSync(path.join(tmp, "stream.txt"), "stream\n");
git(["add", "stream.txt"]);
git(["commit", "-qm", "stream commit"]);
const streamTip = git(["rev-parse", "HEAD"]).trim();
const streamBlob = git(["rev-parse", "HEAD:stream.txt"]).trim();

// Capture tip index + worktree file before resetting main to plain.
const tipIndex = fs.readFileSync(path.join(tmp, ".git", "index"));
const streamBody = fs.readFileSync(path.join(tmp, "stream.txt"));

// Leave main at plain tip; stream tip stays reachable via objects only.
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

// Store tip placement artifacts outside dot-git so materialize can apply them.
fs.writeFileSync(path.join(out, "tip-index"), tipIndex);
fs.writeFileSync(path.join(out, "stream.txt"), streamBody);
fs.writeFileSync(
  path.join(out, "meta.json"),
  `${JSON.stringify(
    {
      plainHead,
      streamTip,
      streamBlob,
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
      streamTip,
      streamBlob,
      main: fs.readFileSync(path.join(out, "dot-git/refs/heads/main"), "utf8").trim(),
    },
    null,
    2,
  ),
);
