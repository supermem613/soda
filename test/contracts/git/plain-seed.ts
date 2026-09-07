import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { applyIndexInfoViaFs, writeFullIndexViaFs } from "../../../src/git/indexWrite.js";
import { readLoose, readRef, writeLoose } from "../../../src/git/objectdb.js";
import { buildCommit, buildTree, hashBlob, type TreeEntry } from "../../../src/git/objects.js";
import { isRuntimeNumber } from "../../../src/domain/runtime-type.js";
import { recordDirectGitSpawn } from "../../support/testBackend.js";

const PLAIN_SEED_FIXTURE = path.resolve(process.cwd(), "test/fixtures/interlock-plain-seed");
const PLAIN_SEED_DOT_GIT = path.join(PLAIN_SEED_FIXTURE, "dot-git");
const AUTOCRLF_PHANTOM_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/autocrlf-phantom-seed",
);
const CASE_COLLISION_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/case-collision-seed",
);
const FTXT_AUTOCRLF_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/ftxt-autocrlf-seed",
);
const SPARSE_CONE_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/sparse-cone-seed",
);
const FINISH_BLOB_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/finish-blob-seed",
);
const GITATTRIBUTES_DRIVERS_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/gitattributes-drivers-seed",
);
const HOOK_ADVANCE_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/hook-advance-seed",
);
const HOOK_ADVANCE_SEED_DOT_GIT = path.join(HOOK_ADVANCE_SEED_FIXTURE, "dot-git");
const HOOK_CHECKOUT_STREAM_SEED_FIXTURE = path.resolve(
  process.cwd(),
  "test/fixtures/hook-checkout-stream-seed",
);
const PHANTOM_FF_SEED_FIXTURE = path.resolve(process.cwd(), "test/fixtures/phantom-ff-seed");
const PHANTOM_FF_SEED_DOT_GIT = path.join(PHANTOM_FF_SEED_FIXTURE, "dot-git");

export interface FinishBlobSeedMeta {
  parent: string;
  tipCommit: string;
  tipBlob: string;
}

export interface HookAdvanceSeedMeta {
  plainHead: string;
  advance1: string;
  advance2: string;
}

export interface HookCheckoutStreamSeedMeta {
  plainHead: string;
  streamTip: string;
  streamBlob: string;
}

export interface PhantomFfSeedMeta {
  parent: string;
  advance: string;
  advanceBlob: string;
}

function materializeCheckedInSeed(repoRoot: string, fixtureRoot: string): void {
  for (const name of fs.readdirSync(repoRoot)) {
    fs.rmSync(path.join(repoRoot, name), { recursive: true, force: true });
  }
  // Copy into .git directly. Windows often EPERM on rename(dot-git -> .git).
  for (const name of fs.readdirSync(fixtureRoot)) {
    const from = path.join(fixtureRoot, name);
    const to = path.join(repoRoot, name === "dot-git" ? ".git" : name);
    fs.cpSync(from, to, { recursive: true });
  }
}

/** Zero-git SETUP: copy checked-in plain seed (dot-git contents -> .git). */
export function materializePlainSeed(repoRoot: string): void {
  materializeCheckedInSeed(repoRoot, PLAIN_SEED_FIXTURE);
}

/** Zero-git SETUP: baseline files shared by the filelog pickaxe contracts. */
export function materializeFilelogPickaxeSeed(repoRoot: string): void {
  materializePlainSeed(repoRoot);
  fs.writeFileSync(path.join(repoRoot, "a.txt"), "plain\n");
  fs.writeFileSync(path.join(repoRoot, "b.txt"), "plain\n");
  fs.writeFileSync(path.join(repoRoot, "old.txt"), "plain\n");
  commitRootWorktreeFilesOntoHeadViaFs(
    repoRoot,
    ["a.txt", "b.txt", "old.txt"],
    "initial",
  );
  refreshIndexFromHeadTreeViaFs(repoRoot);
}

/** Zero-git SETUP: baseline files shared by the filelog line-history contracts. */
export function materializeFilelogLineHistorySeed(repoRoot: string): void {
  materializePlainSeed(repoRoot);
  fs.writeFileSync(path.join(repoRoot, "a.txt"), "zero\none\ntwo\nthree\nfour\n");
  fs.writeFileSync(path.join(repoRoot, "old.txt"), "one\ntwo\nthree\nfour\n");
  commitRootWorktreeFilesOntoHeadViaFs(
    repoRoot,
    ["a.txt", "old.txt"],
    "initial old",
  );
  refreshIndexFromHeadTreeViaFs(repoRoot);
}

type FastImportCommit = {
  ref: string;
  from: string;
  merge?: string;
  message: string;
  writes?: readonly { path: string; content: string }[];
  deletes?: readonly string[];
};

function appendFastImportData(parts: string[], value: string): void {
  const bytes = Buffer.from(value, "utf8");
  parts.push(`data ${bytes.length}\n`, value);
}

