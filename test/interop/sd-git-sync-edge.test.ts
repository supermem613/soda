import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { makeEnv, mkTempDir, runGitTrusted, runSd } from "./support/real-interop.js";

// Interop coverage for the divergence reconciler driven through `sd sync`
// (the pull + publish super-set). `sd pull` shares the same engine without the
// publish half.
//
// Each clone runs sd as a real subprocess against a shared bare remote with its OWN
// isolated HOME so ~/.sd workspace state and the per-repo lock do not coordinate
// across clones. The only cross-clone coordinator is the remote ref
// fast-forward compare-and-swap, which is exactly the mechanism under test.
// These tests prove:
//   1. Two divergent append-only edits union with zero loss.
//   2. A true same-path conflict aborts and changes nothing.
//   3. N concurrent appenders all land under real contention (the friction
//      removal that motivates the command).
//   4. The raw git mechanism rejects a divergent append, the red baseline.
//
// soda is JSON-only: every sd command emits a JSON envelope on stdout, and
// SodaError failures are JSON on stdout too (not human text on stderr). These
// tests parse that JSON.
interface RunResultEnvelope {
  status: number;
  stdout: string;
  stderr: string;
}

interface RepoHarness {
  dir: string;
  home: string;
  env: NodeJS.ProcessEnv;
  destroy: () => void;
}

function makeRepoHarness(dir: string): RepoHarness {
  const home = mkTempDir("soda-real-sync-home-");
  return {
    dir,
    home,
    env: makeEnv(home),
    destroy: () => {
      fs.rmSync(home, { recursive: true, force: true });
    },
  };
}

