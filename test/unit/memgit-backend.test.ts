import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitBackend } from "../../src/platform/memgit/backend.js";

function gitEnv(dir: string, extra?: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    ...extra,
  };
}

function realGit(dir: string, args: string[], input?: Buffer, extra?: NodeJS.ProcessEnv): { status: number; stdout: string } {
  const r = spawnSync("git", args, { cwd: dir, env: gitEnv(dir, extra), input });
  return { status: r.status ?? -1, stdout: (r.stdout ?? Buffer.alloc(0)).toString("utf8") };
}

function mkRepo(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "backend-")));
  assert.equal(spawnSync("git", ["init", "-q", "-b", "main", dir], { env: gitEnv(dir) }).status, 0);
  return dir;
}

function configIdentity(dir: string, be: MemGitBackend): void {
  assert.equal(realGit(dir, ["config", "user.name", "Tester"]).status, 0);
  assert.equal(realGit(dir, ["config", "user.email", "tester@example.com"]).status, 0);
  assert.equal(be.run(["config", "user.name", "Tester"], { cwd: dir }).status, 0);
  assert.equal(be.run(["config", "user.email", "tester@example.com"], { cwd: dir }).status, 0);
}

function commitMirror(dir: string, be: MemGitBackend, rel: string, content: string, message: string): void {
  fs.writeFileSync(path.join(dir, rel), content);
  assert.equal(realGit(dir, ["add", "."]).status, 0);
  assert.equal(realGit(dir, ["commit", "-m", message]).status, 0);
  assert.equal(be.run(["add", "."], { cwd: dir }).status, 0);
  assert.equal(be.run(["commit", "-m", message], { cwd: dir }).status, 0);
}