function runFastImport(
  repoRoot: string,
  commits: readonly FastImportCommit[],
  env: NodeJS.ProcessEnv,
): void {
  const parts: string[] = [];
  let mark = 1;
  for (const commit of commits) {
    parts.push(
      `commit ${commit.ref}\n`,
      `mark :${mark}\n`,
      "author Contract Card <contract@example.com> 0 +0000\n",
      "committer Contract Card <contract@example.com> 0 +0000\n",
    );
    appendFastImportData(parts, `${commit.message}\n`);
    parts.push(`from ${commit.from}\n`);
    if (commit.merge) {
      parts.push(`merge ${commit.merge}\n`);
    }
    for (const file of commit.writes ?? []) {
      parts.push(`M 100644 inline ${file.path}\n`);
      appendFastImportData(parts, file.content);
    }
    for (const file of commit.deletes ?? []) {
      parts.push(`D ${file}\n`);
    }
    mark += 1;
  }
  parts.push("done\n");

  const input = Buffer.from(parts.join(""), "utf8");
  const started = performance.now();
  try {
    const stdout = execFileSync("git", ["fast-import"], {
      cwd: repoRoot,
      env,
      input,
      encoding: "utf8",
    });
    recordDirectGitSpawn(performance.now() - started, {
      argv: ["fast-import"],
      cwd: repoRoot,
      status: 0,
      stdout,
    });
  } catch (error) {
    const result = /* SAFETY: asserted as the standard child-process error shape from execFileSync. */ error as {
      status?: number;
      stdout?: Buffer | string;
      stderr?: Buffer | string;
    };
    const stdout = result.stdout?.toString() ?? "";
    const stderr = result.stderr?.toString() ?? String(error);
    recordDirectGitSpawn(performance.now() - started, {
      argv: ["fast-import"],
      cwd: repoRoot,
      status: isRuntimeNumber(result.status) ? result.status : 1,
      stdout,
      stderr,
    });
    throw new Error(`git fast-import failed: ${stderr}`);
  }
}

function materializeFilelogFastImportWorktree(
  repoRoot: string,
  files: Readonly<Record<string, string>>,
): void {
  for (const rel of ["a.txt", "b.txt", "old.txt", "new.txt"]) {
    fs.rmSync(path.join(repoRoot, rel), { force: true });
  }
  for (const [rel, content] of Object.entries(files)) {
    fs.writeFileSync(path.join(repoRoot, rel), content);
  }
  refreshIndexFromHeadTreeViaFs(repoRoot);
}

function materializeFilelogFastImportSeed(
  repoRoot: string,
  commits: readonly FastImportCommit[],
  files: Readonly<Record<string, string>>,
  env: NodeJS.ProcessEnv,
): void {
  materializePlainSeed(repoRoot);
  const base = readRef(path.join(repoRoot, ".git"), "refs/heads/main");
  if (!base) {
    throw new Error("filelog fast-import seed has no plain main tip");
  }
  runFastImport(
    repoRoot,
    commits.map((commit, index) => index === 0 ? { ...commit, from: base } : commit),
    env,
  );
  materializeFilelogFastImportWorktree(repoRoot, files);
}

/** One-shot Git history for the pickaxe count-change contract. */
export function materializeFilelogPickaxeFastImportSeed(
  repoRoot: string,
  scenario: "count" | "rename" | "path",
  env: NodeJS.ProcessEnv,
): void {
  const baseline = {
    ref: "refs/heads/main",
    from: "",
    message: "initial",
    writes: [
      { path: "a.txt", content: "plain\n" },
      { path: "b.txt", content: "plain\n" },
      { path: "old.txt", content: "plain\n" },
    ],
  } as const;
  if (scenario === "count") {
    materializeFilelogFastImportSeed(
      repoRoot,
      [
        baseline,
        {
          ref: "refs/heads/main",
          from: ":1",
          message: "add needle",
          writes: [{ path: "a.txt", content: "plain\nneedle\n" }],
        },
        {
          ref: "refs/heads/main",
          from: ":2",
          message: "move needle without changing count",
          writes: [{ path: "a.txt", content: "needle\nplain\n" }],
        },
        {
          ref: "refs/heads/main",
          from: ":3",
          message: "remove needle",
          writes: [{ path: "a.txt", content: "plain\n" }],
        },
      ],
      {
        "a.txt": "plain\n",
        "b.txt": "plain\n",
        "old.txt": "plain\n",
      },
      env,
    );
    return;
  }
  if (scenario === "rename") {
    materializeFilelogFastImportSeed(
      repoRoot,
      [
        baseline,
        {
          ref: "refs/heads/main",
          from: ":1",
          message: "add needle before rename",
          writes: [{ path: "old.txt", content: "plain\nneedle\n" }],
        },
        {
          ref: "refs/heads/main",
          from: ":2",
          message: "rename file",
          writes: [{ path: "new.txt", content: "plain\nneedle\n" }],
          deletes: ["old.txt"],
        },
        {
          ref: "refs/heads/main",
          from: ":3",
          message: "move needle without changing count",
          writes: [{ path: "new.txt", content: "needle\nplain\n" }],
        },
        {
          ref: "refs/heads/main",
          from: ":4",
          message: "remove needle after rename",
          writes: [{ path: "new.txt", content: "plain\n" }],
        },
      ],
      {
        "a.txt": "plain\n",
        "b.txt": "plain\n",
        "new.txt": "plain\n",
      },
      env,
    );
    return;
  }
  materializeFilelogFastImportSeed(
    repoRoot,
    [
      baseline,
      {
        ref: "refs/heads/main",
        from: ":1",
        message: "add needle to a",
        writes: [{ path: "a.txt", content: "needle\n" }],
      },
      {
        ref: "refs/heads/main",
        from: ":2",
        message: "add needle to b",
        writes: [{ path: "b.txt", content: "needle\n" }],
      },
    ],
    {
      "a.txt": "needle\n",
      "b.txt": "needle\n",
      "old.txt": "plain\n",
    },
    env,
  );
}