async function git(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResultEnvelope> {
  const result = await runGitTrusted(args, cwd, env);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

async function sd(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResultEnvelope> {
  const result = await runSd(args, cwd, env);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

function assertSingleJsonEnvelope(stdout: string): { ok?: boolean; data?: Array<Record<string, unknown>> } {
  const trimmed = stdout.trim();
  assert.equal(
    trimmed.split("\n").filter(Boolean).length,
    1,
    `stdout should be exactly one JSON envelope, got: ${JSON.stringify(stdout)}`,
  );
  return JSON.parse(trimmed) as { ok?: boolean; data?: Array<Record<string, unknown>> };
}

function assertProgressStderr(stderr: string, phrases: RegExp[]): void {
  assert.ok(stderr.length > 0, "expected progress output on stderr");
  assert.equal(stderr.includes("\r"), false, "non-TTY progress should not include carriage returns");
  assert.equal(stderr.includes("\u001b"), false, "non-TTY progress should not include ANSI escapes");
  assert.ok(
    stderr.split("\n").filter(Boolean).length >= 1,
    "expected at least one newline-delimited progress line",
  );
  const combined = stderr.toLowerCase();
  assert.ok(
    phrases.some((phrase) => phrase.test(combined)),
    `expected stderr progress to include one of ${phrases.map((phrase) => phrase.toString()).join(", ")}, got ${JSON.stringify(stderr)}`,
  );
}

interface World {
  root: string;
  remote: string;
}

async function newWorld(baseContent: string): Promise<World> {
  const root = mkTempDir("soda-sync-");
  const remote = path.join(root, "remote.git");
  const scratchHome = mkTempDir("soda-real-sync-scratch-home-");
  const scratchEnv = makeEnv(scratchHome);
  try {
    assert.equal((await git(["init", "--bare", "-b", "main", remote], root, scratchEnv)).status, 0);

    const seedDir = path.join(root, "seed");
    fs.mkdirSync(seedDir, { recursive: true });
    const seedRepo = makeRepoHarness(seedDir);
    try {
      const initRes = await sd(["init"], seedDir, seedRepo.env);
      assert.equal(initRes.status, 0, `seed init failed: ${initRes.stderr}`);
      const connectRes = await sd(["connect", remote], seedDir, seedRepo.env);
      assert.equal(connectRes.status, 0, `seed connect failed: ${connectRes.stderr}`);

      await writeRepoConfig(seedDir, "seed", seedRepo.env);
      fs.writeFileSync(path.join(seedDir, "log.jsonl"), baseContent);
      assert.equal((await git(["add", "log.jsonl"], seedDir, seedRepo.env)).status, 0);
      assert.equal((await git(["commit", "-qm", "base"], seedDir, seedRepo.env)).status, 0);
      assert.equal((await git(["push", "-q", "origin", "main"], seedDir, seedRepo.env)).status, 0);
    } finally {
      seedRepo.destroy();
    }
  } finally {
    fs.rmSync(scratchHome, { recursive: true, force: true });
  }

  return { root, remote };
}

interface Clone {
  dir: string;
  env: NodeJS.ProcessEnv;
  home: string;
  destroy: () => void;
}

async function writeRepoConfig(dir: string, name: string, env: NodeJS.ProcessEnv): Promise<void> {
  assert.equal((await git(["config", "user.email", `${name}@t`], dir, env)).status, 0);
  assert.equal((await git(["config", "user.name", name], dir, env)).status, 0);
}

async function makeClone(root: string, remote: string, name: string): Promise<Clone> {
  const dir = path.join(root, `clone-${name}`);
  const repo = makeRepoHarness(dir);
  const c = await sd(["clone", remote, dir], root, repo.env);
  assert.equal(c.status, 0, `clone failed: ${c.stderr}`);
  await writeRepoConfig(dir, name, repo.env);
  return { dir, env: repo.env, home: repo.home, destroy: repo.destroy };
}

/** Append a line to log.jsonl and commit it locally (no push). */
async function appendCommit(c: Clone, line: string): Promise<void> {
  fs.appendFileSync(path.join(c.dir, "log.jsonl"), line);
  await git(["add", "log.jsonl"], c.dir, c.env);
  const r = await git(["commit", "-qm", `append ${line.trim()}`], c.dir, c.env);
  assert.equal(r.status, 0, `commit failed: ${r.stderr}`);
}

/** Read log.jsonl directly from the bare remote's main tip. */
async function remoteLog(remote: string): Promise<string> {
  const home = mkTempDir("soda-real-sync-remote-log-home-");
  try {
    const result = await git(["--git-dir", remote, "show", "main:log.jsonl"], remote, makeEnv(home));
    assert.equal(result.status, 0, `remote log failed: ${result.stderr}`);
    return result.stdout;
  } finally {
    fs.rmSync(home, { recursive: true, force: true });
  }
}

function cleanup(w: World, clones: Clone[] = []): void {
  for (const clone of clones) {
    clone.destroy();
  }
  fs.rmSync(w.root, { recursive: true, force: true });
}

/**
 * Install a pre-receive hook on the bare remote that rejects every push with a
 * fixed message. This stands in for a protected branch, a policy gate, or any
 * server-side hook that declines a push permanently rather than under
 * contention.
 */
function installRejectHook(remote: string, message: string): void {
  const hookDir = path.join(remote, "hooks");
  fs.mkdirSync(hookDir, { recursive: true });
  const hook = path.join(hookDir, "pre-receive");
  fs.writeFileSync(hook, `#!/bin/sh
echo "${message}" 1>&2
exit 1
`);
  fs.chmodSync(hook, 0o755);
}

async function freshRepo(root: string, remote: string, name: string): Promise<Clone> {
  const dir = path.join(root, `fresh-${name}`);
  const repo = makeRepoHarness(dir);
  fs.mkdirSync(dir, { recursive: true });
  const initRes = await sd(["init"], dir, repo.env);
  assert.equal(initRes.status, 0, `fresh init failed: ${initRes.stderr}`);
  const connectRes = await sd(["connect", remote], dir, repo.env);
  assert.equal(connectRes.status, 0, `fresh connect failed: ${connectRes.stderr}`);
  await writeRepoConfig(dir, name, repo.env);
  return { dir, env: repo.env, home: repo.home, destroy: repo.destroy };
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("interop sd sync reconcile", () => {
    it("surfaces a permanent push reject loudly instead of exhausting retries", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        await appendCommit(a, "lA\n");
        installRejectHook(w.remote, "pre-receive hook declined: protected branch");

        const ra = await sd(["sync"], a.dir, a.env);

        assert.notEqual(ra.status, 0, "sync must fail on a permanent push reject");
        const raErr = JSON.parse(ra.stdout).error;
        assert.match(raErr, /pre-receive hook declined|protected branch/i);
        assert.match(raErr, /rejected/i);
        assert.doesNotMatch(
          raErr,
          /could not converge|exhausted/i,
          "a permanent reject must not be reported as retry exhaustion",
        );

        assert.equal(await remoteLog(w.remote), "l0\n");
      } finally {
        cleanup(w, [a]);
      }
    });

    it("sd pull on an ahead branch does not block on opened files", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        await appendCommit(a, "lA\n");
        fs.appendFileSync(path.join(a.dir, "log.jsonl"), "uncommitted\n");
        const open = await sd(["opened"], a.dir, a.env);
        assert.equal(open.status, 0, `opened failed: ${open.stderr}`);
        const openFiles = (JSON.parse(open.stdout).data.changelists ?? []).flatMap(
          (c: { files?: Array<{ path?: string }> }) => c.files ?? [],
        );
        assert.ok(
          openFiles.some((f: { path?: string }) => /log\.jsonl/.test(f.path ?? "")),
          `log.jsonl should be opened: ${open.stdout}`,
        );

        const pull = await sd(["pull"], a.dir, a.env);
        assert.equal(pull.status, 0, `pull must not block on opened files when ahead: ${pull.stderr}`);
        const pullEnvelope = assertSingleJsonEnvelope(pull.stdout);
        const pullRec = (pullEnvelope.data?.[0] as { status?: string }) ?? {};
        assert.equal(pullEnvelope.ok, true);
        assert.match(pullRec.status ?? "", /ahead/i);
        assertProgressStderr(pull.stderr, [/fetch/i, /compare/i, /publish/i, /merge/i, /update/i]);
        assert.equal(await remoteLog(w.remote), "l0\n");
      } finally {
        cleanup(w, [a]);
      }
    });

    it("sd push emits progress on stderr while stdout stays a single JSON envelope", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        await appendCommit(a, "lA\n");

        const push = await sd(["push"], a.dir, a.env);
        assert.equal(push.status, 0, `push failed: ${push.stderr}`);
        const pushEnvelope = assertSingleJsonEnvelope(push.stdout);
        assert.equal(pushEnvelope.ok, true);
        assert.ok(Array.isArray(pushEnvelope.data), "push should return a data array");
        assertProgressStderr(push.stderr, [/fetch/i, /compare/i, /publish/i, /merge/i, /update/i]);
        assert.equal(await remoteLog(w.remote), "l0\nlA\n");
      } finally {
        cleanup(w, [a]);
      }
    });

    it("sd pull -n against an invalid remote surfaces the fetch error", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        const out = await sd(["pull", "-n", "-r", "definitelymissing"], a.dir, a.env);
        assert.notEqual(out.status, 0, "invalid-remote preview must error, not report up-to-date");
        assert.match(out.stderr + out.stdout, /fetch|remote|definitelymissing/i);
        assert.doesNotMatch(out.stdout, /up.to.date/i, "a failed fetch must not masquerade as up-to-date");
      } finally {
        cleanup(w, [a]);
      }
    });

    it("sd push -n against an invalid remote surfaces the fetch error", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        const out = await sd(["push", "-n", "-r", "definitelymissing"], a.dir, a.env);
        assert.notEqual(out.status, 0, "invalid-remote preview must error, not report would-publish");
        assert.match(out.stderr + out.stdout, /fetch|remote|definitelymissing/i);
        assert.doesNotMatch(out.stdout, /would publish/i, "a failed fetch must not masquerade as would-publish");
      } finally {
        cleanup(w, [a]);
      }
    });

    it("sd sync -n against a missing upstream branch reports a pending publish, not up-to-date", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        assert.equal((await git(["checkout", "-q", "-b", "feature"], a.dir, a.env)).status, 0);
        await appendCommit(a, "lA\n");

        const preview = await sd(["sync", "-n"], a.dir, a.env);
        assert.equal(preview.status, 0, `sync -n failed: ${preview.stderr}`);
        const previewRec = JSON.parse(preview.stdout).data[0];
        assert.equal(previewRec.status, "preview");
        assert.ok(previewRec.ahead >= 1, `expected ahead>=1, got ${JSON.stringify(previewRec)}`);
        assert.notEqual(previewRec.status, "up-to-date", "a missing upstream must not report up-to-date");
        assert.equal(
          (await git(["--git-dir", w.remote, "rev-parse", "--verify", "-q", "feature"], w.remote, a.env)).status,
          1,
          "preview must not create the upstream branch",
        );

        const sync = await sd(["sync"], a.dir, a.env);
        assert.equal(sync.status, 0, `sync failed: ${sync.stderr}`);
        assert.equal(
          (await git(["--git-dir", w.remote, "rev-parse", "--verify", "-q", "feature"], w.remote, a.env)).status,
          0,
          "sync must publish the previously missing branch",
        );
      } finally {
        cleanup(w, [a]);
      }
    });

    it("preview on an unborn branch mirrors the real no-commits failure", async () => {
      const w = await newWorld("l0\n");
      const f = await freshRepo(w.root, w.remote, "f");
      try {
        const real = await sd(["pull"], f.dir, f.env);
        assert.notEqual(real.status, 0, "real pull on an unborn branch must error");
        assert.match(JSON.parse(real.stdout).error, /no commits/i);

        for (const verb of [["pull", "-n"], ["sync", "-n"]]) {
          const out = await sd(verb, f.dir, f.env);
          assert.notEqual(out.status, 0, `${verb.join(" ")} on an unborn branch must error`);
          const err = JSON.parse(out.stdout);
          assert.match(err.error, /no commits/i);
          assert.equal(err.ok, false, "unborn preview is an error envelope, not a progress report");
        }
      } finally {
        cleanup(w, [f]);
      }
    });

    it("sd pull omits the pushed field in machine output; sd sync keeps it", async () => {
      const w = await newWorld("l0\n");
      const a = await makeClone(w.root, w.remote, "a");
      try {
        await appendCommit(a, "lA\n");

        const pull = JSON.parse((await sd(["pull"], a.dir, a.env)).stdout);
        assert.equal(pull.ok, true);
        assert.ok(!Object.prototype.hasOwnProperty.call(pull.data[0], "pushed"), "sd pull must omit pushed");

        const sync = JSON.parse((await sd(["sync"], a.dir, a.env)).stdout);
        assert.equal(sync.ok, true);
        assert.ok(Object.prototype.hasOwnProperty.call(sync.data[0], "pushed"), "sd sync must keep pushed");
        assert.equal(sync.data[0].pushed, true, "sync published the ahead commit");
      } finally {
        cleanup(w, [a]);
      }
    });
  });
}