describe("MemGitBackend matches real git for the plumbing subset", () => {
  it("hash-object (-w and no-write) matches git", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      for (const content of [Buffer.from("hello\n"), Buffer.from([0, 1, 2, 255])]) {
        const real = realGit(dir, ["hash-object", "--stdin"], content).stdout.trim();
        const mine = be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: content }).stdout.toString().trim();
        assert.equal(mine, real);
        const noWrite = be.run(["hash-object", "--stdin"], { cwd: dir, stdin: content }).stdout.toString().trim();
        assert.equal(noWrite, real);
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("scratch-index write-tree matches git's write-tree", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const idx = path.join(dir, "scratch-idx");
      const env = { GIT_INDEX_FILE: idx };
      const blob = (s: string): string =>
        be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: Buffer.from(s) }).stdout.toString().trim();
      const realBlob = (s: string): string => realGit(dir, ["hash-object", "-w", "--stdin"], Buffer.from(s)).stdout.trim();

      const entries: Array<[string, string, string]> = [
        ["100644", "a.txt", "a\n"],
        ["100644", "dir/b.txt", "b\n"],
        ["100755", "dir/run.sh", "#!/bin/sh\n"],
      ];
      // real git via its own scratch index
      const realIdx = path.join(dir, "real-idx");
      for (const [mode, p, content] of entries) {
        const oid = realBlob(content);
        realGit(dir, ["update-index", "--add", "--cacheinfo", `${mode},${oid},${p}`], undefined, { GIT_INDEX_FILE: realIdx });
      }
      const realTree = realGit(dir, ["write-tree"], undefined, { GIT_INDEX_FILE: realIdx }).stdout.trim();
      // backend
      for (const [mode, p, content] of entries) {
        const oid = blob(content);
        be.run(["update-index", "--add", "--cacheinfo", `${mode},${oid},${p}`], { cwd: dir, env });
      }
      const mineTree = be.run(["write-tree"], { cwd: dir, env }).stdout.toString().trim();
      assert.equal(mineTree, realTree);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("commit-tree + update-ref + rev-parse/cat-file/rev-list round-trip internally", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const blob = be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: Buffer.from("x\n") }).stdout.toString().trim();
      const idx = path.join(dir, "i");
      const env = { GIT_INDEX_FILE: idx };
      be.run(["update-index", "--add", "--cacheinfo", `100644,${blob},f.txt`], { cwd: dir, env });
      const tree = be.run(["write-tree"], { cwd: dir, env }).stdout.toString().trim();

      const c1 = be.run(["commit-tree", tree, "-m", "first"], { cwd: dir }).stdout.toString().trim();
      be.run(["update-ref", "--no-deref", "HEAD", c1], { cwd: dir });
      assert.equal(be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString().trim(), c1);
      assert.equal(be.run(["cat-file", "-t", c1], { cwd: dir }).stdout.toString().trim(), "commit");

      const c2 = be.run(["commit-tree", tree, "-p", c1, "-m", "second"], { cwd: dir }).stdout.toString().trim();
      be.run(["update-ref", "--no-deref", "HEAD", c2], { cwd: dir });
      assert.equal(be.run(["rev-list", c2, "--count"], { cwd: dir }).stdout.toString().trim(), "2");
      assert.equal(be.run(["rev-list", `${c1}..${c2}`, "--count"], { cwd: dir }).stdout.toString().trim(), "1");
      assert.equal(be.run(["merge-base", "--is-ancestor", c1, c2], { cwd: dir }).status, 0);
      assert.equal(be.run(["merge-base", "--is-ancestor", c2, c1], { cwd: dir }).status, 1);

      // <ref>:<path> blob lookup + batch-check
      assert.equal(be.run(["rev-parse", `${c1}^{commit}`], { cwd: dir }).stdout.toString().trim(), c1);
      const bc = be.run(["cat-file", "--batch-check"], { cwd: dir, stdin: Buffer.from(`HEAD:f.txt\nHEAD:missing\n`) }).stdout.toString();
      assert.match(bc, new RegExp(`^${blob} blob 2`));
      assert.match(bc, /HEAD:missing missing/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("ls-tree -r matches git (with and without --name-only)", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const blob = (s: string): string =>
        be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: Buffer.from(s) }).stdout.toString().trim();
      const idx = path.join(dir, "i");
      const env = { GIT_INDEX_FILE: idx };
      be.run(["update-index", "--add", "--cacheinfo", `100644,${blob("a\n")},a.txt`], { cwd: dir, env });
      be.run(["update-index", "--add", "--cacheinfo", `100644,${blob("c\n")},dir/c.txt`], { cwd: dir, env });
      const tree = be.run(["write-tree"], { cwd: dir, env }).stdout.toString().trim();
      const c = be.run(["commit-tree", tree, "-m", "c"], { cwd: dir }).stdout.toString().trim();
      be.run(["update-ref", "--no-deref", "HEAD", c], { cwd: dir });

      const full = be.run(["ls-tree", "-r", "HEAD"], { cwd: dir }).stdout.toString();
      assert.match(full, /100644 blob [0-9a-f]{40}\ta\.txt\n/);
      assert.match(full, /100644 blob [0-9a-f]{40}\tdir\/c\.txt\n/);
      const names = be.run(["ls-tree", "-r", "--name-only", "HEAD"], { cwd: dir }).stdout.toString();
      assert.equal(names, "a.txt\ndir/c.txt\n");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolves linked worktrees through canonical path aliases", () => {
    const dir = mkRepo();
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "backend-worktree-")));
    try {
      const be = new MemGitBackend();
      assert.equal(be.run(["init"], { cwd: dir }).status, 0);
      configIdentity(dir, be);
      commitMirror(dir, be, "a.txt", "one\n", "one");
      const head = be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString().trim();
      assert.equal(be.run(["update-ref", "refs/sd/streams/feat", head], { cwd: dir }).status, 0);

      const aliasedRoot = path.join(root, "..", path.basename(root));
      const aliasedWorktree = path.join(aliasedRoot, "feat");
      assert.ok(!fs.existsSync(aliasedWorktree), "the worktree target starts absent");
      assert.equal(be.run(["worktree", "add", "--detach", aliasedWorktree, "refs/sd/streams/feat"], { cwd: dir }).status, 0);
      assert.ok(fs.existsSync(aliasedWorktree), "worktree add creates the target before canonical use");

      const canonicalWorktree = path.resolve(aliasedWorktree);
      assert.equal(be.run(["rev-parse", "HEAD"], { cwd: canonicalWorktree }).stdout.toString().trim(), head);
      fs.writeFileSync(path.join(canonicalWorktree, "a.txt"), "two\n");
      assert.equal(be.run(["add", "."], { cwd: canonicalWorktree }).status, 0);
      assert.equal(be.run(["commit", "-m", "two"], { cwd: canonicalWorktree }).status, 0);
      assert.notEqual(
        be.run(["rev-parse", "HEAD"], { cwd: canonicalWorktree }).stdout.toString().trim(),
        head,
        "committing through the canonical path advances the linked in-memory repo",
      );
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("checkout --detach moves HEAD to an earlier commit and materializes the tree", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      assert.equal(be.run(["init"], { cwd: dir }).status, 0);
      configIdentity(dir, be);
      commitMirror(dir, be, "a.txt", "one\n", "one");
      commitMirror(dir, be, "a.txt", "two\n", "two");

      const realTarget = realGit(dir, ["rev-parse", "HEAD~1"]).stdout.trim();
      assert.equal(realGit(dir, ["checkout", "--detach", realTarget]).status, 0);
      const expectedHead = realGit(dir, ["rev-parse", "HEAD"]).stdout.trim();
      const expectedContent = fs.readFileSync(path.join(dir, "a.txt"), "utf8");

      const memTarget = be.run(["rev-parse", "HEAD~1"], { cwd: dir }).stdout.toString().trim();
      assert.equal(be.run(["checkout", "--detach", memTarget], { cwd: dir }).status, 0);
      assert.equal(fs.readFileSync(path.join(dir, "a.txt"), "utf8"), expectedContent);
      assert.equal(be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString().trim(), memTarget);
      assert.equal(expectedHead, realGit(dir, ["rev-parse", "HEAD"]).stdout.trim());
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("reset --hard rewinds HEAD and materializes the tree", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      assert.equal(be.run(["init"], { cwd: dir }).status, 0);
      configIdentity(dir, be);
      commitMirror(dir, be, "a.txt", "one\n", "one");
      commitMirror(dir, be, "a.txt", "two\n", "two");

      const realTarget = realGit(dir, ["rev-parse", "HEAD~1"]).stdout.trim();
      assert.equal(realGit(dir, ["reset", "--hard", realTarget]).status, 0);
      const expectedHead = realGit(dir, ["rev-parse", "HEAD"]).stdout.trim();
      const expectedContent = fs.readFileSync(path.join(dir, "a.txt"), "utf8");

      const memTarget = be.run(["rev-parse", "HEAD~1"], { cwd: dir }).stdout.toString().trim();
      assert.equal(be.run(["reset", "--hard", memTarget], { cwd: dir }).status, 0);
      assert.equal(fs.readFileSync(path.join(dir, "a.txt"), "utf8"), expectedContent);
      assert.equal(be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString().trim(), memTarget);
      assert.equal(expectedHead, realGit(dir, ["rev-parse", "HEAD"]).stdout.trim());
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("merge --ff-only fast-forwards main to a branch tip", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      assert.equal(be.run(["init"], { cwd: dir }).status, 0);
      configIdentity(dir, be);
      commitMirror(dir, be, "a.txt", "base\n", "base");

      assert.equal(realGit(dir, ["branch", "feature"]).status, 0);
      assert.equal(be.run(["branch", "feature"], { cwd: dir }).status, 0);
      assert.equal(realGit(dir, ["checkout", "feature"]).status, 0);
      assert.equal(be.run(["checkout", "feature"], { cwd: dir }).status, 0);
      commitMirror(dir, be, "a.txt", "feature\n", "feature");
      assert.equal(realGit(dir, ["checkout", "main"]).status, 0);
      assert.equal(be.run(["checkout", "main"], { cwd: dir }).status, 0);

      const expectedContent = "feature\n";
      assert.equal(realGit(dir, ["merge", "--ff-only", "feature"]).status, 0);
      assert.equal(fs.readFileSync(path.join(dir, "a.txt"), "utf8"), expectedContent);

      assert.equal(be.run(["merge", "--ff-only", "feature"], { cwd: dir }).status, 0);
      assert.equal(fs.readFileSync(path.join(dir, "a.txt"), "utf8"), expectedContent);
      assert.equal(be.run(["symbolic-ref", "HEAD"], { cwd: dir }).stdout.toString().trim(), "refs/heads/main");
      assert.equal(realGit(dir, ["symbolic-ref", "HEAD"]).stdout.trim(), "refs/heads/main");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("branch create-and-delete mirrors real git ref updates", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      assert.equal(be.run(["init"], { cwd: dir }).status, 0);
      configIdentity(dir, be);
      commitMirror(dir, be, "a.txt", "one\n", "one");

      assert.equal(realGit(dir, ["branch", "feature"]).status, 0);
      assert.equal(be.run(["branch", "feature"], { cwd: dir }).status, 0);
      assert.equal(realGit(dir, ["rev-parse", "--verify", "--quiet", "refs/heads/feature"]).status, 0);
      assert.equal(be.run(["rev-parse", "--verify", "--quiet", "refs/heads/feature"], { cwd: dir }).status, 0);

      assert.equal(realGit(dir, ["branch", "-d", "feature"]).status, 0);
      assert.equal(be.run(["branch", "-d", "feature"], { cwd: dir }).status, 0);
      assert.notEqual(realGit(dir, ["rev-parse", "--verify", "--quiet", "refs/heads/feature"]).status, 0);
      assert.notEqual(be.run(["rev-parse", "--verify", "--quiet", "refs/heads/feature"], { cwd: dir }).status, 0);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("hard-fails out-of-subset verbs with an interop-only hint", () => {
    const be = new MemGitBackend();
    for (const verb of ["gc", "stash", "cherry-pick", "blame"]) {
      const r = be.run([verb], { cwd: "/x" });
      assert.notEqual(r.status, 0, `${verb} should fail`);
      assert.match(r.stderr, /test\/interop/);
      assert.match(r.stderr, /npm run test:interop/);
      assert.match(r.stderr, /not tag real-required/);
    }
  });

  it("delegates merge-file to real git for byte-identical conflict markers", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const ours = path.join(dir, "ours");
      const base = path.join(dir, "base");
      const theirs = path.join(dir, "theirs");
      fs.writeFileSync(base, "L1\nL2\nL3\n");
      fs.writeFileSync(ours, "L1\nOURS\nL3\n");
      fs.writeFileSync(theirs, "L1\nTHEIRS\nL3\n");
      const r = be.run(["merge-file", "-p", ours, base, theirs], { cwd: dir });
      assert.notEqual(r.status, 0, "conflicting merge returns nonzero");
      const out = r.stdout.toString("utf8");
      assert.match(out, /<<<<<<< /);
      assert.match(out, /=======/);
      assert.match(out, />>>>>>> /);
      assert.match(out, /OURS/);
      assert.match(out, /THEIRS/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("config read reports not-set (status 1) so context build treats origin as absent", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      // remote.* config is delegated to the real .git, where an unset key
      // returns status 1 just as production git does.
      const r = be.run(["config", "--get", "remote.origin.url"], { cwd: dir });
      assert.equal(r.status, 1);
      assert.equal(r.stdout.length, 0);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("status --porcelain=v1 -z reports edits, untracked, and deletes vs HEAD", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      fs.writeFileSync(path.join(dir, "a.txt"), "hello\n");
      fs.writeFileSync(path.join(dir, "gone.txt"), "bye\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "first"], { cwd: dir });

      fs.writeFileSync(path.join(dir, "a.txt"), "hello\nworld\n");
      fs.writeFileSync(path.join(dir, "new.txt"), "fresh\n");
      fs.rmSync(path.join(dir, "gone.txt"));

      const out = be
        .run(["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all"], { cwd: dir })
        .stdout.toString("utf8");
      const records = out.split("\0").filter((r) => r.length > 0);
      assert.deepEqual(records.sort(), [" D gone.txt", " M a.txt", "?? new.txt"]);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("status honors a simple .gitignore so ignored files are not reported", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      fs.writeFileSync(path.join(dir, "a.txt"), "hello\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "first"], { cwd: dir });

      fs.writeFileSync(path.join(dir, ".gitignore"), "build/\nnoise.log\n");
      fs.mkdirSync(path.join(dir, "build"));
      fs.writeFileSync(path.join(dir, "build", "out.o"), "x");
      fs.writeFileSync(path.join(dir, "noise.log"), "spam");
      fs.writeFileSync(path.join(dir, "keep.txt"), "y");

      const out = be
        .run(["status", "--porcelain=v1", "-z", "--untracked-files=all"], { cwd: dir })
        .stdout.toString("utf8");
      const records = out.split("\0").filter((r) => r.length > 0);
      assert.ok(records.includes("?? keep.txt"));
      assert.ok(records.includes("?? .gitignore"));
      assert.ok(!records.some((r) => r.includes("build/out.o")), "ignored dir reported");
      assert.ok(!records.some((r) => r.includes("noise.log")), "ignored file reported");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("log honors count limit, --pretty=format, and --author filter", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const commit = (file: string, body: string, msg: string, name: string, email: string): void => {
        fs.writeFileSync(path.join(dir, file), body);
        be.run(["config", "user.name", name], { cwd: dir });
        be.run(["config", "user.email", email], { cwd: dir });
        be.run(["add", "."], { cwd: dir });
        be.run(["commit", "-m", msg], { cwd: dir });
      };
      commit("a.txt", "1\n", "c1", "Alice", "alice@x");
      commit("a.txt", "2\n", "c2", "Bob", "bob@x");
      commit("a.txt", "3\n", "c3", "Alice", "alice@x");

      const two = be
        .run(["log", "-2", "--pretty=format:%H%x09%s", "--date=iso-strict"], { cwd: dir })
        .stdout.toString("utf8")
        .trim()
        .split("\n");
      assert.equal(two.length, 2);
      assert.match(two[0], /^[0-9a-f]{40}\tc3$/);
      assert.match(two[1], /^[0-9a-f]{40}\tc2$/);

      const byAlice = be
        .run(["log", "--pretty=format:%s", "--author=alice"], { cwd: dir })
        .stdout.toString("utf8")
        .trim()
        .split("\n");
      assert.deepEqual(byAlice, ["c3", "c1"]);

      const body = be.run(["log", "-1", "--format=%B"], { cwd: dir }).stdout.toString("utf8").trim();
      assert.equal(body, "c3");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("diff -z --name-status <a>..<b> matches git's A/M/D records", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const commit = (file: string, body: string, msg: string): string => {
        fs.writeFileSync(path.join(dir, file), body);
        be.run(["add", "."], { cwd: dir });
        be.run(["commit", "-m", msg], { cwd: dir });
        return be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString("utf8").trim();
      };
      const c1 = commit("a.txt", "a\n", "c1");
      fs.writeFileSync(path.join(dir, "a.txt"), "a\nb\n");
      fs.writeFileSync(path.join(dir, "new.txt"), "n\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "c2"], { cwd: dir });
      const c2 = be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString("utf8").trim();

      const out = be
        .run(["diff", "-z", "--name-status", "--no-renames", `${c1}..${c2}`], { cwd: dir })
        .stdout.toString("utf8");
      const parts = out.split("\0").filter((p) => p.length > 0);
      assert.deepEqual(parts, ["M", "a.txt", "A", "new.txt"]);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("show --patch of a commit emits a unified diff with a/ b/ headers", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      fs.writeFileSync(path.join(dir, "a.txt"), "hello\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "c1"], { cwd: dir });
      fs.writeFileSync(path.join(dir, "a.txt"), "hello\nworld\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "c2"], { cwd: dir });
      const sha = be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString("utf8").trim();

      const patch = be.run(["show", "--no-color", "--patch", sha], { cwd: dir }).stdout.toString("utf8");
      assert.match(patch, /diff --git a\/a\.txt b\/a\.txt/);
      assert.match(patch, /\+world/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("diff --cached --quiet HEAD reports a clean index as exit 0", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      fs.writeFileSync(path.join(dir, "a.txt"), "hello\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "c1"], { cwd: dir });
      const r = be.run(["diff", "--cached", "--quiet", "HEAD", "--", "a.txt"], { cwd: dir });
      assert.equal(r.status, 0);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("tag create/list/glob/annotated/delete match git's effects", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      fs.writeFileSync(path.join(dir, "a.txt"), "a\n");
      be.run(["add", "."], { cwd: dir });
      be.run(["commit", "-m", "c1"], { cwd: dir });
      const head = be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString("utf8").trim();

      // lightweight create points the tag ref straight at HEAD
      be.run(["tag", "alpha"], { cwd: dir });
      be.run(["tag", "beta"], { cwd: dir });
      assert.equal(be.run(["rev-parse", "alpha"], { cwd: dir }).stdout.toString("utf8").trim(), head);

      // list is sorted; glob filters
      assert.equal(be.run(["tag"], { cwd: dir }).stdout.toString("utf8"), "alpha\nbeta\n");
      assert.equal(be.run(["tag", "--list", "alpha*"], { cwd: dir }).stdout.toString("utf8"), "alpha\n");

      // annotated tag stores a tag object whose message shows under -n
      be.run(["tag", "-a", "rel", "-m", "GA release"], { cwd: dir });
      assert.match(be.run(["tag", "-l", "rel", "-n"], { cwd: dir }).stdout.toString("utf8"), /rel.*GA release/);

      // delete removes the ref
      be.run(["tag", "-d", "beta"], { cwd: dir });
      assert.doesNotMatch(be.run(["tag"], { cwd: dir }).stdout.toString("utf8"), /^beta$/m);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("rev-parse :path resolves the index-stage blob oid", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      fs.writeFileSync(path.join(dir, "a.txt"), "hello\n");
      be.run(["add", "."], { cwd: dir });
      const viaShow = be.run(["hash-object", "--stdin"], { cwd: dir, stdin: Buffer.from("hello\n") })
        .stdout.toString("utf8")
        .trim();
      const viaIndex = be.run(["rev-parse", ":a.txt"], { cwd: dir }).stdout.toString("utf8").trim();
      assert.equal(viaIndex, viaShow);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