/** One-shot Git history for the line-history range contract. */
export function materializeFilelogLineHistoryFastImportSeed(
  repoRoot: string,
  scenario: "range" | "merge",
  env: NodeJS.ProcessEnv,
): void {
  const baseline = {
    ref: "refs/heads/main",
    from: "",
    message: "initial old",
    writes: [
      { path: "a.txt", content: "zero\none\ntwo\nthree\nfour\n" },
      { path: "old.txt", content: "one\ntwo\nthree\nfour\n" },
    ],
  } as const;
  if (scenario === "range") {
    materializeFilelogFastImportSeed(
      repoRoot,
      [
        baseline,
        {
          ref: "refs/heads/main",
          from: ":1",
          message: "edit range",
          writes: [{ path: "a.txt", content: "zero\ninserted\none\ntwo changed\nthree\nfour\n" }],
        },
        {
          ref: "refs/heads/main",
          from: ":2",
          message: "edit evolved range",
          writes: [{ path: "a.txt", content: "zero\ninserted\none\ntwo changed again\nthree\nfour\n" }],
        },
      ],
      {
        "a.txt": "zero\ninserted\none\ntwo changed again\nthree\nfour\n",
        "old.txt": "one\ntwo\nthree\nfour\n",
      },
      env,
    );
    return;
  }
  materializeFilelogFastImportSeed(
    repoRoot,
    [
      baseline,
      {
        ref: "refs/heads/main",
        from: ":1",
        message: "rename file",
        writes: [{ path: "new.txt", content: "one\ntwo\nthree\nfour\n" }],
        deletes: ["old.txt"],
      },
      {
        ref: "refs/heads/feature",
        from: ":2",
        message: "feature edit",
        writes: [{ path: "new.txt", content: "one\ntwo feature\nthree\nfour\n" }],
      },
      {
        ref: "refs/heads/main",
        from: ":2",
        message: "main edit",
        writes: [{ path: "new.txt", content: "one\ntwo\nthree\nfour main\n" }],
      },
      {
        ref: "refs/heads/main",
        from: ":4",
        merge: ":3",
        message: "merge feature",
        writes: [{ path: "new.txt", content: "one\ntwo feature\nthree\nfour main\n" }],
      },
    ],
    {
      "a.txt": "zero\none\ntwo\nthree\nfour\n",
      "new.txt": "one\ntwo feature\nthree\nfour main\n",
    },
    env,
  );
}

/** Append core.autocrlf without a git config spawn (plain seed has no autocrlf). */
export function writeLocalAutocrlf(repoRoot: string, value: "true" | "false" = "true"): void {
  fs.appendFileSync(path.join(repoRoot, ".git", "config"), `\n[core]\n\tautocrlf = ${value}\n`);
}

/**
 * Zero-git SETUP: autocrlf=true tip with conf.txt CRLF worktree (`a\\r\\nb\\r\\n`).
 * Blob is LF-normalized. Use for phantom-dirty doctor/pull contracts.
 *
 * Force conf.txt after copy: the soda repo uses `* text=auto eol=lf`, so a
 * clean checkout of the fixture can land as LF even when the seed builder
 * wrote CRLF. Materialize must not depend on host checkout form.
 */
export function materializeAutocrlfPhantomSeed(repoRoot: string): void {
  materializeCheckedInSeed(repoRoot, AUTOCRLF_PHANTOM_SEED_FIXTURE);
  fs.writeFileSync(path.join(repoRoot, "conf.txt"), Buffer.from("a\r\nb\r\n", "utf8"));
}

/**
 * Zero-git SETUP: tip with case-only pair dir/README.md + dir/readme.md in the
 * tree. Worktree is git-dirty on case-insensitive FS (same as post seedCollision).
 */
export function materializeCaseCollisionSeed(repoRoot: string): void {
  materializeCheckedInSeed(repoRoot, CASE_COLLISION_SEED_FIXTURE);
}

/**
 * Zero-git SETUP: tip with f.txt under core.autocrlf=true.
 * Blob is LF (`1\\n2\\n3\\n`); worktree is forced CRLF after copy.
 */
export function materializeFtxtAutocrlfSeed(repoRoot: string): void {
  materializeCheckedInSeed(repoRoot, FTXT_AUTOCRLF_SEED_FIXTURE);
  fs.writeFileSync(path.join(repoRoot, "f.txt"), Buffer.from("1\r\n2\r\n3\r\n", "utf8"));
}

/** Zero-git SETUP: tip with only src/keep.txt + docs/skip.txt for sparse cone pins. */
export function materializeSparseConeSeed(repoRoot: string): void {
  materializeCheckedInSeed(repoRoot, SPARSE_CONE_SEED_FIXTURE);
}

type RecursiveTreePath = { mode: string; path: string; oid: string };

function readTreePathsRecursive(gitDir: string, treeOid: string, prefix = ""): RecursiveTreePath[] {
  const parentTree = readLoose(gitDir, treeOid);
  if (!parentTree || parentTree.type !== "tree") {
    throw new Error(`tree ${treeOid} is not loose`);
  }
  const out: RecursiveTreePath[] = [];
  let offset = 0;
  const body = parentTree.body;
  while (offset < body.length) {
    const sp = body.indexOf(0x20, offset);
    if (sp < 0) {
      throw new Error("corrupt tree");
    }
    const mode = body.toString("utf8", offset, sp);
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 21 > body.length) {
      throw new Error("corrupt tree entry");
    }
    const name = body.toString("utf8", sp + 1, nul);
    const oid = body.subarray(nul + 1, nul + 21).toString("hex");
    offset = nul + 21;
    const rel = prefix ? `${prefix}/${name}` : name;
    if (mode === "40000" || mode === "040000") {
      out.push(...readTreePathsRecursive(gitDir, oid, rel));
    } else {
      out.push({ mode, path: rel, oid });
    }
  }
  return out;
}

/**
 * Zero-git SETUP: linked worktree detached at main tip with cone sparse-checkout
 * already applied for coneDirs (e.g. ["src"]). Drops worktree add + sparse
 * init/set + reset --hard SETUP spawns. BOUNDARY still owns dirty status/add/commit.
 */
export function materializeSparseConeWorktreeViaFs(
  repoRoot: string,
  worktreeDir: string,
  coneDirs: readonly string[],
): void {
  if (coneDirs.length === 0) {
    throw new Error("materializeSparseConeWorktreeViaFs needs at least one cone dir");
  }
  for (const d of coneDirs) {
    if (!d || d.includes("/") || d.includes("\\") || d.includes("\0")) {
      throw new Error(`cone dir must be a single path segment: ${d}`);
    }
  }
  const gitDir = path.join(repoRoot, ".git");
  const head = fs.readFileSync(path.join(gitDir, "refs", "heads", "main"), "utf8").trim();
  const wtName = path.basename(path.resolve(worktreeDir));
  if (!wtName || wtName === "." || wtName === "..") {
    throw new Error(`bad worktree basename from ${worktreeDir}`);
  }

  fs.appendFileSync(
    path.join(gitDir, "config"),
    "\n[core]\n\tsparseCheckout = true\n\tsparseCheckoutCone = true\n",
  );
  fs.mkdirSync(path.join(gitDir, "info"), { recursive: true });
  const patterns = ["/*", "!/*/", ...coneDirs.map((d) => `/${d}/`)];
  fs.writeFileSync(path.join(gitDir, "info", "sparse-checkout"), `${patterns.join("\n")}\n`);

  const absWorktree = path.resolve(worktreeDir);
  const wtAdmin = path.join(gitDir, "worktrees", wtName);
  fs.mkdirSync(wtAdmin, { recursive: true });
  fs.mkdirSync(absWorktree, { recursive: true });
  // gitdir pointers: absolute paths with forward slashes (git's Windows form).
  const gitdirPath = path.join(absWorktree, ".git").replace(/\\/g, "/");
  const adminPath = wtAdmin.replace(/\\/g, "/");
  fs.writeFileSync(path.join(wtAdmin, "gitdir"), `${gitdirPath}\n`);
  fs.writeFileSync(path.join(wtAdmin, "commondir"), "../..\n");
  fs.writeFileSync(path.join(wtAdmin, "HEAD"), `${head}\n`);
  fs.writeFileSync(path.join(absWorktree, ".git"), `gitdir: ${adminPath}\n`);

  const commit = readLoose(gitDir, head);
  if (!commit || commit.type !== "commit") {
    throw new Error(`HEAD commit ${head} is not loose`);
  }
  const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40})/m);
  if (!treeMatch) {
    throw new Error(`HEAD commit ${head} has no tree`);
  }
  const files = readTreePathsRecursive(gitDir, treeMatch[1]!);
  const coneSet = new Set(coneDirs);
  const inCone = (relPath: string): boolean => coneSet.has(relPath.split("/")[0]!);

  for (const f of files) {
    if (!inCone(f.path)) {
      continue;
    }
    const blob = readLoose(gitDir, f.oid);
    if (!blob || blob.type !== "blob") {
      throw new Error(`missing blob ${f.oid} for ${f.path}`);
    }
    const dest = path.join(absWorktree, f.path);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, blob.body);
  }

  const written = writeFullIndexViaFs(
    absWorktree,
    files.map((f) => ({
      mode: Number.parseInt(f.mode, 8),
      oidHex: f.oid,
      path: f.path,
      skipWorktree: !inCone(f.path),
    })),
  );
  if (!written || written.status !== 0) {
    throw new Error("materializeSparseConeWorktreeViaFs: writeFullIndexViaFs failed");
  }
}

/**
 * Zero-git SETUP: autocrlf-phantom main tip plus dangling sidequest tip objects
 * (conf.txt = sidequest/keep LF blob). meta.json names tipCommit + tipBlob.
 */
export function materializeFinishBlobSeed(repoRoot: string): FinishBlobSeedMeta {
  materializeCheckedInSeed(repoRoot, FINISH_BLOB_SEED_FIXTURE);
  fs.writeFileSync(path.join(repoRoot, "conf.txt"), Buffer.from("a\r\nb\r\n", "utf8"));
  const metaPath = path.join(repoRoot, "meta.json");
  const meta = /* SAFETY: asserted as FinishBlobSeedMeta. */ JSON.parse(fs.readFileSync(metaPath, "utf8")) as FinishBlobSeedMeta;
  // meta.json is fixture-only; keep the worktree free of untracked noise.
  fs.rmSync(metaPath, { force: true });
  return meta;
}

/**
 * Zero-git SETUP: linked worktree detached at commitSha with full tree + index.
 * Drops `git worktree add` / `sd sidequest start` SETUP cost for finish-boundary cards.
 */
export function materializeLinkedWorktreeAtCommitViaFs(
  repoRoot: string,
  worktreeDir: string,
  commitSha: string,
): void {
  if (!/^[0-9a-f]{40,64}$/.test(commitSha)) {
    throw new Error(`materializeLinkedWorktreeAtCommitViaFs: bad commit ${commitSha}`);
  }
  const gitDir = path.join(repoRoot, ".git");
  const wtName = path.basename(path.resolve(worktreeDir));
  if (!wtName || wtName === "." || wtName === "..") {
    throw new Error(`bad worktree basename from ${worktreeDir}`);
  }
  const absWorktree = path.resolve(worktreeDir);
  const wtAdmin = path.join(gitDir, "worktrees", wtName);
  fs.mkdirSync(wtAdmin, { recursive: true });
  fs.mkdirSync(absWorktree, { recursive: true });
  const gitdirPath = path.join(absWorktree, ".git").replace(/\\/g, "/");
  const adminPath = wtAdmin.replace(/\\/g, "/");
  fs.writeFileSync(path.join(wtAdmin, "gitdir"), `${gitdirPath}\n`);
  fs.writeFileSync(path.join(wtAdmin, "commondir"), "../..\n");
  fs.writeFileSync(path.join(wtAdmin, "HEAD"), `${commitSha}\n`);
  fs.writeFileSync(path.join(absWorktree, ".git"), `gitdir: ${adminPath}\n`);

  const commit = readLoose(gitDir, commitSha);
  if (!commit || commit.type !== "commit") {
    throw new Error(`commit ${commitSha} is not loose`);
  }
  const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40})/m);
  if (!treeMatch) {
    throw new Error(`commit ${commitSha} has no tree`);
  }
  const files = readTreePathsRecursive(gitDir, treeMatch[1]!);
  for (const f of files) {
    const blob = readLoose(gitDir, f.oid);
    if (!blob || blob.type !== "blob") {
      throw new Error(`missing blob ${f.oid} for ${f.path}`);
    }
    const dest = path.join(absWorktree, f.path);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, blob.body);
  }
  const written = writeFullIndexViaFs(
    absWorktree,
    files.map((f) => ({
      mode: Number.parseInt(f.mode, 8),
      oidHex: f.oid,
      path: f.path,
    })),
  );
  if (!written || written.status !== 0) {
    throw new Error("materializeLinkedWorktreeAtCommitViaFs: writeFullIndexViaFs failed");
  }
}

/** Zero-git SETUP: plain tip + .gitattributes + committed src/thing.py + deps.lock. */
export function materializeGitattributesDriversSeed(repoRoot: string): void {
  materializeCheckedInSeed(repoRoot, GITATTRIBUTES_DRIVERS_SEED_FIXTURE);
}

function writeBareSkeleton(remoteDir: string, objectsFrom: string, mainSha: string): void {
  fs.mkdirSync(remoteDir, { recursive: true });
  for (const name of fs.readdirSync(remoteDir)) {
    fs.rmSync(path.join(remoteDir, name), { recursive: true, force: true });
  }
  fs.cpSync(path.join(objectsFrom, "objects"), path.join(remoteDir, "objects"), {
    recursive: true,
  });
  fs.mkdirSync(path.join(remoteDir, "refs", "heads"), { recursive: true });
  fs.mkdirSync(path.join(remoteDir, "info"), { recursive: true });
  const sha = mainSha.endsWith("\n") ? mainSha : `${mainSha}\n`;
  fs.writeFileSync(path.join(remoteDir, "refs", "heads", "main"), sha);
  fs.writeFileSync(path.join(remoteDir, "HEAD"), "ref: refs/heads/main\n");
  fs.writeFileSync(
    path.join(remoteDir, "config"),
    `[core]
	repositoryformatversion = 0
	filemode = false
	bare = true
	ignorecase = true
[maintenance]
	auto = false
[gc]
	auto = 0
`,
  );
}

/**
 * Zero-git bare remote at the plain-seed tip (main = plain HEAD).
 * Callers still need git only for later advances that create new commits.
 */
export function materializePlainBare(remoteDir: string): void {
  const headSha = fs.readFileSync(path.join(PLAIN_SEED_DOT_GIT, "refs", "heads", "main"), "utf8");
  writeBareSkeleton(remoteDir, PLAIN_SEED_DOT_GIT, headSha);
}

/**
 * Zero-git bare remote already at the first hook-boundary upstream advance.
 * Objects include advance2 so a later FS ref move needs no commit/push SETUP.
 */
export function materializeHookAdvanceBare(remoteDir: string): HookAdvanceSeedMeta {
  const meta = /* SAFETY: asserted as HookAdvanceSeedMeta. */ JSON.parse(
    fs.readFileSync(path.join(HOOK_ADVANCE_SEED_FIXTURE, "meta.json"), "utf8"),
  ) as HookAdvanceSeedMeta;
  writeBareSkeleton(remoteDir, HOOK_ADVANCE_SEED_DOT_GIT, meta.advance1);
  return meta;
}

/** Point a bare remote main ref at a prebuilt OID without spawning git. */
export function writeBareMainRef(remoteDir: string, sha: string): void {
  const normalized = sha.trim();
  fs.mkdirSync(path.join(remoteDir, "refs", "heads"), { recursive: true });
  fs.writeFileSync(path.join(remoteDir, "refs", "heads", "main"), `${normalized}\n`);
}

/**
 * Inject prebuilt stream tip objects into a plain-seeded repo and return meta.
 * Does not move HEAD or the worktree — call applyHookCheckoutStreamTip after
 * `sd stream` creates the stream so refs/index/worktree land together.
 */
export function loadHookCheckoutStreamMeta(): HookCheckoutStreamSeedMeta {
  return /* SAFETY: asserted as HookCheckoutStreamSeedMeta. */ JSON.parse(
    fs.readFileSync(path.join(HOOK_CHECKOUT_STREAM_SEED_FIXTURE, "meta.json"), "utf8"),
  ) as HookCheckoutStreamSeedMeta;
}

/**
 * Zero-git SETUP: place the prebuilt stream tip as HEAD + stream ref + index +
 * worktree file. Objects are copied from the checked-in seed. Call after stream
 * create so soda already owns the stream entry. After `sd stream create <name>`, HEAD
 * is usually `refs/sd/streams/<name>` (not main) — update that symbolic target.
 */
export function applyHookCheckoutStreamTip(repoRoot: string, streamName: string): HookCheckoutStreamSeedMeta {
  const meta = loadHookCheckoutStreamMeta();
  const gitDir = path.join(repoRoot, ".git");
  const seedObjects = path.join(HOOK_CHECKOUT_STREAM_SEED_FIXTURE, "dot-git", "objects");
  fs.cpSync(seedObjects, path.join(gitDir, "objects"), { recursive: true });

  // After `sd stream create <name>`, HEAD is often a detached concrete OID at the fork
  // tip. Move that OID to the prebuilt stream tip. When HEAD is symbolic, move
  // the named ref instead.
  const headPath = path.join(gitDir, "HEAD");
  const headText = fs.readFileSync(headPath, "utf8").trim();
  const headMatch = /^ref:\s*(.+)$/.exec(headText);
  if (headMatch) {
    const headRef = headMatch[1];
    fs.mkdirSync(path.join(gitDir, path.dirname(headRef)), { recursive: true });
    fs.writeFileSync(path.join(gitDir, ...headRef.split("/")), `${meta.streamTip}\n`);
  } else {
    fs.writeFileSync(headPath, `${meta.streamTip}\n`);
  }

  const streamRef = `refs/sd/streams/${streamName}`;
  fs.mkdirSync(path.join(gitDir, "refs", "sd", "streams"), { recursive: true });
  fs.writeFileSync(path.join(gitDir, ...streamRef.split("/")), `${meta.streamTip}\n`);

  fs.writeFileSync(
    path.join(gitDir, "index"),
    fs.readFileSync(path.join(HOOK_CHECKOUT_STREAM_SEED_FIXTURE, "tip-index")),
  );
  fs.writeFileSync(
    path.join(repoRoot, "stream.txt"),
    fs.readFileSync(path.join(HOOK_CHECKOUT_STREAM_SEED_FIXTURE, "stream.txt")),
  );
  return meta;
}

/**
 * Zero-git bare at the autocrlf-phantom parent tip, with dangling advance objects
 * (conf.txt a/b/c LF). Call writeBareMainRef(remote, meta.advance) after local
 * stream/origin bind so the bare tip moves ahead without a seed push.
 */
export function materializePhantomFfBare(remoteDir: string): PhantomFfSeedMeta {
  const meta = /* SAFETY: asserted as PhantomFfSeedMeta. */ JSON.parse(
    fs.readFileSync(path.join(PHANTOM_FF_SEED_FIXTURE, "meta.json"), "utf8"),
  ) as PhantomFfSeedMeta;
  writeBareSkeleton(remoteDir, PHANTOM_FF_SEED_DOT_GIT, meta.parent);
  return meta;
}

/** Point a non-bare plain seed at a bare origin without spawning git. */
export function writeOriginRemote(repoRoot: string, remoteUrl: string): void {
  const configPath = path.join(repoRoot, ".git", "config");
  let config = fs.readFileSync(configPath, "utf8");
  if (!config.endsWith("\n")) {
    config += "\n";
  }
  // git-config rejects unescaped backslashes. Prefer forward slashes so a
  // Windows path is still a valid local remote URL (same as `git remote add`).
  const url = remoteUrl.replace(/\\/g, "/");
  config += `[remote "origin"]
	url = ${url}
	fetch = +refs/heads/*:refs/remotes/origin/*
[branch "main"]
	remote = origin
	merge = refs/heads/main
`;
  fs.writeFileSync(configPath, config);
  const headSha = fs.readFileSync(path.join(repoRoot, ".git", "refs", "heads", "main"), "utf8");
  fs.mkdirSync(path.join(repoRoot, ".git", "refs", "remotes", "origin"), { recursive: true });
  fs.writeFileSync(path.join(repoRoot, ".git", "refs", "remotes", "origin", "main"), headSha);
}

/**
 * Working tree at the plain tip with origin set, ready for commit+push advances.
 * Identity comes from the plain seed config (no git config spawns).
 */
export function materializePlainUpstream(upstreamDir: string, remoteUrl: string): void {
  fs.mkdirSync(upstreamDir, { recursive: true });
  materializePlainSeed(upstreamDir);
  writeOriginRemote(upstreamDir, remoteUrl);
}

export interface CommitRootWorktreeFilesOpts {
  /**
   * When true (default), rewrite the live index from the new tree so a later
   * `git status` BOUNDARY matches post-`git add`/`git commit` SETUP. Needs an
   * installed RealGit backend (contract runner). No-op when the FS writer falls through.
   */
  refreshIndex?: boolean;
  /**
   * Clean path bytes before hashing. Default stores worktree bytes as-is.
   * Use for `* text=auto` SETUP where CRLF worktree must hash as LF.
   */
  clean?: (relPath: string, bytes: Buffer) => Buffer;
}

function readFlatTreeEntries(gitDir: string, treeOid: string): TreeEntry[] {
  const parentTree = readLoose(gitDir, treeOid);
  if (!parentTree || parentTree.type !== "tree") {
    throw new Error(`tree ${treeOid} is not loose`);
  }
  const entries: TreeEntry[] = [];
  let offset = 0;
  const body = parentTree.body;
  while (offset < body.length) {
    const sp = body.indexOf(0x20, offset);
    if (sp < 0) {
      throw new Error("corrupt tree");
    }
    const mode = body.toString("utf8", offset, sp);
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 21 > body.length) {
      throw new Error("corrupt tree entry");
    }
    const name = body.toString("utf8", sp + 1, nul);
    const oid = body.subarray(nul + 1, nul + 21).toString("hex");
    offset = nul + 21;
    if (mode === "40000" || mode === "040000") {
      throw new Error(`flat tree helper cannot handle subtree ${name}/`);
    }
    entries.push({ mode, name, oid });
  }
  return entries;
}

type ResolveBranchTipResultContract = { gitDir: string; branchRef: string; parent: string };
function resolveBranchTip(repoRoot: string): ResolveBranchTipResultContract {
  const gitDir = path.join(repoRoot, ".git");
  const headRaw = fs.readFileSync(path.join(gitDir, "HEAD"), "utf8").trim();
  const headMatch = /^ref:\s*(.+)$/.exec(headRaw);
  if (!headMatch) {
    throw new Error(`expected symbolic HEAD, got: ${headRaw}`);
  }
  const branchRef = headMatch[1]!;
  const parent = readRef(gitDir, branchRef);
  if (!parent) {
    throw new Error(`missing tip for ${branchRef}`);
  }
  return { gitDir, branchRef, parent };
}

/**
 * Zero-git SETUP: hash one root worktree file and stage it into the live index.
 * Parent index may already hold other paths; only this path is upserted.
 */
export function stageRootWorktreeFileViaFs(repoRoot: string, relPath: string): void {
  if (!relPath || relPath.includes("/") || relPath.includes("\\") || relPath.includes("\0")) {
    throw new Error(`stageRootWorktreeFileViaFs supports root paths only: ${relPath}`);
  }
  const gitDir = path.join(repoRoot, ".git");
  const bytes = fs.readFileSync(path.join(repoRoot, relPath));
  const oid = hashBlob(bytes);
  writeLoose(gitDir, oid, "blob", bytes);
  const applied = applyIndexInfoViaFs(repoRoot, `100644 ${oid}\t${relPath}\n`);
  if (!applied || applied.status !== 0) {
    throw new Error(`stageRootWorktreeFileViaFs failed for ${relPath}`);
  }
}

/** Rewrite live index from the current branch tip tree (flat trees only). */
export function refreshIndexFromHeadTreeViaFs(repoRoot: string): void {
  const { gitDir, parent } = resolveBranchTip(repoRoot);
  const parentCommit = readLoose(gitDir, parent);
  if (!parentCommit || parentCommit.type !== "commit") {
    throw new Error(`HEAD commit ${parent} is not loose`);
  }
  const treeMatch = parentCommit.body.toString("utf8").match(/^tree ([0-9a-f]{40})/m);
  if (!treeMatch) {
    throw new Error(`HEAD commit ${parent} has no tree`);
  }
  const entries = readFlatTreeEntries(gitDir, treeMatch[1]!);
  const written = writeFullIndexViaFs(
    repoRoot,
    entries.map((e) => ({
      mode: Number.parseInt(e.mode, 8),
      oidHex: e.oid,
      path: e.name,
    })),
  );
  if (!written || written.status !== 0) {
    throw new Error("refreshIndexFromHeadTreeViaFs: writeFullIndexViaFs failed");
  }
}

/**
 * Zero-git SETUP: commit root-level worktree files onto the current HEAD.
 * Parent tree must be flat (no subtrees).
 */
type CommitRootWorktreeFilesOntoHeadViaFsResultContract = { parent: string; tip: string; blobs: Record<string, string> };
export function commitRootWorktreeFilesOntoHeadViaFs(
  repoRoot: string,
  relPaths: readonly string[],
  message: string,
  opts: CommitRootWorktreeFilesOpts = {},
): CommitRootWorktreeFilesOntoHeadViaFsResultContract {
  if (relPaths.length === 0) {
    throw new Error("commitRootWorktreeFilesOntoHeadViaFs needs at least one path");
  }
  const refreshIndex = opts.refreshIndex !== false;
  const clean = opts.clean ?? ((_p, bytes) => bytes);
  const replace = new Set<string>();
  for (const relPath of relPaths) {
    if (!relPath || relPath.includes("/") || relPath.includes("\\") || relPath.includes("\0")) {
      throw new Error(`commitRootWorktreeFilesOntoHeadViaFs supports root paths only: ${relPath}`);
    }
    replace.add(relPath);
  }
  const { gitDir, branchRef, parent } = resolveBranchTip(repoRoot);
  const parentCommit = readLoose(gitDir, parent);
  if (!parentCommit || parentCommit.type !== "commit") {
    throw new Error(`parent commit ${parent} is not loose`);
  }
  const treeMatch = parentCommit.body.toString("utf8").match(/^tree ([0-9a-f]{40})/m);
  if (!treeMatch) {
    throw new Error(`parent commit ${parent} has no tree`);
  }
  const entries = readFlatTreeEntries(gitDir, treeMatch[1]!).filter((e) => !replace.has(e.name));
  const blobs: Record<string, string> = {};
  for (const relPath of relPaths) {
    const raw = fs.readFileSync(path.join(repoRoot, relPath));
    const bytes = clean(relPath, raw);
    const blob = hashBlob(bytes);
    writeLoose(gitDir, blob, "blob", bytes);
    blobs[relPath] = blob;
    entries.push({ mode: "100644", name: relPath, oid: blob });
  }
  const tree = buildTree(entries);
  writeLoose(gitDir, tree.oid, "tree", tree.body);
  let msg = message;
  if (!msg.endsWith("\n")) {
    msg += "\n";
  }
  const when = Math.floor(Date.now() / 1000);
  const identity = {
    name: "Contract Card",
    email: "contract@example.com",
    when,
    tz: "+0000",
  };
  const commit = buildCommit({
    tree: tree.oid,
    parents: [parent],
    author: identity,
    committer: identity,
    message: msg,
  });
  writeLoose(gitDir, commit.oid, "commit", commit.body);
  fs.mkdirSync(path.join(gitDir, path.dirname(branchRef)), { recursive: true });
  fs.writeFileSync(path.join(gitDir, branchRef), `${commit.oid}\n`);
  if (refreshIndex) {
    const written = writeFullIndexViaFs(
      repoRoot,
      entries.map((e) => ({
        mode: Number.parseInt(e.mode, 8),
        oidHex: e.oid,
        path: e.name,
      })),
    );
    if (!written || written.status !== 0) {
      throw new Error("writeFullIndexViaFs failed after FS commit");
    }
  }
  return { parent, tip: commit.oid, blobs };
}

/**
 * Zero-git SETUP: commit one root-level worktree file onto the current HEAD.
 * Parent tree must be flat (no subtrees).
 */
type CommitRootWorktreeFileOntoHeadViaFsResultContract = { parent: string; tip: string; blob: string };
export function commitRootWorktreeFileOntoHeadViaFs(
  repoRoot: string,
  relPath: string,
  message: string,
  opts: CommitRootWorktreeFilesOpts = {},
): CommitRootWorktreeFileOntoHeadViaFsResultContract {
  // Large-blob product paths read commit objects only — skip index by default.
  const sealed = commitRootWorktreeFilesOntoHeadViaFs(repoRoot, [relPath], message, {
    refreshIndex: false,
    ...opts,
  });
  return { parent: sealed.parent, tip: sealed.tip, blob: sealed.blobs[relPath]! };
}

/**
 * Zero-git bare remote whose main tip matches an existing non-bare repo.
 * Use after a scenario-specific seed commit when the plain tip is not enough.
 */
export function materializeBareFromRepo(repoRoot: string, remoteDir: string): void {
  const gitDir = path.join(repoRoot, ".git");
  const headRef = fs.readFileSync(path.join(gitDir, "HEAD"), "utf8").trim();
  const match = /^ref:\s*(refs\/heads\/.+)$/.exec(headRef);
  if (!match) {
    throw new Error(`materializeBareFromRepo expects symbolic HEAD, got: ${headRef}`);
  }
  const branchRef = match[1];
  const headSha = fs.readFileSync(path.join(gitDir, branchRef), "utf8");

  fs.mkdirSync(remoteDir, { recursive: true });
  for (const name of fs.readdirSync(remoteDir)) {
    fs.rmSync(path.join(remoteDir, name), { recursive: true, force: true });
  }
  fs.cpSync(path.join(gitDir, "objects"), path.join(remoteDir, "objects"), { recursive: true });
  fs.mkdirSync(path.join(remoteDir, path.dirname(branchRef)), { recursive: true });
  fs.mkdirSync(path.join(remoteDir, "info"), { recursive: true });
  fs.writeFileSync(path.join(remoteDir, branchRef), headSha);
  fs.writeFileSync(path.join(remoteDir, "HEAD"), `ref: ${branchRef}\n`);
  fs.writeFileSync(
    path.join(remoteDir, "config"),
    `[core]
	repositoryformatversion = 0
	filemode = false
	bare = true
	ignorecase = true
[maintenance]
	auto = false
[gc]
	auto = 0
`,
  );
}
