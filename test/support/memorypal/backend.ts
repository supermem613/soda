// In-memory git backend: parses the argv soda's plumbing passes to `git` and
// serves it from a MemGitRepo, returning git-identical stdout/status. This is
// the proc-facet backend MemoryPal binds so non-hard-verb commands never spawn
// git. Out-of-subset verbs HARD-FAIL loudly so a mis-tagged test breaks rather
// than silently passing against a fake. `merge-file` is delegated to real git
// because it is a stateless temp-file function whose output must match byte for
// byte.

import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { MemGitRepo, type IndexEntry } from "./repo.js";
import { buildCommit, type ObjectFormat } from "../../../src/git/objects.js";
import { mergeFile } from "../../../src/git/mergefile.js";
import { diffNoIndex, diffHunks } from "../../../src/git/diff.js";
import { rebaseOnto } from "../../../src/git/rebase.js";
import { push as remotePush, fetch as remoteFetch, lsRemote } from "../../../src/git/remotes.js";
import { readRef } from "../../../src/git/objectdb.js";
import type { CommandResult } from "../../../src/platform/proc.js";
import { cleanForIndex, resolveEolPolicy, smudgeForWorktree, type EolPolicy } from "./filters.js";
import { isRuntimeString } from "../../../src/domain/runtime-type.js";

const EMPTY_TREE_OID = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

function lookupPrettyToken(map: { [token: string]: string }, token: string): string | undefined {
  return map[token];
}

export interface BackendResult {
  status: number;
  stdout: Buffer;
  stderr: string;
}

export interface BackendOpts {
  cwd: string;
  stdin?: Buffer;
  env?: NodeJS.ProcessEnv;
}

type FilterAttributeValue = "set" | "unset" | "auto" | "lf" | "crlf" | "unspecified";
type FilterAttributes = { text?: FilterAttributeValue; eol?: FilterAttributeValue };
type AttributeRule = { pattern: string; attrs: FilterAttributes };
type AttributeCacheEntry = { signature: string; rules: AttributeRule[] };
type FilterResolution = { attributes: FilterAttributes; policy: EolPolicy };

function ok(stdout: Buffer | string = Buffer.alloc(0)): BackendResult {
  return { status: 0, stdout: isRuntimeString(stdout) ? Buffer.from(stdout, "utf8") : stdout, stderr: "" };
}

function fail(stderr: string, status = 1): BackendResult {
  return { status, stdout: Buffer.alloc(0), stderr };
}

function decodeGitStdinPath(line: string): string {
  if (!line.startsWith('"')) {
    return line;
  }
  if (line.length < 2 || !line.endsWith('"')) {
    throw new Error("memgit: malformed C-quoted hash-object path");
  }
  const bytes: number[] = [];
  for (let i = 1; i < line.length - 1; i += 1) {
    const char = line[i]!;
    if (char !== "\\") {
      const codePoint = line.codePointAt(i)!;
      const text = String.fromCodePoint(codePoint);
      bytes.push(...Buffer.from(text, "utf8"));
      i += text.length - 1;
      continue;
    }
    i += 1;
    if (i >= line.length - 1) {
      throw new Error("memgit: malformed C-quoted hash-object path");
    }
    const escaped = line[i]!;
    const namedEscape = new Map<string, number>([
      ["a", 0x07],
      ["b", 0x08],
      ["t", 0x09],
      ["n", 0x0a],
      ["v", 0x0b],
      ["f", 0x0c],
      ["r", 0x0d],
      ["\\", 0x5c],
      ['"', 0x22],
    ]);
    const namedByte = namedEscape.get(escaped);
    if (namedByte !== undefined) {
      bytes.push(namedByte);
      continue;
    }
    if (/[0-7]/.test(escaped)) {
      let octal = escaped;
      for (let digit = 0; digit < 2 && i + 1 < line.length - 1 && /[0-7]/.test(line[i + 1]!); digit += 1) {
        i += 1;
        octal += line[i]!;
      }
      bytes.push(Number.parseInt(octal, 8) & 0xff);
      continue;
    }
    throw new Error("memgit: malformed C-quoted hash-object path");
  }
  return Buffer.from(bytes).toString("utf8");
}

// Test-only fault injection for the user's real .git/index. Simulates a
// concurrent process holding .git/index.lock: the next N writes to the REAL
// index (never soda's scratch index) fail with a lock error. submit's
// post-commit index refresh must retry and settle the index rather than leave a
// stale entry behind.
let pendingRealIndexWriteFailures = 0;

/** Arm the next `count` real-index writes to fail with a lock error. */
export function failNextRealIndexWrites(count: number): void {
  pendingRealIndexWriteFailures = count > 0 ? count : 0;
}

function diffTreeishPair(args: string[]): [string, string] | null {
  const revs = args.slice(1).filter((arg) => !arg.startsWith("-"));
  return revs.length === 2 ? [revs[0], revs[1]] : null;
}

/** git tag --list pattern matching: fnmatch-style glob (* and ?). */
function tagGlob(pattern: string, name: string): boolean {
  const rx = new RegExp(
    "^" + pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".") + "$",
  );
  return rx.test(name);
}

/** Verbs the in-memory subset deliberately does not emulate. */
const OUT_OF_SUBSET = new Set([
  "gc",
  "stash",
  "cherry-pick",
]);

/**
 * Longest-common-subsequence line matcher. Returns, for each index in `b`, the
 * index of the line in `a` it matches, or -1 when the line is new in `b`. Used
 * by blame to carry unchanged lines back to their originating commit.
 */
function lcsMatch(a: string[], b: string[]): number[] {
  const n = a.length;
  const m = b.length;
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i -= 1) {
    for (let j = m - 1; j >= 0; j -= 1) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const result = new Array(m).fill(-1);
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      result[j] = i;
      i += 1;
      j += 1;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      i += 1;
    } else {
      j += 1;
    }
  }
  return result;
}

type IndexForResultContract =
  | { entries: Map<string, IndexEntry>; scratch: true }
  | { entries: null; scratch: false };
type ReadHeadResultContract = { sha: string | null; ref: string | null };
export class MemGitBackend {
  private readonly repos = new Map<string, MemGitRepo>();
  /** Scratch indexes keyed by their GIT_INDEX_FILE path. */
  private readonly scratchIndexes = new Map<string, Map<string, IndexEntry>>();
  /** Per-repo local config (the few keys soda + the harness read/write). */
  private readonly configs = new Map<string, Map<string, string>>();
  private readonly attributesCache = new Map<string, AttributeCacheEntry>();
  private readonly calls: string[][] = [];
  private readonly forcedPushRejections = new Map<string, number>();
  private commitClock = 1700000000;
  /** Set while an in-process rebase or merge is stopped on conflict, keyed by repo root. */
  private readonly conflictStates = new Map<string, { conflictPaths: string[] }>();
  private readonly sparseCheckoutPaths = new Map<string, string[]>();

  private repoKey(repoRoot: string): string {
    const resolved = path.resolve(repoRoot);
    try {
      return fs.realpathSync.native(resolved);
    } catch {
      return resolved;
    }
  }

  /** Get or create the in-memory repo anchored at `repoRoot`. */
  repoFor(repoRoot: string): MemGitRepo {
    const key = this.repoKey(repoRoot);
    let repo = this.repos.get(key);
    if (!repo) {
      repo = new MemGitRepo(undefined, this.objectFormatForRepo(repoRoot));
      this.repos.set(key, repo);
    }
    return repo;
  }

  private objectFormatForRepo(repoRoot: string): ObjectFormat {
    const candidates = [path.join(repoRoot, ".git", "config"), path.join(repoRoot, "config")];
    for (const candidate of candidates) {
      if (!fs.existsSync(candidate)) {
        continue;
      }
      const text = fs.readFileSync(candidate, "utf8");
      let section = "";
      for (const line of text.split(/\r?\n/)) {
        const trimmed = line.trim();
        if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith(";")) {
          continue;
        }
        const sectionMatch = trimmed.match(/^\[(.+)\]$/);
        if (sectionMatch) {
          section = sectionMatch[1].toLowerCase();
          continue;
        }
        const eq = trimmed.indexOf("=");
        if (eq === -1) {
          continue;
        }
        const key = trimmed.slice(0, eq).trim().toLowerCase();
        const value = trimmed.slice(eq + 1).trim().toLowerCase();
        if (section === "extensions" && key === "objectformat") {
          if (value === "sha256") {
            return "sha256";
          }
          if (value === "sha1") {
            return "sha1";
          }
        }
      }
    }
    return "sha1";
  }

  private configFor(repoRoot: string): Map<string, string> {
    const key = this.repoKey(repoRoot);
    let c = this.configs.get(key);
    if (!c) {
      c = new Map([
        ["user.name", "tester"],
        ["user.email", "t@t"],
      ]);
      this.configs.set(key, c);
    }
    return c;
  }

  hasRepo(repoRoot: string): boolean {
    return this.repos.has(this.repoKey(repoRoot));
  }

  cloneRepoState(sourceRoot: string, targetRoot: string): void {
    const sourceKey = this.repoKey(sourceRoot);
    const targetKey = this.repoKey(targetRoot);
    this.repos.set(targetKey, this.repoFor(sourceRoot).clonedRepo());
    this.configs.set(targetKey, new Map(this.configFor(sourceRoot)));
    const sourceConflict = this.conflictStates.get(sourceKey);
    if (sourceConflict) {
      this.conflictStates.set(targetKey, { conflictPaths: [...sourceConflict.conflictPaths] });
    } else {
      this.conflictStates.delete(targetKey);
    }
  }

  /** Resolve a repo's HEAD for head.ts (sha + symref name), without disk. */
  readHead(repoRoot: string): ReadHeadResultContract {
    const repo = this.repos.get(this.repoKey(repoRoot));
    if (!repo) {
      // Unborn repo: HEAD points at the default branch with no commit yet.
      return { sha: null, ref: "refs/heads/main" };
    }
    const raw = repo.headRaw();
    if (raw.startsWith("ref: ")) {
      return { sha: repo.resolveHead(), ref: raw.slice(5).trim() };
    }
    return { sha: raw || null, ref: null };
  }

  runSetup(_tool: string, _args: string[], _cwd: string): CommandResult {
    return { status: 0, stdout: "", stderr: "" };
  }

  // A sidequest finish check runs a real subprocess in production, but e2e
  // sidequest worktrees live only in memfs, so a real spawn with that cwd
  // ENOENTs. Serve the check in-process instead by honoring the exit code the
  // configured command literally sets, e.g. `node -e process.exitCode=1`.
  runCheck(tool: string, args: string[], _cwd: string): CommandResult {
    const command = [tool, ...args].join(" ");
    const explicit = command.match(/process\.exitCode\s*=\s*(\d+)/);
    if (explicit) {
      return { status: Number(explicit[1]), stdout: "", stderr: "" };
    }
    const exitCall = command.match(/\bexit\s+(\d+)/);
    if (exitCall) {
      return { status: Number(exitCall[1]), stdout: "", stderr: "" };
    }
    return { status: 0, stdout: "", stderr: "" };
  }

  reset(): void {
    this.repos.clear();
    this.scratchIndexes.clear();
    this.configs.clear();
    this.attributesCache.clear();
    this.calls.length = 0;
    this.forcedPushRejections.clear();
    this.commitClock = 1700000000;
    this.conflictStates.clear();
  }

  drainCalls(): string[][] {
    return this.calls.splice(0).map((args) => [...args]);
  }

  rejectNextPushes(remoteRoot: string, branch: string, count: number): void {
    this.forcedPushRejections.set(`${this.repoKey(remoteRoot)}\0${branch}`, count);
  }

  private ensureGitLayout(repoRoot: string, bare: boolean): void {
    const root = path.resolve(repoRoot);
    fs.mkdirSync(root, { recursive: true });
    if (bare) {
      fs.mkdirSync(path.join(root, "objects"), { recursive: true });
      fs.mkdirSync(path.join(root, "refs", "heads"), { recursive: true });
      fs.mkdirSync(path.join(root, "refs", "tags"), { recursive: true });
      if (!fs.existsSync(path.join(root, "HEAD"))) {
        fs.writeFileSync(path.join(root, "HEAD"), "ref: refs/heads/main\n");
      }
      if (!fs.existsSync(path.join(root, "config"))) {
        fs.writeFileSync(path.join(root, "config"), "[core]\n\tbare = true\n");
      }
      return;
    }
    const gitDir = path.join(root, ".git");
    fs.mkdirSync(gitDir, { recursive: true });
    fs.mkdirSync(path.join(gitDir, "objects"), { recursive: true });
    fs.mkdirSync(path.join(gitDir, "refs", "heads"), { recursive: true });
    fs.mkdirSync(path.join(gitDir, "refs", "tags"), { recursive: true });
    fs.mkdirSync(path.join(gitDir, "hooks"), { recursive: true });
    fs.mkdirSync(path.join(gitDir, "info"), { recursive: true });
    fs.mkdirSync(path.join(gitDir, "logs"), { recursive: true });
    fs.mkdirSync(path.join(root, ".sd"), { recursive: true });
    if (!fs.existsSync(path.join(gitDir, "HEAD"))) {
      fs.writeFileSync(path.join(gitDir, "HEAD"), "ref: refs/heads/main\n");
    }
    if (!fs.existsSync(path.join(gitDir, "config"))) {
      fs.writeFileSync(path.join(gitDir, "config"), "[core]\n\tbare = false\n");
    }
  }

  private resolveInitTarget(argv: string[], cwd: string): string {
    const parts = argv.slice(1);
    for (let i = 0; i < parts.length; i += 1) {
      const arg = parts[i];
      if (arg === "--bare" || arg === "--initial-branch" || arg === "-b") {
        if (arg === "--initial-branch" || arg === "-b") {
          i += 1;
        }
        continue;
      }
      if (arg.startsWith("--initial-branch=")) {
        continue;
      }
      if (!arg.startsWith("-")) {
        return path.resolve(cwd, arg);
      }
    }
    return path.resolve(cwd);
  }

  init(repoRoot: string, opts: BackendOpts): CommandResult {
    return this.initializeRepo(path.resolve(repoRoot), false, opts);
  }

  clone(repoUrl: string, targetPath: string, opts: BackendOpts): CommandResult {
    const remoteRoot = path.resolve(repoUrl);
    const targetRoot = path.resolve(targetPath);
    if (fs.existsSync(targetRoot)) {
      const entries = fs.readdirSync(targetRoot);
      if (entries.length > 0) {
        return { status: 128, stdout: "", stderr: `fatal: destination path '${targetRoot}' already exists and is not an empty directory\n` };
      }
    } else {
      fs.mkdirSync(path.dirname(targetRoot), { recursive: true });
    }
    if (!fs.existsSync(remoteRoot)) {
      this.initializeRepo(remoteRoot, true, opts);
    }
    this.ensureGitLayout(targetRoot, false);
    const repo = this.repoFor(targetRoot);
    const cfg = this.configForRepo(repo);
    cfg.set("remote.origin.url", remoteRoot);
    cfg.set("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*");
    const fetchResult = remoteFetch(repo, "origin", remoteRoot);
    if (fetchResult.status !== 0) {
      return { status: fetchResult.status, stdout: "", stderr: fetchResult.stderr };
    }
    const headTarget = readRef(remoteRoot, "HEAD");
    if (headTarget && !repo.getRef("refs/heads/main")) {
      repo.setRef("refs/heads/main", headTarget);
    }
    if (headTarget) {
      repo.setHead("ref: refs/heads/main");
    }
    return { status: 0, stdout: "", stderr: "" };
  }

  connect(repoUrl: string, repoRoot: string, opts: BackendOpts): CommandResult {
    const targetRoot = path.resolve(repoRoot);
    const remoteRoot = path.resolve(repoUrl);
    this.ensureGitLayout(targetRoot, false);
    const repo = this.repoFor(targetRoot);
    const cfg = this.configForRepo(repo);
    cfg.set("remote.origin.url", remoteRoot);
    cfg.set("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*");
    if (!fs.existsSync(remoteRoot)) {
      this.initializeRepo(remoteRoot, true, opts);
    }
    const fetchResult = remoteFetch(repo, "origin", remoteRoot);
    if (fetchResult.status !== 0) {
      return { status: fetchResult.status, stdout: "", stderr: fetchResult.stderr };
    }
    return { status: 0, stdout: "", stderr: "" };
  }

  private initializeRepo(repoRoot: string, bare: boolean, opts: BackendOpts): CommandResult {
    void opts;
    const root = path.resolve(repoRoot);
    if (!fs.existsSync(root)) {
      fs.mkdirSync(root, { recursive: true });
    }
    this.ensureGitLayout(root, bare);
    this.repoFor(root);
    return { status: 0, stdout: "", stderr: "" };
  }

  private backendResult(result: CommandResult): BackendResult {
    return { status: result.status, stdout: Buffer.from(result.stdout, "utf8"), stderr: result.stderr };
  }

  run(args: string[], opts: BackendOpts): BackendResult {
    this.calls.push([...args]);
    // Identity overrides arrive as leading `-c user.x=..` pairs (soda's
    // gitConfigArgs before commit-tree). Skip them to find the real verb.
    let head = 0;
    while (args[head] === "-c" && args[head + 1] !== undefined) {
      head += 2;
    }
    const argv = args.slice(head);
    const sub = argv[0];
    if (sub === "merge-file") {
      // Handrolled in-process 3-way merge (zero-IO PAL prototype). Validated
      // byte-for-byte against real git by test/unit/mergefile-parity.test.ts.
      return mergeFile(argv);
    }
    if (sub === "diff" && argv.includes("--no-index")) {
      // Handrolled in-process unified diff (zero-IO PAL). Validated byte-for-byte
      // against real git by test/unit/diff-parity.test.ts.
      return diffNoIndex(argv);
    }
    // Porcelain the harness/tests use for setup and assertions.
    switch (sub) {
      case "init":
        return this.backendResult(this.initializeRepo(this.resolveInitTarget(argv, opts.cwd), argv.includes("--bare"), opts));
      case "show-ref": {
        if (argv.slice(1).some((arg) => arg !== "--head")) {
          return fail("memgit: only 'show-ref' and 'show-ref --head' are supported\n", 128);
        }
        const repo = this.repoFor(opts.cwd);
        const refs = repo.listRefs().sort((left, right) => left.name.localeCompare(right.name));
        const head = repo.resolveHead();
        if (argv.includes("--head") && head !== null) {
          refs.unshift({ name: "HEAD", oid: head });
        }
        return refs.length === 0 ? fail("", 1) : ok(refs.map((ref) => `${ref.oid} ${ref.name}\n`).join(""));
      }
      case "add":
        return this.add(this.repoFor(opts.cwd), argv, opts);
      case "rm":
        return this.rm(this.repoFor(opts.cwd), argv, opts);
      case "commit":
        return this.commit(this.repoFor(opts.cwd), argv, opts);
      case "symbolic-ref":
        return this.symbolicRef(this.repoFor(opts.cwd), argv);
      case "status":
        return this.status(this.repoFor(opts.cwd), argv, opts);
      case "ls-files":
        return this.lsFiles(this.repoFor(opts.cwd), argv);
      case "show":
        return this.show(this.repoFor(opts.cwd), argv);
      case "log":
        return this.log(this.repoFor(opts.cwd), argv);
      case "blame":
        return this.blame(this.repoFor(opts.cwd), argv);
      default:
        break;
    }
    if (sub === "config") {
      return this.config(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "tag") {
      return this.tag(this.repoFor(opts.cwd), argv);
    }
    if (sub === "checkout") {
      return this.checkout(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "restore") {
      return this.restore(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "reset") {
      return this.gitReset(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "merge") {
      return this.merge(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "diff") {
      return this.diffVerb(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "rebase") {
      return this.rebase(this.repoFor(opts.cwd), argv, opts);
    }
    if (sub === "worktree") {
      return this.worktree(argv, opts);
    }
    if (sub === "sparse-checkout") {
      return this.sparseCheckout(this.repoFor(opts.cwd), argv, opts);
    }
    // Remote verbs operate in-process on the bare remote's loose object DB --
    // no git subprocess. The remote is a real on-disk bare repo the test made.
    if (sub === "push" || sub === "fetch" || sub === "ls-remote" || sub === "remote") {
      return this.remoteVerb(this.repoFor(opts.cwd), argv);
    }
    if (sub === "pull" || sub === "clone") {
      // soda integrates pulls itself (fetch + rebase); the tests clone via a
      // direct git call, not through soda. Neither reaches the backend.
      return fail(`memgit: '${sub}' is not used through the in-memory PAL.`, 128);
    }
    if (OUT_OF_SUBSET.has(sub)) {
      return fail(
        `memgit: '${sub}' is not supported by the in-memory PAL. Unsupported MemoryPal git operations require explicit contract or production-backend coverage, not a tag or bypass.`,
        128,
      );
    }
    const repo = this.repoFor(opts.cwd);
    switch (sub) {
      case "hash-object":
        return this.hashObject(repo, argv, opts);
      case "cat-file":
        return this.catFile(repo, argv, opts);
      case "rev-parse":
        return this.revParse(repo, argv, opts);
      case "rev-list":
        return this.revList(repo, argv);
      case "branch":
        return this.branch(repo, argv);
      case "merge-base":
        return this.mergeBase(repo, argv);
      case "ls-tree":
        return this.lsTree(repo, argv);
      case "read-tree":
        return this.readTree(repo, argv, opts);
      case "update-index":
        return this.updateIndex(repo, argv, opts);
      case "mktree":
        return this.mkTree(repo);
      case "write-tree":
        return this.writeTree(repo, opts);
      case "update-ref":
        return this.updateRef(repo, argv);
      case "commit-tree":
        return this.commitTree(repo, args, opts);
      case "check-attr":
        return this.checkAttr(repo, argv, opts);
      default:
        return fail(`memgit: unsupported git subcommand '${sub}'`, 128);
    }
  }

  private parseAttributesFile(text: string): AttributeRule[] {
    const rules: AttributeRule[] = [];
    for (const raw of text.split(/\r?\n/)) {
      const line = raw.trim();
      if (!line || line.startsWith("#")) {
        continue;
      }
      const [pattern, ...tokens] = line.split(/\s+/);
      if (!pattern) {
        continue;
      }
      const attrs: FilterAttributes = {};
      for (const token of tokens) {
        const negated = token.startsWith("-");
        const reset = token.startsWith("!");
        const body = negated || reset ? token.slice(1) : token;
        const eq = body.indexOf("=");
        const name = eq === -1 ? body : body.slice(0, eq);
        if (name !== "text" && name !== "eol") {
          continue;
        }
        if (reset) {
          attrs[name] = "unspecified";
        } else if (negated) {
          attrs[name] = "unset";
        } else {
          attrs[name] = /* SAFETY: asserted as FilterAttributeValue. */ (eq === -1 ? "set" : body.slice(eq + 1)) as FilterAttributeValue;
        }
      }
      rules.push({ pattern, attrs });
    }
    return rules;
  }

  private attributesRulesFor(repoRoot: string): AttributeRule[] {
    const file = path.join(repoRoot, ".gitattributes");
    let signature = "missing";
    try {
      const stat = fs.statSync(file);
      if (stat.isFile()) {
        signature = `${stat.mtimeMs}:${stat.size}`;
      }
    } catch {
      // Missing attributes file is the common no-filter case.
    }
    const cached = this.attributesCache.get(repoRoot);
    if (cached?.signature === signature) {
      return cached.rules;
    }
    let rules: AttributeRule[] = [];
    if (signature !== "missing") {
      rules = this.parseAttributesFile(fs.readFileSync(file, "utf8"));
    }
    this.attributesCache.set(repoRoot, { signature, rules });
    return rules;
  }

  private globMatch(pattern: string, value: string): boolean {
    let regex = "^";
    for (let i = 0; i < pattern.length; i += 1) {
      const ch = pattern[i];
      if (ch === "*" && pattern[i + 1] === "*") {
        regex += ".*";
        i += 1;
      } else if (ch === "*") {
        regex += "[^/]*";
      } else if (ch === "?") {
        regex += "[^/]";
      } else {
        regex += ch.replace(/[\\^$+?.()|{}[\]]/g, "\\$&");
      }
    }
    return new RegExp(`${regex}$`).test(value);
  }

  private attributePatternMatches(pattern: string, relPath: string): boolean {
    const normalized = relPath.split(path.sep).join("/").replace(/^\.\//, "");
    const pat = pattern.split(path.sep).join("/");
    if (!pat || pat.endsWith("/")) {
      return false;
    }
    if (pat.startsWith("/")) {
      return this.globMatch(pat.slice(1), normalized);
    }
    if (pat.includes("/")) {
      return this.globMatch(pat, normalized);
    }
    return this.globMatch(pat, normalized.split("/").at(-1) ?? normalized);
  }

  private attributesForPath(repoRoot: string, relPath: string): FilterAttributes {
    const resolved: FilterAttributes = {};
    for (const rule of this.attributesRulesFor(repoRoot)) {
      if (!this.attributePatternMatches(rule.pattern, relPath)) {
        continue;
      }
      if (rule.attrs.text === "unspecified") {
        delete resolved.text;
      } else if (rule.attrs.text !== undefined) {
        resolved.text = rule.attrs.text;
      }
      if (rule.attrs.eol === "unspecified") {
        delete resolved.eol;
      } else if (rule.attrs.eol !== undefined) {
        resolved.eol = rule.attrs.eol;
      }
    }
    return resolved;
  }

  private repoConfigValue(repoRoot: string, key: string): string | undefined {
    const lowerKey = key.toLowerCase();
    for (const [k, v] of this.configFor(repoRoot)) {
      if (k.toLowerCase() === lowerKey) {
        return v.toLowerCase();
      }
    }
    return this.gitConfigFromDisk(repoRoot, key)?.toLowerCase();
  }

  private filterResolutionForPath(repoRoot: string, relPath: string): FilterResolution {
    const attributes = this.attributesForPath(repoRoot, relPath);
    const autocrlf = this.repoConfigValue(repoRoot, "core.autocrlf");
    const eol = this.repoConfigValue(repoRoot, "core.eol");
    if (attributes.text === undefined && attributes.eol === undefined && autocrlf === undefined && eol === undefined) {
      return { attributes, policy: { convert: "none" } };
    }
    return { attributes, policy: resolveEolPolicy({ autocrlf, eol, attributes }) };
  }

  private cleanForPath(bytes: Buffer, repoRoot: string, relPath: string): Buffer {
    const policy = this.filterResolutionForPath(repoRoot, relPath).policy;
    return policy.convert === "none" ? bytes : cleanForIndex(bytes, policy);
  }

  private smudgeForPath(bytes: Buffer, repoRoot: string, relPath: string): Buffer {
    const policy = this.filterResolutionForPath(repoRoot, relPath).policy;
    return policy.convert === "none" ? bytes : smudgeForWorktree(bytes, policy);
  }

  private checkAttr(repo: MemGitRepo, argv: string[], opts: BackendOpts): BackendResult {
    const nul = argv.includes("-z");
    const fromStdin = argv.includes("--stdin");
    const dashDash = argv.indexOf("--");
    const attrEnd = dashDash === -1 ? argv.length : dashDash;
    const names = argv.slice(1, attrEnd).filter((a) => a !== "-z" && a !== "--stdin" && !a.startsWith("--"));
    const raw = fromStdin ? (opts.stdin?.toString("utf8") ?? "") : "";
    const paths = fromStdin
      ? raw.split(nul ? "\0" : "\n").filter((p) => p.length > 0)
      : dashDash === -1
        ? []
        : argv.slice(dashDash + 1).filter((p) => p.length > 0);
    const repoRoot = this.rootFor(repo);
    let out = "";
    for (const p of paths) {
      const attrs = this.filterResolutionForPath(repoRoot, p).attributes;
      for (const name of names) {
        const value = name === "text" || name === "eol" ? (attrs[name] ?? "unspecified") : "unspecified";
        out += nul ? `${p}\0${name}\0${value}\0` : `${p}: ${name}: ${value}\n`;
      }
    }
    return { status: 0, stdout: Buffer.from(out, "utf8"), stderr: "" };
  }

  // --- scratch index helpers ---------------------------------------------

  private indexFor(repo: MemGitRepo, opts: BackendOpts): IndexForResultContract {
    const idxFile = opts.env?.GIT_INDEX_FILE;
    if (idxFile) {
      let m = this.scratchIndexes.get(idxFile);
      if (!m) {
        m = new Map();
        this.scratchIndexes.set(idxFile, m);
      }
      return { entries: m, scratch: true };
    }
    return { entries: null, scratch: false };
  }

  // --- subcommands --------------------------------------------------------

  private hashObjectPathOption(args: string[]): string | undefined {
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === "--path") {
        return args[i + 1];
      }
      if (arg.startsWith("--path=")) {
        return arg.slice("--path=".length);
      }
    }
    return undefined;
  }

  private firstHashObjectPathArg(args: string[]): string | undefined {
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === "--") {
        return args[i + 1];
      }
      if (arg === "-w" || arg === "--stdin") {
        continue;
      }
      if (arg === "--path") {
        i += 1;
        continue;
      }
      if (arg.startsWith("--path=") || arg.startsWith("-")) {
        continue;
      }
      return arg;
    }
    return undefined;
  }

  private hashObject(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const write = args.includes("-w");
    const repoRoot = this.rootFor(repo);
    if (args.includes("--stdin-paths")) {
      const input = (opts.stdin ?? Buffer.alloc(0)).toString("utf8");
      const records = input.split("\n");
      if (records.at(-1) === "") {
        records.pop();
      }
      const paths = records.filter((s) => s.length > 0).map(decodeGitStdinPath);
      const oids = paths.map((p) => {
        const buf = fs.readFileSync(path.resolve(opts.cwd, p));
        const clean = this.cleanForPath(buf, repoRoot, p);
        return write ? repo.writeBlob(clean) : repo.hashBlobNoWrite(clean);
      });
      return ok(oids.length > 0 ? oids.join("\n") + "\n" : "");
    }
    const hasStdin = args.includes("--stdin");
    const pathOpt = this.hashObjectPathOption(args);
    let filterPath = pathOpt;
    let content = opts.stdin ?? Buffer.alloc(0);
    if (!hasStdin) {
      const pathArg = this.firstHashObjectPathArg(args);
      if (pathArg) {
        content = fs.readFileSync(path.resolve(opts.cwd, pathArg));
        filterPath ??= pathArg;
      }
    }
    const blob = filterPath ? this.cleanForPath(content, repoRoot, filterPath) : content;
    const oid = write ? repo.writeBlob(blob) : repo.hashBlobNoWrite(blob);
    return ok(oid + "\n");
  }

  private catFileFiltersPathOption(args: string[]): string | undefined {
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === "--path") {
        return args[i + 1];
      }
      if (arg.startsWith("--path=")) {
        return arg.slice("--path=".length);
      }
    }
    return undefined;
  }

  private catFileFiltersSpec(args: string[]): string {
    let spec = "";
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === "--filters") {
        continue;
      }
      if (arg === "--path") {
        i += 1;
        continue;
      }
      if (arg.startsWith("--path=")) {
        continue;
      }
      spec = arg;
    }
    return spec;
  }

  private catFile(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    if (args.includes("--filters")) {
      const spec = this.catFileFiltersSpec(args);
      const oid = repo.tryResolveOid(spec);
      if (!oid) {
        return fail(`fatal: Not a valid object name ${spec}\n`, 128);
      }
      const body = repo.readObject(oid).body;
      const filterPath = this.catFileFiltersPathOption(args);
      return ok(filterPath ? this.smudgeForPath(body, this.rootFor(repo), filterPath) : body);
    }
    if (args.includes("--batch-check")) {
      const input = (opts.stdin ?? Buffer.alloc(0)).toString("utf8");
      const lines = input.split("\n").filter((l) => l.length > 0);
      const out: string[] = [];
      for (const spec of lines) {
        const colon = spec.indexOf(":");
        if (colon === -1) {
          const oid = repo.tryResolveOid(spec);
          if (oid) {
            const o = repo.readObject(oid);
            out.push(`${oid} ${o.type} ${o.body.length}`);
          } else {
            out.push(`${spec} missing`);
          }
          continue;
        }
        const ref = spec.slice(0, colon);
        const p = spec.slice(colon + 1);
        const oid = repo.lookupBlobAt(ref, p);
        if (oid) {
          const o = repo.readObject(oid);
          out.push(`${oid} ${o.type} ${o.body.length}`);
        } else {
          out.push(`${spec} missing`);
        }
      }
      return ok(out.join("\n") + (out.length > 0 ? "\n" : ""));
    }
    if (args.includes("--batch")) {
      const input = (opts.stdin ?? Buffer.alloc(0)).toString("utf8");
      const lines = input.split("\n").filter((l) => l.length > 0);
      const parts: Buffer[] = [];
      for (const spec of lines) {
        const oid = repo.tryResolveOid(spec);
        if (!oid) {
          parts.push(Buffer.from(`${spec} missing\n`));
          continue;
        }
        const object = repo.readObject(oid);
        parts.push(Buffer.from(`${oid} ${object.type} ${object.body.length}\n`));
        parts.push(object.body);
        parts.push(Buffer.from("\n"));
      }
      return ok(Buffer.concat(parts));
    }
    if (args[1] === "-s") {
      const spec = args[2] ?? "";
      let oid: string | null = null;
      const colon = spec.indexOf(":");
      if (colon !== -1) {
        oid = repo.lookupBlobAt(spec.slice(0, colon), spec.slice(colon + 1));
      } else {
        oid = repo.tryResolveOid(spec);
      }
      if (!oid) {
        return fail(`fatal: Not a valid object name ${spec}\n`, 128);
      }
      return ok(`${repo.readObject(oid).body.length}\n`);
    }
    if (args[1] === "-t") {
      const oid = repo.tryResolveOid(args[2]);
      if (!oid) {
        return fail(`fatal: Not a valid object name ${args[2]}\n`, 128);
      }
      return ok(repo.readObject(oid).type + "\n");
    }
    // cat-file <type> <sha>, cat-file blob <sha>, or cat-file blob <rev>:<path>
    const spec = args[2];
    const colon = spec.indexOf(":");
    if (colon !== -1) {
      const blobOid = repo.lookupBlobAt(spec.slice(0, colon), spec.slice(colon + 1));
      if (!blobOid) {
        return fail(`fatal: Not a valid object name ${spec}\n`, 128);
      }
      return ok(repo.readObject(blobOid).body);
    }
    const oid = repo.tryResolveOid(spec);
    if (!oid) {
      return fail(`fatal: Not a valid object name ${spec}\n`, 128);
    }
    return ok(repo.readObject(oid).body);
  }

  private revParse(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    // rev-parse --verify --quiet <rev>^{commit}  |  <rev>^{tree}
    if (args.includes("--abbrev-ref")) {
      const rev = args[args.length - 1] ?? "";
      if (rev === "HEAD") {
        const raw = repo.headRaw();
        return raw.startsWith("ref: ")
          ? ok(`${raw.slice(5).trim().replace(/^refs\/heads\//, "")}\n`)
          : ok("HEAD\n");
      }
    }
    const rest = args.slice(1).filter((a) => a !== "--verify" && a !== "--quiet");
    const rev = rest[0];
    // `:path` (or `:0:path`) resolves to the index-stage blob oid for that path.
    if (rev && rev.startsWith(":")) {
      const p = rev.replace(/^:\d*:?/, "").split(path.sep).join("/");
      const idx = this.indexFor(repo, opts);
      const e = idx.scratch ? idx.entries.get(p) : repo.indexEntries().find((x) => x.path === p);
      if (e) {
        return ok(e.oid + "\n");
      }
      return args.includes("--quiet")
        ? { status: 1, stdout: Buffer.alloc(0), stderr: "" }
        : fail(`fatal: bad revision '${rev}'\n`, 128);
    }
    if (rev && rev.includes(":")) {
      const colon = rev.indexOf(":");
      const blobOid = repo.lookupBlobAt(rev.slice(0, colon), rev.slice(colon + 1).split(path.sep).join("/"));
      if (blobOid) {
        return ok(blobOid + "\n");
      }
      return args.includes("--quiet")
        ? { status: 1, stdout: Buffer.alloc(0), stderr: "" }
        : fail(`fatal: bad revision '${rev}'\n`, 128);
    }
    const treeForm = /\^\{tree\}$/.test(rev);
    const bare = rev.replace(/\^\{tree\}$/, "");
    const oid = repo.resolveRevToCommit(bare);
    if (!oid) {
      return args.includes("--quiet")
        ? { status: 1, stdout: Buffer.alloc(0), stderr: "" }
        : fail(`fatal: bad revision '${rev}'\n`, 128);
    }
    if (treeForm) {
      return ok(repo.parseCommit(oid).tree + "\n");
    }
    return ok(oid + "\n");
  }

  private revList(repo: MemGitRepo, args: string[]): BackendResult {
    const wantCount = args.includes("--count");
    const wantObjects = args.includes("--objects");
    if (args.includes("--max-parents=0")) {
      const ref = args[args.length - 1];
      const head = repo.resolveRevToCommit(ref);
      if (!head) {
        return fail("", 128);
      }
      return ok(repo.rootCommits(head).join("\n") + "\n");
    }
    if (args.includes("--parents")) {
      // rev-list --parents -n 1 <sha>: print "<sha> <parents...>"
      const sha = args[args.length - 1];
      const oid = repo.resolveRevToCommit(sha);
      if (!oid) {
        return fail("", 128);
      }
      return ok([oid, ...repo.commitParents(oid)].join(" ") + "\n");
    }
    const positional = args.slice(1).filter((a) => !a.startsWith("-"));
    const spec = positional[0];
    if (spec && spec.includes("..")) {
      const [from, to] = spec.split("..");
      const f = repo.resolveRevToCommit(from);
      const t = repo.resolveRevToCommit(to);
      if (!f || !t) {
        return fail("", 128);
      }
      if (wantObjects) {
        const lines = repo.revListObjects(f, t);
        return ok(lines.length > 0 ? `${lines.join("\n")}\n` : "");
      }
      return ok(wantCount ? String(repo.revListCount(f, t)) + "\n" : "");
    }
    const tip = repo.resolveRevToCommit(spec);
    if (!tip) {
      return fail("", 128);
    }
    return ok(wantCount ? String(repo.countReachable(tip)) + "\n" : "");
  }

  private mergeBase(repo: MemGitRepo, args: string[]): BackendResult {
    if (args.includes("--is-ancestor")) {
      const rest = args.slice(1).filter((a) => !a.startsWith("-"));
      const a = repo.resolveRevToCommit(rest[0]);
      const b = repo.resolveRevToCommit(rest[1]);
      if (!a || !b) {
        return fail("", 128);
      }

      const ancestor = repo.isAncestor(a, b);
      if (process.env.MEMGIT_DEBUG === "1") {
        fs.appendFileSync(path.join(process.cwd(), "memgit-debug.log"), JSON.stringify({ a, b, ancestor }) + "\n");
      }
      return ancestor ? ok() : { status: 1, stdout: Buffer.alloc(0), stderr: "" };
    }
    const rest = args.slice(1).filter((a) => !a.startsWith("-"));
    const a = repo.resolveRevToCommit(rest[0]);
    const b = repo.resolveRevToCommit(rest[1]);
    if (!a || !b) {
      return fail("", 128);
    }
    const base = repo.mergeBase(a, b);
    return base ? ok(base + "\n") : { status: 1, stdout: Buffer.alloc(0), stderr: "" };
  }

  private branch(repo: MemGitRepo, args: string[]): BackendResult {
    if (args[1] === "-r" && args[2] === "--contains" && args[3]) {
      const sha = repo.resolveRevToCommit(args[3]);
      if (!sha) {
        return fail(`fatal: malformed object name ${args[3]}\n`, 128);
      }
      const refs = repo.refsByPrefix("refs/remotes/")
        .filter((ref) => repo.isAncestor(sha, ref.oid))
        .map((ref) => `  ${ref.name.replace(/^refs\/remotes\//, "")}`);
      return ok(refs.length > 0 ? `${refs.join("\n")}\n` : "");
    }
    if (args[1] === "-M" && args[2]) {
      const fromRef = repo.headRaw().startsWith("ref: ") ? repo.headRaw().slice(5).trim() : null;
      const newRef = `refs/heads/${args[2]}`;
      if (!fromRef || !fromRef.startsWith("refs/heads/")) {
        return fail("fatal: HEAD is not a symbolic ref\n", 128);
      }
      const fromName = fromRef.slice("refs/heads/".length);
      if (fromName === args[2]) {
        return ok();
      }
      const oid = repo.getRef(fromRef);
      if (oid !== null) {
        repo.setRef(newRef, oid);
      }
      repo.deleteRef(fromRef);
      repo.setHead(`ref: ${newRef}`);
      return ok();
    }
    return fail("memgit: only 'branch -r --contains <commit>' and 'branch -M <name>' are supported\n", 128);
  }

  private lsTree(repo: MemGitRepo, args: string[]): BackendResult {
    const nameOnly = args.includes("--name-only");
    const zeroTerm = args.includes("-z");
    const dashDash = args.indexOf("--");
    const pathFilter = dashDash !== -1 ? args.slice(dashDash + 1) : [];
    const flags = new Set(["ls-tree", "-r", "-z", "--name-only", "--"]);
    const positional = (dashDash === -1 ? args : args.slice(0, dashDash)).filter(
      (a) => !flags.has(a) && !a.startsWith("-"),
    );
    const ref = positional[0];
    let entries = repo.lsTreeRecursive(ref);
    if (pathFilter.length > 0) {
      entries = entries.filter((e) => pathFilter.some((p) => e.path === p || e.path.startsWith(`${p}/`)));
    }
    const sep = zeroTerm ? "\0" : "\n";
    const lines = entries.map((e) => (nameOnly ? e.path : `${e.mode} blob ${e.oid}\t${e.path}`));
    return ok(lines.length > 0 ? lines.join(sep) + sep : "");
  }

  private readTree(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const treeRef = args[args.length - 1];
    const oid = repo.resolveRevToCommit(treeRef);
    const treeOid = oid ? repo.parseCommit(oid).tree : treeRef;
    const idx = this.indexFor(repo, opts);
    const entries = repo.readTreeEntries(treeOid);
    if (idx.scratch) {
      idx.entries.clear();
      for (const e of entries) {
        idx.entries.set(e.path, e);
      }
    } else {
      repo.readTree(treeOid);
    }
    return ok();
  }

  private updateIndex(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const idx = this.indexFor(repo, opts);
    if (!idx.scratch && pendingRealIndexWriteFailures > 0) {
      pendingRealIndexWriteFailures -= 1;
      return fail("fatal: Unable to create '.git/index.lock': File exists.\n", 128);
    }
    const set = (path: string, mode: string, oid: string, stage = 0): void => {
      if (idx.scratch) {
        const entry: IndexEntry = { mode, oid, path };
        if (stage !== 0) {
          entry.stage = stage;
        }
        idx.entries.set(path, entry);
      } else {
        repo.updateIndexAdd(path, mode, oid, stage);
      }
    };
    const remove = (path: string): void => {
      if (idx.scratch) {
        idx.entries.delete(path);
      } else {
        repo.updateIndexRemove(path);
      }
    };
    if (args.includes("--index-info")) {
      const input = (opts.stdin ?? Buffer.alloc(0)).toString("utf8");
      if (args.includes("-z")) {
        if (input.length > 0 && !input.endsWith("\0")) {
          return fail("memgit: malformed NUL-delimited update-index --index-info input\n", 128);
        }
        for (const record of input.split("\0").filter(Boolean)) {
          const tab = record.indexOf("\t");
          if (tab < 0) {
            return fail("memgit: malformed update-index --index-info record\n", 128);
          }
          const meta = record.slice(0, tab).match(/^([0-7]{6}) ([0-9a-f]{40}|[0-9a-f]{64}) ([0-3])$/i);
          const repoPath = record.slice(tab + 1);
          if (!meta || !repoPath || repoPath.includes("\0")) {
            return fail("memgit: malformed update-index --index-info record\n", 128);
          }
          const mode = meta[1]!;
          const oid = meta[2]!.toLowerCase();
          const stage = Number(meta[3]);
          if (Number.parseInt(mode, 8) === 0) {
            remove(repoPath);
          } else {
            set(repoPath, mode, oid, stage);
          }
        }
        return ok();
      }
      for (const raw of input.split("\n")) {
        const line = raw.trim();
        if (line.length === 0) {
          continue;
        }
        const tab = line.indexOf("\t");
        if (tab < 0) {
          continue;
        }
        const meta = line.slice(0, tab).trim().split(/\s+/);
        const p = line.slice(tab + 1);
        const mode = meta[0];
        const oid = meta[1] ?? "";
        if (mode === "0" || /^0+$/.test(oid)) {
          remove(p);
        } else {
          set(p, mode, oid);
        }
      }
      return ok();
    }
    if (args.includes("--cacheinfo")) {
      const spec = args[args.indexOf("--cacheinfo") + 1];
      const [mode, oid, ...pathParts] = spec.split(",");
      set(pathParts.join(","), mode, oid);
      return ok();
    }
    if (args.includes("--force-remove")) {
      const rest = args.slice(args.indexOf("--force-remove") + 1).filter((a) => a !== "--");
      for (const p of rest) {
        remove(p);
      }
      return ok();
    }
    return ok();
  }

  private lsFiles(repo: MemGitRepo, args: string[]): BackendResult {
    if (!args.includes("--stage") && !args.includes("-s")) {
      return fail("memgit: only 'ls-files --stage' and 'ls-files -s' are supported\n", 128);
    }
    const zeroTerminated = args.includes("-z");
    const entries = repo.indexEntries();
    const separator = zeroTerminated ? "\0" : "\n";
    const output = entries
      .map((entry) => `${entry.mode} ${entry.oid} ${entry.stage ?? 0}\t${entry.path}`)
      .join(separator);
    return ok(output.length > 0 ? output + separator : "");
  }

  private writeTree(repo: MemGitRepo, opts: BackendOpts): BackendResult {
    const idx = this.indexFor(repo, opts);
    const entries = idx.scratch ? [...idx.entries.values()] : repo.indexEntries();
    const oid = repo.writeTreeFromEntries(entries);
    return ok(oid + "\n");
  }

  private mkTree(repo: MemGitRepo): BackendResult {
    const oid = repo.writeTreeFromEntries([]);
    return ok(oid + "\n");
  }

  private updateRef(repo: MemGitRepo, args: string[]): BackendResult {
    if (args[1] === "-d") {
      repo.deleteRef(args[2]);
      return ok();
    }
    if (args[1] === "--no-deref" && args[2] === "HEAD") {
      const expectedOld = args[4];
      if (expectedOld !== undefined && repo.resolveHead() !== expectedOld) {
        return fail("fatal: update-ref failed for ref 'HEAD': CAS mismatch\n", 128);
      }
      repo.setHead(args[3]);
      return ok();
    }
    const ref = args[1];
    const newSha = args[2];
    const expectedOld = args[3];
    if (expectedOld !== undefined) {
      const cur = repo.getRef(ref);
      const curNorm = cur ?? "";
      if (curNorm !== expectedOld) {
        return fail(`fatal: update-ref failed for ref '${ref}': CAS mismatch\n`, 128);
      }
    }
    repo.setRef(ref, newSha);
    return ok();
  }

  private commitTree(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    // [-c user.name=..]* commit-tree <tree> [-p <parent>]* -m <msg>
    let name = "tester";
    let email = "t@t";
    for (let i = 0; i < args.length; i += 1) {
      if (args[i] === "-c" && args[i + 1]?.startsWith("user.name=")) {
        name = args[i + 1].slice("user.name=".length);
      }
      if (args[i] === "-c" && args[i + 1]?.startsWith("user.email=")) {
        email = args[i + 1].slice("user.email=".length);
      }
    }
    const ctIdx = args.indexOf("commit-tree");
    const tree = args[ctIdx + 1];
    const parents: string[] = [];
    let message = "";
    for (let i = ctIdx + 2; i < args.length; i += 1) {
      if (args[i] === "-p") {
        parents.push(args[i + 1]);
        i += 1;
      } else if (args[i] === "-m") {
        message = args[i + 1];
        i += 1;
      }
    }
    const when = this.commitClock++;
    const ident = { name, email, when, tz: "+0000" };
    const { oid, body } = buildCommit(
      {
        tree,
        parents,
        author: ident,
        committer: ident,
        message: message.endsWith("\n") ? message : message + "\n",
      },
      repo.getObjectFormat(),
    );
    repo.writeObject("commit", body);
    void opts;
    return ok(oid + "\n");
  }

  private worktree(args: string[], opts: BackendOpts): BackendResult {
    const verb = args[1];
    if (verb === "add") {
      const noCheckout = args.includes("--no-checkout");
      const rest = args.slice(2).filter((a) => a !== "--detach" && a !== "--no-checkout");
      const dir = rest[0];
      const ref = rest[1] ?? "HEAD";
      const main = this.repoFor(opts.cwd);
      const oid = main.tryResolveOid(ref);
      if (!oid) {
        return fail(`fatal: invalid reference: ${ref}`, 128);
      }
      const linked = main.linkedWorktree();
      linked.setHead(oid);
      fs.mkdirSync(dir, { recursive: true });
      const dirKey = this.repoKey(dir);
      this.repos.set(dirKey, linked);
      this.configs.set(dirKey, this.configFor(opts.cwd));
      if (!noCheckout) {
        this.materializeWorktree(linked, oid, dir);
      }
      fs.writeFileSync(path.join(dir, ".git"), `gitdir: ${path.join(opts.cwd, ".git", "worktrees", path.basename(dir))}\n`);
      return ok();
    }
    if (verb === "remove") {
      const dir = args[args.length - 1];
      try {
        fs.rmSync(dir, { recursive: true, force: true });
      } catch (err) {
        return fail((/* SAFETY: asserted as Error. */ err as Error).message, 1);
      }
      this.repos.delete(this.repoKey(dir));
      this.configs.delete(this.repoKey(dir));
      this.sparseCheckoutPaths.delete(this.repoKey(dir));
      return ok();
    }
    if (verb === "move") {
      const from = args[2];
      const to = args[3];
      const fromKey = this.repoKey(from);
      const toKey = this.repoKey(to);
      const repo = this.repos.get(fromKey);
      if (repo) {
        this.repos.delete(fromKey);
        this.repos.set(toKey, repo);
      }
      const cfg = this.configs.get(fromKey);
      if (cfg) {
        this.configs.delete(fromKey);
        this.configs.set(toKey, cfg);
      }
      const sparsePaths = this.sparseCheckoutPaths.get(fromKey);
      if (sparsePaths) {
        this.sparseCheckoutPaths.delete(fromKey);
        this.sparseCheckoutPaths.set(toKey, sparsePaths);
      }
      return ok();
    }
    if (verb === "prune") {
      return ok();
    }
    return fail(`memgit: unsupported worktree subcommand '${verb ?? ""}'`, 128);
  }

  private sparseCheckout(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const verb = args[1];
    if (verb === "init") {
      this.sparseCheckoutPaths.set(this.repoKey(opts.cwd), []);
      return ok();
    }
    if (verb === "set") {
      const paths = args.slice(2).filter((arg) => !arg.startsWith("-")).map((arg) => this.normalizePathSpec(arg));
      this.sparseCheckoutPaths.set(this.repoKey(opts.cwd), paths);
      const head = repo.resolveHead();
      if (head) {
        repo.readTree(repo.parseCommit(head).tree);
        this.materializeWorktree(repo, head, opts.cwd, paths);
      }
      return ok();
    }
    if (verb === "list") {
      const paths = this.sparseCheckoutPaths.get(this.repoKey(opts.cwd)) ?? [];
      return ok(paths.length > 0 ? `${paths.join("\n")}\n` : "");
    }
    return fail(`memgit: unsupported sparse-checkout subcommand '${verb ?? ""}'`, 128);
  }

  private materializeWorktree(repo: MemGitRepo, ref: string, cwd: string, sparsePaths?: string[]): void {
    const entries = repo.lsTreeRecursive(ref).filter((entry) => sparsePaths === undefined || this.isInSparseCheckout(entry.path, sparsePaths));
    const targetPaths = new Set(entries.map((e) => e.path));
    for (const entry of entries) {
      const abs = path.join(cwd, entry.path);
      fs.mkdirSync(path.dirname(abs), { recursive: true });
      const bytes = repo.readObject(entry.oid).body;
      fs.writeFileSync(abs, entry.mode === "120000" ? bytes : this.smudgeForPath(bytes, cwd, entry.path));
    }
    for (const rel of this.walkWorktree(cwd)) {
      if (!targetPaths.has(rel)) {
        fs.rmSync(path.join(cwd, rel));
      }
    }
  }

  private isInSparseCheckout(rel: string, sparsePaths: string[]): boolean {
    if (sparsePaths.length === 0) {
      return true;
    }
    return sparsePaths.some((sparsePath) => rel === sparsePath || rel.startsWith(`${sparsePath}/`));
  }

  /**
   * Update the worktree from oldCommit to newCommit the way `git checkout` and
   * a fast-forward `git merge` do: apply only the old->new tree diff. Files
   * changed or added between the two commits are written, files removed are
   * deleted, and files identical between the two are LEFT UNTOUCHED so the
   * user's uncommitted edits survive the move. A hard overwrite would discard
   * pending work and diverge from real git.
   */
  private applyTreeDiff(repo: MemGitRepo, oldCommit: string | null, newCommit: string, cwd: string): void {
    const oldMap = new Map<string, string>();
    if (oldCommit) {
      for (const e of repo.lsTreeRecursive(oldCommit)) {
        oldMap.set(e.path, e.oid);
      }
    }
    const newEntries = repo.lsTreeRecursive(newCommit);
    const newMap = new Map<string, string>();
    for (const e of newEntries) {
      newMap.set(e.path, e.oid);
    }
    for (const { path: rel, oid, mode } of newEntries) {
      if (oldMap.get(rel) !== oid) {
        const abs = path.join(cwd, rel);
        fs.mkdirSync(path.dirname(abs), { recursive: true });
        const bytes = repo.readObject(oid).body;
        fs.writeFileSync(abs, mode === "120000" ? bytes : this.smudgeForPath(bytes, cwd, rel));
      }
    }
    for (const rel of oldMap.keys()) {
      if (!newMap.has(rel)) {
        const abs = path.join(cwd, rel);
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
        }
      }
    }
  }

  private tag(repo: MemGitRepo, args: string[]): BackendResult {
    const rest = args.slice(1);
    if (rest[0] === "-d") {
      repo.deleteRef(`refs/tags/${rest[1]}`);
      return ok();
    }
    // List: `tag` or `tag -l [<pattern>] [-n]`.
    if (rest.length === 0 || rest[0] === "-l" || rest[0] === "--list") {
      const withAnnotation = rest.some((a) => /^-n\d*$/.test(a) || a === "-n");
      const nonFlags = rest.filter((a) => !a.startsWith("-"));
      const pattern = nonFlags[0];
      const names = repo
        .listRefs("refs/tags/")
        .map((r) => r.name.slice("refs/tags/".length))
        .sort();
      const filtered = pattern ? names.filter((n) => tagGlob(pattern, n)) : names;
      const lines = filtered.map((n) => {
        if (!withAnnotation) {
          return n;
        }
        const oid = repo.getRef(`refs/tags/${n}`);
        let msg = "";
        if (oid) {
          const o = repo.readObject(oid);
          if (o.type === "tag") {
            const sep = o.body.toString("utf8").indexOf("\n\n");
            msg = sep === -1 ? "" : (o.body.toString("utf8").slice(sep + 2).split("\n")[0] ?? "");
          }
        }
        return `${n.padEnd(15)} ${msg}`;
      });
      return ok(lines.length > 0 ? lines.join("\n") + "\n" : "");
    }
    const target = repo.resolveHead();
    if (!target) {
      return fail("fatal: Failed to resolve 'HEAD' as a valid ref.\n", 128);
    }
    // Annotated: `tag -a <name> -m <msg>` builds a tag object.
    if (rest[0] === "-a") {
      const name = rest[1];
      const mIdx = rest.indexOf("-m");
      const msg = mIdx !== -1 ? (rest[mIdx + 1] ?? "") : "";
      const cfg = this.configForRepo(repo);
      const tagger = `${cfg.get("user.name") ?? "tester"} <${cfg.get("user.email") ?? "t@t"}> ${this.commitClock++} +0000`;
      const body = Buffer.from(
        `object ${target}\ntype commit\ntag ${name}\ntagger ${tagger}\n\n${msg.endsWith("\n") ? msg : msg + "\n"}`,
        "utf8",
      );
      const oid = repo.writeObject("tag", body);
      repo.setRef(`refs/tags/${name}`, oid);
      return ok();
    }
    // Lightweight: `tag <name>` points refs/tags/<name> straight at HEAD.
    const name = rest.find((a) => !a.startsWith("-"));
    if (name) {
      repo.setRef(`refs/tags/${name}`, target);
    }
    return ok();
  }

  private normalizePathSpec(pathSpec: string): string {
    return pathSpec.split(path.sep).join("/");
  }

  private restorePathFromRef(
    repo: MemGitRepo,
    ref: string,
    relPath: string,
    opts: BackendOpts,
    mode: "remove" | "fail",
  ): BackendResult {
    const normalized = this.normalizePathSpec(relPath);
    const oid = repo.lookupBlobAt(ref, normalized);
    if (!oid) {
      if (mode === "remove") {
        const abs = path.join(opts.cwd, normalized);
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
        }
        repo.updateIndexRemove(normalized);
        return ok();
      }
      return fail(`fatal: path '${normalized}' does not exist in '${ref}'\n`, 128);
    }
    const entry = repo.lsTreeRecursive(ref).find((e) => e.path === normalized);
    if (!entry) {
      if (mode === "remove") {
        const abs = path.join(opts.cwd, normalized);
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
        }
        repo.updateIndexRemove(normalized);
        return ok();
      }
      return fail(`fatal: path '${normalized}' does not exist in '${ref}'\n`, 128);
    }
    const abs = path.join(opts.cwd, normalized);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, repo.readObject(oid).body);
    repo.updateIndexAdd(normalized, entry.mode, oid);
    return ok();
  }

  private checkout(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const rest = args.slice(1);
    if (rest.some((a) => a === "-b" || a === "-B" || a === "-c")) {
      return fail("fatal: memgit no longer supports checkout -b/-B/-c branch creation\n", 128);
    }
    const dash = rest.indexOf("--");
    if (dash !== -1) {
      const relPath = rest[dash + 1] ?? "";
      const ref = rest[dash - 1] && !rest[dash - 1].startsWith("-") ? rest[dash - 1] : "HEAD";
      return this.restorePathFromRef(repo, ref, relPath, opts, "fail");
    }
    const target = rest.find((a) => !a.startsWith("-")) ?? "";
    if (rest.includes("--detach")) {
      const c = repo.tryResolveOid(target);
      if (!c) {
        return fail(`fatal: invalid reference: ${target}\n`, 128);
      }
      const old = repo.resolveHead();
      repo.setHead(c);
      repo.readTree(repo.parseCommit(c).tree);
      this.applyTreeDiff(repo, old, c, opts.cwd);
      return ok();
    }
    const branchRef = `refs/heads/${target}`;
    if (repo.getRef(branchRef) !== null) {
      const old = repo.resolveHead();
      repo.setHead(`ref: ${branchRef}`);
      const commit = repo.resolveHead();
      if (!commit) {
        return ok();
      }
      repo.readTree(repo.parseCommit(commit).tree);
      this.applyTreeDiff(repo, old, commit, opts.cwd);
      return ok();
    }
    const c = repo.tryResolveOid(target);
    if (!c) {
      return fail(`fatal: invalid reference: ${target}\n`, 128);
    }
    const old = repo.resolveHead();
    repo.setHead(c);
    repo.readTree(repo.parseCommit(c).tree);
    this.applyTreeDiff(repo, old, c, opts.cwd);
    return ok();
  }

  private restore(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const rest = args.slice(1);
    const relPath = rest[rest.length - 1] ?? "";
    return this.restorePathFromRef(repo, "HEAD", relPath, opts, "remove");
  }

  private gitReset(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const target = args[2];
    const c = repo.tryResolveOid(target);
    if (!c) {
      return fail(`fatal: invalid reference: ${target}\n`, 128);
    }
    const raw = repo.headRaw();
    if (raw.startsWith("ref: ")) {
      repo.setRef(raw.slice(5).trim(), c);
    } else {
      repo.setHead(c);
    }
    repo.readTree(repo.parseCommit(c).tree);
    this.materializeWorktree(repo, c, opts.cwd, this.sparseCheckoutPaths.get(this.repoKey(opts.cwd)));
    return ok();
  }

  private mergeTargetArg(args: string[]): string | undefined {
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === "--") {
        break;
      }
      if (arg === "-c" || arg === "--message" || arg === "-m" || arg === "--strategy" || arg === "-s" || arg === "--strategy-option" || arg === "-X") {
        i += 1;
        continue;
      }
      if (arg.startsWith("-")) {
        continue;
      }
      return arg;
    }
    return undefined;
  }

  private mergeConflictPaths(repo: MemGitRepo, head: string, target: string): string[] {
    const headMap = new Map<string, string>();
    for (const e of repo.lsTreeRecursive(head)) {
      headMap.set(e.path, e.oid);
    }
    const targetMap = new Map<string, string>();
    for (const e of repo.lsTreeRecursive(target)) {
      targetMap.set(e.path, e.oid);
    }
    const base = repo.mergeBase(head, target);
    const baseMap = new Map<string, string>();
    if (base) {
      for (const e of repo.lsTreeRecursive(base)) {
        baseMap.set(e.path, e.oid);
      }
    }
    const paths = new Set<string>();
    for (const rel of new Set([...headMap.keys(), ...targetMap.keys()])) {
      const headOid = headMap.get(rel) ?? null;
      const targetOid = targetMap.get(rel) ?? null;
      const baseOid = baseMap.get(rel) ?? null;
      if ((headOid ?? null) !== (baseOid ?? null) && (targetOid ?? null) !== (baseOid ?? null)) {
        paths.add(rel);
      }
    }
    return [...paths].sort();
  }

  private merge(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const target = this.mergeTargetArg(args);
    if (!target) {
      return fail("fatal: no merge target specified\n", 128);
    }
    const head = repo.resolveHead();
    const targetOid = repo.tryResolveOid(target);
    if (!head || !targetOid) {
      return fail(`fatal: bad revision '${target}'\n`, 128);
    }
    if (repo.isAncestor(head, targetOid)) {
      const raw = repo.headRaw();
      if (raw.startsWith("ref: ")) {
        repo.setRef(raw.slice(5).trim(), targetOid);
      } else {
        repo.setHead(targetOid);
      }
      repo.readTree(repo.parseCommit(targetOid).tree);
      this.applyTreeDiff(repo, head, targetOid, opts.cwd);
      this.conflictStates.delete(this.repoKey(opts.cwd));
      return ok();
    }
    const conflictPaths = this.mergeConflictPaths(repo, head, targetOid);
    if (conflictPaths.length > 0) {
      this.conflictStates.set(this.repoKey(opts.cwd), { conflictPaths });
    } else {
      this.conflictStates.delete(this.repoKey(opts.cwd));
    }
    return fail("error: could not apply changes during merge; resolve conflicts.\n", 1);
  }

  /**
   * In-process `git rebase --onto <newbase> <oldbase> HEAD` and `--abort`. On a
   * clean replay HEAD moves to the rebased tip and the worktree is updated; on
   * conflict the unmerged paths are held in rebaseState (read via
   * diff --diff-filter=U) and nothing is moved, matching what soda expects
   * before it aborts and falls back to its own carry handling.
   */
  private rebase(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    if (args.includes("--abort") || args.includes("--quit") || args.includes("--continue") || args.includes("--skip")) {
      this.conflictStates.delete(this.repoKey(opts.cwd));
      return ok();
    }
    const ontoIdx = args.indexOf("--onto");
    if (ontoIdx === -1) {
      return fail("memgit: only 'rebase --onto' is supported by the in-memory PAL.\n", 128);
    }
    const newbase = args[ontoIdx + 1];
    const oldbase = args[ontoIdx + 2];
    const head = repo.resolveHead();
    const outcome = rebaseOnto(repo, newbase, oldbase);
    if (!outcome.ok) {
      this.conflictStates.set(this.repoKey(opts.cwd), { conflictPaths: outcome.conflictPaths ?? [] });
      return fail("error: could not apply commit during rebase; resolve conflicts.\n", 1);
    }
    const raw = repo.headRaw();
    if (raw.startsWith("ref: ")) {
      repo.setRef(raw.slice(5).trim(), /* SAFETY: asserted as string. */ outcome.newTip as string);
    } else {
      repo.setHead(/* SAFETY: asserted as string. */ outcome.newTip as string);
    }
    repo.readTree(repo.parseCommit(/* SAFETY: asserted as string. */ outcome.newTip as string).tree);
    this.applyTreeDiff(repo, head, /* SAFETY: asserted as string. */ outcome.newTip as string, opts.cwd);
    this.conflictStates.delete(this.repoKey(opts.cwd));
    return ok();
  }

  /**
   * In-process git remotes against the bare remote's loose object DB. Remote
   * names resolve through the in-memory config (remote.<name>.url, set by
   * `git remote add`); push enforces fast-forward and --force-with-lease.
   */
  private remoteVerb(repo: MemGitRepo, args: string[]): BackendResult {
    const sub = args[0];
    if (sub === "remote") {
      if (args[1] === "add") {
        this.configForRepo(repo).set(`remote.${args[2]}.url`, args[3]);
      }
      return ok();
    }
    if (sub === "ls-remote") {
      const rest = args.slice(1).filter((a) => !a.startsWith("-"));
      return lsRemote(this.resolveRemote(repo, rest[0]), rest[1]);
    }
    if (sub === "fetch") {
      const rest = args.slice(1).filter((a) => !a.startsWith("-"));
      const remoteName = rest[0];
      return remoteFetch(repo, remoteName, this.resolveRemote(repo, remoteName), rest[1]);
    }
    // push [--force-with-lease=<ref>:<old>] <remote> <sha>:refs/heads/<branch>
    let lease: { ref: string; old: string } | undefined;
    let remoteName: string | undefined;
    let refspec: string | undefined;
    for (const a of args.slice(1)) {
      if (a.startsWith("--force-with-lease=")) {
        const v = a.slice("--force-with-lease=".length);
        const idx = v.lastIndexOf(":");
        lease = { ref: v.slice(0, idx), old: v.slice(idx + 1) };
      } else if (a.startsWith("-")) {
        continue;
      } else if (!remoteName) {
        remoteName = a;
      } else {
        refspec = a;
      }
    }
    if (!remoteName || !refspec) {
      return fail("memgit: unsupported push form\n", 128);
    }
    // refspec is either <src>:<dst> or a bare ref name (src == dst branch).
    const colon = refspec.indexOf(":");
    const src = colon === -1 ? refspec : refspec.slice(0, colon);
    const dst = colon === -1 ? `refs/heads/${refspec}` : refspec.slice(colon + 1);
    const branch = dst.replace("refs/heads/", "");
    const sha = repo.tryResolveOid(src);
    if (!sha) {
      return fail(`fatal: bad revision '${src}'\n`, 128);
    }
    const remoteRoot = this.resolveRemote(repo, remoteName);
    const rejectionKey = `${this.repoKey(remoteRoot)}\0${branch}`;
    const forcedRejections = this.forcedPushRejections.get(rejectionKey) ?? 0;
    if (forcedRejections > 0) {
      this.forcedPushRejections.set(rejectionKey, forcedRejections - 1);
      return fail(`! [rejected] ${branch} -> ${branch} (fetch first)\n`);
    }
    return remotePush(repo, remoteRoot, sha, branch, lease);
  }

  /** Resolve a remote name to its bare-repo path via in-memory config. */
  private resolveRemote(repo: MemGitRepo, name: string): string {
    return this.configForRepo(repo).get(`remote.${name}.url`) ?? name;
  }

  private config(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    void opts;
    const cfg = this.configForRepo(repo);
    if (args.includes("--list")) {
      // MemoryPal models only repo-local config. Real git under the harness's
      // isolated env has no global/system file, so --global/--system --list
      // reports nothing and exits non-zero.
      if (args.includes("--global") || args.includes("--system")) {
        return { status: 1, stdout: Buffer.alloc(0), stderr: "" };
      }
      const merged = new Map<string, string>();
      // Local config the harness seeded on disk, then the in-memory overlay.
      for (const [k, v] of this.allDiskConfig(this.rootFor(repo))) {
        merged.set(k.toLowerCase(), v);
      }
      for (const [k, v] of cfg) {
        merged.set(k.toLowerCase(), v);
      }
      const zero = args.includes("-z") || args.includes("--null");
      let out = "";
      for (const [k, v] of merged) {
        out += zero ? `${k}\n${v}\0` : `${k}=${v}\n`;
      }
      return ok(Buffer.from(out, "utf8"));
    }
    const showOrigin = args.includes("--show-origin");
    const rest = args.slice(1).filter((a) => a !== "--local" && a !== "--get" && a !== "--show-origin");
    if (rest.length >= 2) {
      // set: config [--local] <key> <value>
      cfg.set(rest[0], rest[1]);
      return ok();
    }
    // get: config [--local] [--get] [--show-origin] <key>
    let v = cfg.get(rest[0]);
    if (v === undefined) {
      v = this.gitConfigFromDisk(this.rootFor(repo), rest[0]);
    }
    if (v === undefined) {
      return { status: 1, stdout: Buffer.alloc(0), stderr: "" };
    }
    // git --show-origin prefixes the value with `file:<path>\t`; the only origin
    // memgit models is the repo-local config, so report that path.
    const out = showOrigin ? `file:${this.rootFor(repo)}/.git/config\t${v}\n` : `${v}\n`;
    return ok(out);
  }

  private rootFor(repo: MemGitRepo): string {
    for (const [root, r] of this.repos) {
      if (r === repo) {
        return root;
      }
    }
    return ".";
  }

  // Read a single key from the repo's real .git/config so values seeded by a
  // harness git config (the bootstrap path) resolve under memory too. Section
  // keys collapse to dotted form, e.g. [user] name -> user.name.
  private gitConfigFromDisk(root: string, key: string): string | undefined {
    let text: string;
    try {
      text = fs.readFileSync(`${root}/.git/config`, "utf8");
    } catch {
      return undefined;
    }
    let section = "";
    for (const raw of text.split(/\r?\n/)) {
      const line = raw.trim();
      const sec = line.match(/^\[(\S+)(?:\s+"(.*)")?\]$/);
      if (sec) {
        section = sec[2] ? `${sec[1]}.${sec[2]}` : sec[1];
        continue;
      }
      const kv = line.match(/^([^=]+)=(.*)$/);
      if (kv && `${section}.${kv[1].trim()}` === key) {
        return kv[2].trim();
      }
    }
    return undefined;
  }

  // Enumerate every key in the repo's real .git/config so `config --list`
  // reports harness-seeded values, mirroring gitConfigFromDisk's single-key read.
  private allDiskConfig(root: string): Map<string, string> {
    const out = new Map<string, string>();
    let text: string;
    try {
      text = fs.readFileSync(`${root}/.git/config`, "utf8");
    } catch {
      return out;
    }
    let section = "";
    for (const raw of text.split(/\r?\n/)) {
      const line = raw.trim();
      const sec = line.match(/^\[(\S+)(?:\s+"(.*)")?\]$/);
      if (sec) {
        section = sec[2] ? `${sec[1]}.${sec[2]}` : sec[1];
        continue;
      }
      const kv = line.match(/^([^=]+)=(.*)$/);
      if (kv) {
        out.set(`${section}.${kv[1].trim()}`, kv[2].trim());
      }
    }
    return out;
  }

  private configForRepo(repo: MemGitRepo): Map<string, string> {
    for (const [root, r] of this.repos) {
      if (r === repo) {
        return this.configFor(root);
      }
    }
    return new Map();
  }

  // --- porcelain (harness setup + assertions) ----------------------------

  private add(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const idx = this.indexFor(repo, opts);
    const rest = args.slice(1).filter((a) => a !== "--");
    const targets = rest.filter((a) => !a.startsWith("-"));
    const all = rest.includes("-A") || targets.includes(".") || targets.length === 0;
    const paths = all ? this.walkWorktree(opts.cwd) : targets.map((t) => t.split(path.sep).join("/"));
    if (rest.includes("-A")) {
      const tracked = idx.scratch ? [...idx.entries.keys()] : repo.indexEntries().map((entry) => entry.path);
      const present = new Set(paths);
      for (const rel of tracked) {
        if (!present.has(rel)) {
          paths.push(rel);
        }
      }
    }
    const repoRoot = this.rootFor(repo);
    for (const rel of paths) {
      const abs = path.join(opts.cwd, rel);
      if (!fs.existsSync(abs)) {
        if (idx.scratch) {
          idx.entries.delete(rel);
        } else {
          repo.updateIndexRemove(rel);
        }
        continue;
      }
      const content = this.cleanForPath(fs.readFileSync(abs), repoRoot, rel);
      const oid = repo.writeBlob(content);
      if (idx.scratch) {
        idx.entries.set(rel, { mode: "100644", oid, path: rel });
      } else {
        repo.updateIndexAdd(rel, "100644", oid);
      }
    }
    return ok();
  }

  private rm(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const rest = args.slice(1).filter((a) => a !== "--");
    const paths = rest.filter((a) => !a.startsWith("-"));
    for (const rel of paths.map((p) => this.normalizePathSpec(p))) {
      const abs = path.join(opts.cwd, rel);
      if (fs.existsSync(abs)) {
        fs.rmSync(abs, { recursive: true, force: true });
      }
      repo.updateIndexRemove(rel);
    }
    return ok();
  }

  /** Worktree-relative slash paths under cwd, excluding .git and .sd. */
  private walkWorktree(root: string): string[] {
    const out: string[] = [];
    const walk = (dir: string, prefix: string): void => {
      for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
        if (ent.name === ".git" || ent.name === ".sd") {
          continue;
        }
        const rel = prefix ? `${prefix}/${ent.name}` : ent.name;
        if (ent.isDirectory()) {
          walk(path.join(dir, ent.name), rel);
        } else {
          out.push(rel);
        }
      }
    };
    walk(root, "");
    return out;
  }

  // Hash a walked worktree entry the way git records it. walkWorktree yields a
  // directory junction or directory symlink as a single leaf because its Dirent
  // reports isDirectory() false on Windows. Reading such an entry as a regular
  // file throws EISDIR or ENOTDIR, so fall back to hashing the link target,
  // matching git's symlink blob content. Regular files and file symlinks read
  // their content unchanged.
  private hashWorktreeEntry(repo: MemGitRepo, repoRoot: string, rel: string, abs: string): string {
    try {
      const content = this.cleanForPath(fs.readFileSync(abs), repoRoot, rel);
      return repo.hashBlobNoWrite(content);
    } catch (err) {
      const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code;
      if (code === "EISDIR" || code === "ENOTDIR") {
        return repo.hashBlobNoWrite(Buffer.from(fs.readlinkSync(abs)));
      }
      throw err;
    }
  }

  /**
   * Emulate `git status --porcelain=v1 -z` over the real-fs worktree.
   *
   * autoDiscovery re-derives the actual add/edit/delete action from HEAD
   * presence (via cat-file batch-check) and worktree presence, so this only
   * needs to LIST the paths that differ from HEAD with a benign XY code. We
   * never emit the codes autoDiscovery skips (`!!`, `U*`, `AA`, `DD`, `T`).
   */
  private status(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const headMap = new Map<string, string>();
    if (repo.resolveHead()) {
      for (const e of repo.lsTreeRecursive("HEAD")) {
        headMap.set(e.path, e.oid);
      }
    }
    const idx = this.indexFor(repo, opts);
    const indexMap = new Map<string, string>();
    for (const e of idx.scratch ? [...idx.entries.values()] : repo.indexEntries()) {
      indexMap.set(e.path, e.oid);
    }
    const ignored = this.loadIgnore(opts.cwd);
    const wantIgnored = args.includes("--ignored");
    const records: Array<{ xy: string; rel: string }> = [];
    const seen = new Set<string>();
    const conflictPaths = new Set(this.conflictStates.get(this.repoKey(opts.cwd))?.conflictPaths ?? []);
    const sparsePaths = this.sparseCheckoutPaths.get(this.repoKey(opts.cwd));
    const repoRoot = this.rootFor(repo);
    for (const rel of conflictPaths) {
      records.push({ xy: "UU", rel });
      seen.add(rel);
    }
    for (const rel of this.walkWorktree(opts.cwd)) {
      if (ignored(rel)) {
        // Ignored paths are reported only when the caller asks for them, matching
        // `git status --porcelain --ignored`, which emits `!! <path>` entries.
        if (wantIgnored && !conflictPaths.has(rel)) {
          seen.add(rel);
          records.push({ xy: "!!", rel });
        }
        continue;
      }
      if (conflictPaths.has(rel)) {
        continue;
      }
      seen.add(rel);
      const abs = path.join(opts.cwd, rel);
      const exists = fs.existsSync(abs);
      const headOid = headMap.get(rel);
      const indexOid = indexMap.get(rel);
      const worktreeOid = exists ? this.hashWorktreeEntry(repo, repoRoot, rel, abs) : null;
      const lockedIndex = fs.existsSync(path.join(opts.cwd, ".git", "index.lock"));
      if (!exists) {
        if (headOid !== undefined) {
          const stagedDeletion = indexOid === undefined || indexOid !== headOid;
          records.push({ xy: stagedDeletion ? "D " : " D", rel });
        }
        continue;
      }
      if (headOid === undefined && indexOid === undefined) {
        records.push({ xy: "??", rel });
        continue;
      }
      let indexCode = " ";
      if (indexOid !== undefined) {
        indexCode = headOid === undefined || indexOid !== headOid ? (headOid === undefined ? "A" : "M") : " ";
      }
      let worktreeCode = " ";
      if (worktreeOid !== null) {
        if (indexOid !== undefined) {
          if (worktreeOid !== indexOid) {
            worktreeCode = "M";
          }
        } else if (headOid !== undefined && worktreeOid !== headOid) {
          worktreeCode = "M";
        }
      } else {
        worktreeCode = "D";
      }
      if (indexCode !== " " || worktreeCode !== " ") {
        records.push({ xy: `${indexCode}${worktreeCode}`, rel });
      } else if (lockedIndex && headOid !== undefined && indexOid !== undefined && indexOid === headOid) {
        records.push({ xy: "M ", rel });
      }
    }
    for (const rel of headMap.keys()) {
      if (sparsePaths !== undefined && !this.isInSparseCheckout(rel, sparsePaths)) {
        continue;
      }
      if (conflictPaths.has(rel)) {
        if (!seen.has(rel)) {
          records.push({ xy: "UU", rel });
        }
        continue;
      }
      if (!seen.has(rel)) {
        const indexOid = indexMap.get(rel);
        const stagedDeletion = indexOid === undefined || indexOid !== headMap.get(rel);
        records.push({ xy: stagedDeletion ? "D " : " D", rel });
      }
    }
    for (const rel of indexMap.keys()) {
      if (sparsePaths !== undefined && !this.isInSparseCheckout(rel, sparsePaths)) {
        continue;
      }
      if (seen.has(rel) || headMap.has(rel) || conflictPaths.has(rel)) {
        continue;
      }
      records.push({ xy: "A ", rel });
    }
    for (const rel of conflictPaths) {
      if (!seen.has(rel) && !headMap.has(rel)) {
        records.push({ xy: "UU", rel });
      }
    }
    records.sort((a, b) => (a.rel < b.rel ? -1 : a.rel > b.rel ? 1 : 0));
    if (args.includes("--porcelain=v2")) {
      const out: string[] = [];
      if (args.includes("--branch")) {
        const head = repo.resolveHead();
        const rawHead = repo.headRaw();
        const branch = rawHead.startsWith("ref: ") ? rawHead.slice(5).trim().replace(/^refs\/heads\//, "") : "(detached)";
        out.push(`# branch.oid ${head ?? "(initial)"}\0`);
        out.push(`# branch.head ${branch}\0`);
        const cfg = this.configForRepo(repo);
        const upstream = cfg.get(`branch.${branch}.merge`)?.replace(/^refs\/heads\//, "");
        if (upstream) {
          out.push(`# branch.upstream ${upstream}\0`);
          const upstreamOid = repo.resolveRevToCommit(upstream);
          if (head && upstreamOid) {
            out.push(`# branch.ab +${repo.revListCount(upstreamOid, head)} -${repo.revListCount(head, upstreamOid)}\0`);
          }
        }
      }
      for (const r of records) {
        if (r.xy === "??") {
          out.push(`? ${r.rel}\0`);
        } else if (r.xy === "!!") {
          out.push(`! ${r.rel}\0`);
        } else {
          const xy = r.xy.replace(/ /g, ".");
          out.push(`1 ${xy} N... 100644 100644 100644 0000000 0000000 ${r.rel}\0`);
        }
      }
      return ok(out.join(""));
    }
    return ok(records.map((r) => `${r.xy} ${r.rel}\0`).join(""));
  }

  /**
   * Minimal `.gitignore` matcher for the worktree root. Supports literal
   * relative paths, basenames, and directory prefixes. Tests needing full
   * gitignore semantics (negation, globs, nested ignore files) are
   * real-required.
   */
  private loadIgnore(cwd: string): (rel: string) => boolean {
    const file = path.join(cwd, ".gitignore");
    if (!fs.existsSync(file)) {
      return () => false;
    }
    const patterns = fs
      .readFileSync(file, "utf8")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l.length > 0 && !l.startsWith("#") && !l.startsWith("!"))
      .map((l) => l.replace(/^\//, "").replace(/\/$/, ""));
    if (patterns.length === 0) {
      return () => false;
    }
    return (rel: string): boolean => {
      const base = rel.split("/").pop() ?? rel;
      for (const p of patterns) {
        if (rel === p || base === p || rel.startsWith(`${p}/`) || rel.includes(`/${p}/`)) {
          return true;
        }
      }
      return false;
    };
  }
  private commit(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    let message = "";
    let amend = false;
    let noEdit = false;
    for (let i = 1; i < args.length; i += 1) {
      if (args[i] === "--amend") {
        amend = true;
      } else if (args[i] === "--no-edit") {
        noEdit = true;
      } else if (args[i] === "-m" || args[i] === "-qm" || args[i] === "-am" || args[i] === "-aqm") {
        message = args[i + 1] ?? "";
        i += 1;
      }
    }
    const cfg = this.configForRepo(repo);
    const currentHead = repo.resolveHead();
    let currentCommit: ReturnType<typeof repo.parseCommit> | null = null;
    if (amend && currentHead) {
      currentCommit = repo.parseCommit(currentHead);
    }
    if (amend) {
      if (!currentHead) {
        return fail("fatal: no HEAD commit to amend\n", 128);
      }
      if (noEdit && message.length === 0 && currentCommit) {
        message = currentCommit.message;
      }
    }
    const all = args.some((a) => a === "-a" || a === "--all" || (a.startsWith("-a") && a.includes("m")));
    if (all) {
      const repoRoot = this.rootFor(repo);
      for (const entry of repo.indexEntries()) {
        const abs = path.join(opts.cwd, entry.path);
        if (!fs.existsSync(abs)) {
          repo.updateIndexRemove(entry.path);
          continue;
        }
        const content = this.cleanForPath(fs.readFileSync(abs), repoRoot, entry.path);
        const oid = repo.writeBlob(content);
        repo.updateIndexAdd(entry.path, entry.mode, oid);
      }
    }
    const tree = repo.writeTree();
    const parents = amend && currentHead && currentCommit ? currentCommit.parents : currentHead ? [currentHead] : [];
    const when = this.commitClock++;
    const ident = { name: cfg.get("user.name") ?? "tester", email: cfg.get("user.email") ?? "t@t", when, tz: "+0000" };
    const { oid, body } = buildCommit(
      {
        tree,
        parents,
        author: ident,
        committer: ident,
        message: message.endsWith("\n") ? message : message + "\n",
      },
      repo.getObjectFormat(),
    );
    repo.writeObject("commit", body);
    // Advance the branch HEAD points at (or detached HEAD).
    const raw = repo.headRaw();
    if (raw.startsWith("ref: ")) {
      repo.setRef(raw.slice(5).trim(), oid);
    } else {
      repo.setHead(oid);
    }
    void opts;
    return ok(`[memgit ${oid.slice(0, 7)}] ${message}\n`);
  }

  private symbolicRef(repo: MemGitRepo, args: string[]): BackendResult {
    const raw = repo.headRaw();
    if (!raw.startsWith("ref: ")) {
      return fail("fatal: ref HEAD is not a symbolic ref\n", 128);
    }
    const ref = raw.slice(5).trim();
    if (args.includes("--short")) {
      return ok(ref.replace(/^refs\/heads\//, "") + "\n");
    }
    return ok(ref + "\n");
  }

  private show(repo: MemGitRepo, args: string[]): BackendResult {
    const spec = args.slice(1).find((a) => !a.startsWith("-")) ?? "";
    const colon = spec.indexOf(":");
    if (colon !== -1) {
      const ref = spec.slice(0, colon);
      const p = spec.slice(colon + 1);
      const oid = repo.lookupBlobAt(ref, p);
      if (!oid) {
        return fail(`fatal: path '${p}' does not exist in '${ref}'\n`, 128);
      }
      return ok(repo.readObject(oid).body);
    }
    const sha = repo.tryResolveOid(spec);
    if (!sha) {
      return fail(`fatal: bad revision '${spec}'\n`, 128);
    }
    const format = this.parseShowFormat(args);
    const summaryOnly = args.includes("-s") || format !== null;
    if (summaryOnly) {
      return ok(this.renderShowSummary(repo, sha, format ?? "%s%n%b"));
    }

    const parent = repo.parseCommit(sha).parents[0] ?? null;
    const showNameStatus = args.includes("--name-status");
    const showPatch = args.includes("--patch") || args.includes("-p");
    return ok(this.renderShowCommit(repo, sha, parent, showNameStatus, showPatch && !showNameStatus));
  }

  private renderShowCommit(repo: MemGitRepo, oid: string, parent: string | null, showNameStatus: boolean, showPatch: boolean): string {
    const c = repo.parseCommit(oid);
    const lines: string[] = [
      `commit ${oid}`,
      `Author: ${c.author.name} <${c.author.email}>`,
      `Date:   ${this.formatShowDate(c.author)}`,
      "",
      ...this.renderShowMessage(c.message),
    ];
    if (showNameStatus) {
      const entries = this.treeNameStatus(repo, parent, oid);
      if (entries.length > 0) {
        lines.push("");
        lines.push(...entries.map((entry) => `${entry.status}\t${entry.path}`));
      }
    }
    let out = `${lines.join("\n")}\n`;
    if (showPatch) {
      out += this.renderPatch(repo, parent, oid);
    }
    return out;
  }

  private renderShowMessage(message: string): string[] {
    const trimmed = message.replace(/\r?\n+$/, "");
    if (!trimmed) {
      return [];
    }
    return trimmed.split(/\r?\n/).map((line) => (line.length > 0 ? `    ${line}` : ""));
  }

  private formatShowDate(author: { when: number; tz?: string }): string {
    const d = new Date(author.when * 1000);
    const day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][d.getDay()];
    const month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][d.getMonth()];
    const date = d.getDate();
    const hours = String(d.getHours()).padStart(2, "0");
    const minutes = String(d.getMinutes()).padStart(2, "0");
    const seconds = String(d.getSeconds()).padStart(2, "0");
    const tz = author.tz ?? "+0000";
    return `${day} ${month} ${date} ${hours}:${minutes}:${seconds} ${d.getFullYear()} ${tz}`;
  }

  private parseShowFormat(args: string[]): string | null {
    const formatArg = args.find((a) => a.startsWith("--format="));
    if (formatArg) {
      return formatArg.slice("--format=".length);
    }
    const formatIndex = args.indexOf("--format");
    if (formatIndex !== -1) {
      return args[formatIndex + 1] ?? null;
    }
    return null;
  }

  private renderShowSummary(repo: MemGitRepo, oid: string, fmt: string): string {
    const rendered = this.renderCommit(repo, oid, fmt, "default");
    return rendered.length > 0 ? (rendered.endsWith("\n") ? rendered : `${rendered}\n`) : "\n";
  }

  /** A/M/D name-status between two commits (or the empty tree when null). */
  private treeNameStatus(
    repo: MemGitRepo,
    oldCommit: string | null,
    newCommit: string,
  ): Array<{ status: "A" | "M" | "D"; path: string }> {
    const oldMap = new Map<string, string>();
    if (oldCommit) {
      for (const e of repo.lsTreeRecursive(oldCommit)) {
        oldMap.set(e.path, e.oid);
      }
    }
    const newMap = new Map<string, string>();
    for (const e of repo.lsTreeRecursive(newCommit)) {
      newMap.set(e.path, e.oid);
    }
    const out: Array<{ status: "A" | "M" | "D"; path: string }> = [];
    for (const [p, oid] of newMap) {
      if (!oldMap.has(p)) {
        out.push({ status: "A", path: p });
      } else if (oldMap.get(p) !== oid) {
        out.push({ status: "M", path: p });
      }
    }
    for (const p of oldMap.keys()) {
      if (!newMap.has(p)) {
        out.push({ status: "D", path: p });
      }
    }
    out.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    return out;
  }

  /**
   * A/M/D name-status between a commit's tree and the LIVE working tree, the
   * `git diff --name-status <commit>` form. Mirrors `status`'s worktree walk:
   * untracked files that git would flag are reported as additions. Ignores the
   * index because soda never stages into the main index.
   */
  private treeWorktreeNameStatus(
    repo: MemGitRepo,
    base: string,
    cwd: string,
  ): Array<{ status: "A" | "M" | "D"; path: string }> {
    const baseMap = new Map<string, string>();
    for (const e of repo.lsTreeRecursive(base)) {
      baseMap.set(e.path, e.oid);
    }
    const ignored = this.loadIgnore(cwd);
    const seen = new Set<string>();
    const out: Array<{ status: "A" | "M" | "D"; path: string }> = [];
    const repoRoot = this.rootFor(repo);
    for (const rel of this.walkWorktree(cwd)) {
      if (ignored(rel)) {
        continue;
      }
      seen.add(rel);
      const abs = path.join(cwd, rel);
      if (!fs.existsSync(abs)) {
        continue;
      }
      const worktreeOid = this.hashWorktreeEntry(repo, repoRoot, rel, abs);
      const baseOid = baseMap.get(rel);
      if (baseOid === undefined) {
        out.push({ status: "A", path: rel });
      } else if (baseOid !== worktreeOid) {
        out.push({ status: "M", path: rel });
      }
    }
    for (const rel of baseMap.keys()) {
      if (!seen.has(rel)) {
        out.push({ status: "D", path: rel });
      }
    }
    out.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    return out;
  }

  /**
   * Unified patch between two commits, per changed file, fully in-process. The
   * hunk bodies come from the handrolled diff (diffHunks); the file header is
   * the standard diff --git / --- / +++ shell with commit-relative paths.
   */
  private renderPatch(repo: MemGitRepo, oldCommit: string | null, newCommit: string): string {
    let out = "";
    for (const e of this.treeNameStatus(repo, oldCommit, newCommit)) {
      const oldOid = oldCommit ? repo.lookupBlobAt(oldCommit, e.path) : null;
      const newOid = repo.lookupBlobAt(newCommit, e.path);
      const oldBuf = oldOid ? repo.readObject(oldOid).body : Buffer.alloc(0);
      const newBuf = newOid ? repo.readObject(newOid).body : Buffer.alloc(0);
      const hunks = diffHunks(oldBuf, newBuf);
      if (!hunks) {
        continue;
      }
      out += `diff --git a/${e.path} b/${e.path}\n`;
      out += oldOid ? `--- a/${e.path}\n` : "--- /dev/null\n";
      out += newOid ? `+++ b/${e.path}\n` : "+++ /dev/null\n";
      out += hunks;
    }
    return out;
  }

  /** Rewrite `git diff --no-index` temp-path headers to a/<path> b/<path>. */
  private diffVerb(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    // Staged-index guard: `diff --cached --quiet HEAD -- <path>`. Exit 0 when
    // the index matches HEAD for the path (soda never stages into the main
    // index, so this is the normal case), 1 when they differ.
    if (args.includes("--cached") && args.includes("--quiet")) {
      const dash = args.indexOf("--");
      const rel = dash !== -1 ? (args[dash + 1] ?? "").split(path.sep).join("/") : "";
      const headOid = repo.lookupBlobAt("HEAD", rel);
      const idx = this.indexFor(repo, opts);
      const entry = idx.scratch ? idx.entries.get(rel) : repo.indexEntries().find((e) => e.path === rel);
      const same = (headOid ?? null) === (entry ? entry.oid : null);
      return same ? ok() : { status: 1, stdout: Buffer.alloc(0), stderr: "" };
    }
    // Staged-index guard listing: `diff --cached --name-only -z` names every
    // path whose index entry differs from HEAD. soda's guard uses it to find
    // opened files that carry a separate user-staged change, a pure index-vs-HEAD
    // comparison with no worktree walk. In soda's normal flow the index matches
    // HEAD, so this returns nothing; a user `git add` is what makes a path appear.
    if (args.includes("--cached") && args.includes("--name-only")) {
      const headMap = new Map<string, string>();
      if (repo.resolveHead()) {
        for (const e of repo.lsTreeRecursive("HEAD")) {
          headMap.set(e.path, e.oid);
        }
      }
      const idx = this.indexFor(repo, opts);
      const idxEntries = idx.scratch ? [...idx.entries.values()] : repo.indexEntries();
      // Only a present index entry whose oid differs from HEAD is a staged
      // change. MemoryPal models a checked-out worktree with an EMPTY index
      // because soda never stages, and its status emulation treats an absent
      // index entry as mirroring HEAD rather than a staged deletion. Mirror that
      // here so a clean worktree with no user `git add` reports nothing, exactly
      // as the status-based guard did before.
      const names: string[] = [];
      for (const e of idxEntries) {
        if (headMap.get(e.path) !== e.oid) {
          names.push(e.path);
        }
      }
      names.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
      const zsep = args.includes("-z");
      return ok(names.map((p) => (zsep ? `${p}\0` : `${p}\n`)).join(""));
    }
    // Unmerged listing: soda resolves conflicts itself via merge-file, so the
    // in-memory index never holds unmerged (U) entries -- EXCEPT when an
    // in-process rebase or merge stopped on conflict, where the unmerged paths are held
    // in per-repo conflict state for soda to read before it aborts.
    if (args.includes("--diff-filter=U")) {
      const conflictState = this.conflictStates.get(this.rootFor(repo));
      if (conflictState) {
        return ok(conflictState.conflictPaths.map((p) => `${p}\n`).join(""));
      }
      return ok();
    }
    const range = args.find((a) => a.includes(".."));
    if (range && args.includes("--name-status")) {
      const [a, b] = range.split("..");
      const oldC = a ? repo.tryResolveOid(a) : null;
      const newC = b ? repo.tryResolveOid(b) : null;
      if (!newC) {
        return fail(`fatal: bad revision '${range}'\n`, 128);
      }
      const entries = this.treeNameStatus(repo, oldC, newC);
      if (args.includes("-z")) {
        return ok(entries.map((e) => `${e.status}\0${e.path}\0`).join(""));
      }
      return ok(entries.map((e) => `${e.status}\t${e.path}\n`).join(""));
    }
    const treeishPair = diffTreeishPair(args);
    if (treeishPair && args.includes("--name-status")) {
      const [a, b] = treeishPair;
      const oldC = a === EMPTY_TREE_OID ? null : repo.tryResolveOid(a);
      const newC = repo.tryResolveOid(b);
      if (a !== EMPTY_TREE_OID && !oldC) {
        return fail(`fatal: bad revision '${a}'\n`, 128);
      }
      if (!newC) {
        return fail(`fatal: bad revision '${b}'\n`, 128);
      }
      const entries = this.treeNameStatus(repo, oldC, newC);
      if (args.includes("-z")) {
        return ok(entries.map((e) => `${e.status}\0${e.path}\0`).join(""));
      }
      return ok(entries.map((e) => `${e.status}\t${e.path}\n`).join(""));
    }
    // `git diff --name-status <commit>`: compare a commit's tree to the LIVE
    // working tree (not another commit). soda uses this to tell a purely stale
    // origin checkout (empty diff) from genuine uncommitted work after a
    // from-inside sidequest finish.
    const singleRevs = args.slice(1).filter((a) => !a.startsWith("-"));
    if (singleRevs.length === 1 && args.includes("--name-status")) {
      const base = repo.tryResolveOid(singleRevs[0]);
      if (!base) {
        return fail(`fatal: bad revision '${singleRevs[0]}'\n`, 128);
      }
      const entries = this.treeWorktreeNameStatus(repo, base, opts.cwd);
      if (args.includes("-z")) {
        return ok(entries.map((e) => `${e.status}\0${e.path}\0`).join(""));
      }
      return ok(entries.map((e) => `${e.status}\t${e.path}\n`).join(""));
    }
    if (range) {
      const [a, b] = range.split("..");
      const oldC = a ? repo.tryResolveOid(a) : null;
      const newC = b ? repo.tryResolveOid(b) : null;
      if (!newC) {
        return fail(`fatal: bad revision '${range}'\n`, 128);
      }
      return ok(this.renderPatch(repo, oldC, newC));
    }
    return fail(
      `memgit: 'diff ${args.slice(1).join(" ")}' is not supported by the in-memory PAL.\n`,
      128,
    );
  }

  private log(repo: MemGitRepo, args: string[]): BackendResult {
    let limit = Number.POSITIVE_INFINITY;
    let format: string | null = null;
    let dateMode = "default";
    let pathFilter: string | null = null;
    let authorFilter: string | null = null;
    const revs: string[] = [];
    for (let i = 1; i < args.length; i += 1) {
      const a = args[i];
      if (a === "--") {
        pathFilter = (args[i + 1] ?? "").split(path.sep).join("/");
        break;
      }
      if (a === "--oneline") {
        format = "%h %s";
        continue;
      }
      if (a === "--follow") {
        continue;
      }
      if (a === "-S" || a.startsWith("-S")) {
        return fail(
          "memgit: 'log -S' is not supported by the in-memory PAL. Unsupported MemoryPal git operations require explicit contract or production-backend coverage, not silent flag fallback.\n",
          128,
        );
      }
      if (a === "-L" || a.startsWith("-L")) {
        return fail(
          "memgit: 'log -L' is not supported by the in-memory PAL. Unsupported MemoryPal git operations require explicit contract or production-backend coverage, not silent flag fallback.\n",
          128,
        );
      }
      if (a === "-n" || a === "--max-count") {
        limit = parseInt(args[i + 1] ?? "0", 10);
        i += 1;
        continue;
      }
      if (a.startsWith("--max-count=")) {
        limit = parseInt(a.slice("--max-count=".length), 10);
        continue;
      }
      const dash = a.match(/^-(\d+)$/);
      if (dash) {
        limit = parseInt(dash[1], 10);
        continue;
      }
      if (a.startsWith("--pretty=format:")) {
        format = a.slice("--pretty=format:".length);
        continue;
      }
      if (a.startsWith("--format=")) {
        format = a.slice("--format=".length);
        continue;
      }
      if (a.startsWith("--pretty=")) {
        if (a.slice("--pretty=".length) === "oneline") {
          format = "%h %s";
        }
        continue;
      }
      if (a.startsWith("--date=")) {
        dateMode = a.slice("--date=".length);
        continue;
      }
      if (a.startsWith("--author=")) {
        authorFilter = a.slice("--author=".length).toLowerCase();
        continue;
      }
      if (a.startsWith("-")) {
        continue;
      }
      revs.push(a);
    }

    let chain = this.collectCommits(repo, revs);
    if (pathFilter) {
      const pf = pathFilter;
      chain = chain.filter((oid) => {
        const here = repo.lookupBlobAt(oid, pf);
        const parent = repo.parseCommit(oid).parents[0] ?? null;
        const before = parent ? repo.lookupBlobAt(parent, pf) : null;
        return here !== before;
      });
    }
    if (authorFilter) {
      const af = authorFilter;
      chain = chain.filter((oid) => {
        const a = repo.parseCommit(oid).author;
        return `${a.name} <${a.email}>`.toLowerCase().includes(af);
      });
    }
    if (Number.isFinite(limit)) {
      chain = chain.slice(0, limit);
    }
    const fmt = format ?? "%H %s";
    const out = chain.map((oid) => this.renderCommit(repo, oid, fmt, dateMode));
    return ok(out.length > 0 ? out.join("\n") + "\n" : "");
  }

  /**
   * git blame --line-porcelain [<rev>] -- <path>. Attributes each line of the
   * file at <rev> (HEAD when omitted) to the first-parent commit that last
   * changed it, walking history and matching lines with an LCS so unchanged
   * lines carry back to their originating commit. Emits the per-line porcelain
   * header block soda's blame parser consumes. `--contents` stays out of subset
   * because vdiff injects its own runner in tests.
   */
  private blame(repo: MemGitRepo, args: string[]): BackendResult {
    let afterDashDash = false;
    let contents = false;
    const positional: string[] = [];
    const revs: string[] = [];
    for (let i = 1; i < args.length; i += 1) {
      const a = args[i];
      if (afterDashDash) {
        positional.push(a);
        continue;
      }
      if (a === "--") {
        afterDashDash = true;
        continue;
      }
      if (a === "--contents") {
        contents = true;
        i += 1;
        continue;
      }
      if (a.startsWith("-")) {
        continue;
      }
      revs.push(a);
    }
    if (contents) {
      return fail(
        "memgit: 'blame --contents' is not supported by the in-memory PAL. Unsupported MemoryPal git operations require explicit contract or production-backend coverage, not a tag or bypass.",
        128,
      );
    }
    const rel = (positional[0] ?? "").split(path.sep).join("/");
    if (!rel) {
      return fail("fatal: no path given to blame\n", 128);
    }
    const startRev = revs[0] ?? "HEAD";
    const head = repo.tryResolveOid(startRev);
    if (!head) {
      return fail(`fatal: no such ref: ${startRev}\n`, 128);
    }
    if (!repo.lookupBlobAt(head, rel)) {
      return fail(`fatal: no such path '${rel}' in ${startRev}\n`, 128);
    }
    const linesAt = (commit: string): string[] => {
      const oid = repo.lookupBlobAt(commit, rel);
      if (!oid) {
        return [];
      }
      const body = repo.readObject(oid).body.toString("utf8");
      if (body.length === 0) {
        return [];
      }
      const trimmed = body.endsWith("\n") ? body.slice(0, -1) : body;
      return trimmed.split("\n");
    };
    const targetLines = linesAt(head);
    const chain: string[] = [];
    let walk: string | null = head;
    while (walk) {
      chain.push(walk);
      walk = repo.parseCommit(walk).parents[0] ?? null;
    }
    const blameFor: (string | null)[] = new Array(targetLines.length).fill(null);
    let curLines = targetLines;
    // map[currentLineIndex] = targetLineIndex still awaiting attribution.
    let map: (number | null)[] = targetLines.map((_, idx) => idx);
    for (let k = 0; k < chain.length; k += 1) {
      const commit = chain[k];
      const parent = repo.parseCommit(commit).parents[0] ?? null;
      const parentLines = parent ? linesAt(parent) : [];
      const matched = lcsMatch(parentLines, curLines);
      const nextMap: (number | null)[] = new Array(parentLines.length).fill(null);
      for (let ci = 0; ci < curLines.length; ci += 1) {
        const targetIdx = map[ci];
        if (targetIdx == null) {
          continue;
        }
        const pi = matched[ci];
        if (parent === null || pi === -1) {
          if (blameFor[targetIdx] == null) {
            blameFor[targetIdx] = commit;
          }
        } else {
          nextMap[pi] = targetIdx;
        }
      }
      if (parent === null) {
        break;
      }
      curLines = parentLines;
      map = nextMap;
    }
    const parts: string[] = [];
    for (let i = 0; i < targetLines.length; i += 1) {
      const commit = blameFor[i] ?? head;
      const c = repo.parseCommit(commit);
      const finalLine = i + 1;
      parts.push(`${commit} ${finalLine} ${finalLine}`);
      parts.push(`author ${c.author.name}`);
      parts.push(`author-mail <${c.author.email}>`);
      parts.push(`author-time ${c.author.when}`);
      parts.push(`author-tz ${c.author.tz}`);
      parts.push(`committer ${c.committer.name}`);
      parts.push(`committer-mail <${c.committer.email}>`);
      parts.push(`committer-time ${c.committer.when}`);
      parts.push(`committer-tz ${c.committer.tz}`);
      parts.push(`summary ${c.message.split("\n")[0]}`);
      parts.push(`filename ${rel}`);
      parts.push(`\t${targetLines[i]}`);
    }
    return ok(parts.length > 0 ? parts.join("\n") + "\n" : "");
  }

  /** First-parent commit list for a `log` rev spec (range, single rev, HEAD). */
  private collectCommits(repo: MemGitRepo, revs: string[]): string[] {
    const range = revs.find((r) => r.includes(".."));
    const chain: string[] = [];
    if (range) {
      const [a, b] = range.split("..");
      const exclude = new Set<string>();
      let from = a ? repo.tryResolveOid(a) : null;
      while (from) {
        exclude.add(from);
        from = repo.parseCommit(from).parents[0] ?? null;
      }
      let to = b ? repo.tryResolveOid(b) : null;
      while (to && !exclude.has(to)) {
        chain.push(to);
        to = repo.parseCommit(to).parents[0] ?? null;
      }
      return chain;
    }
    let oid = repo.tryResolveOid(revs[0] ?? "HEAD");
    while (oid) {
      chain.push(oid);
      oid = repo.parseCommit(oid).parents[0] ?? null;
    }
    return chain;
  }

  /** Render one commit through a git `--pretty=format:` string (subset). */
  private renderCommit(repo: MemGitRepo, oid: string, fmt: string, dateMode: string): string {
    const c = repo.parseCommit(oid);
    const subject = c.message.split("\n")[0];
    const body = c.message.replace(/\n+$/, "");
    const map = {
      H: oid,
      h: oid.slice(0, 7),
      s: subject,
      B: body,
      P: c.parents.join(" "),
      p: c.parents.map((x) => x.slice(0, 7)).join(" "),
      an: c.author.name,
      ae: c.author.email,
      cn: c.committer.name,
      ce: c.committer.email,
      ad: this.formatDate(c.author.when, dateMode),
      cd: this.formatDate(c.committer.when, dateMode),
      ai: this.formatDate(c.author.when, "iso-strict"),
      ci: this.formatDate(c.committer.when, "iso-strict"),
      n: "\n",
    };
    return fmt.replace(
      /%(x09|an|ae|ad|ai|cn|ce|cd|ci|H|h|s|B|P|p|n)/g,
      (_, k: string) => (k === "x09" ? "\t" : lookupPrettyToken(map, k) ?? ""),
    );
  }

  /** Format a unix timestamp the way git's `--date` modes do (UTC, +0000). */
  private formatDate(when: number, mode: string): string {
    const d = new Date(when * 1000);
    if (mode === "iso-strict") {
      return d.toISOString().replace(/\.\d{3}Z$/, "+00:00");
    }
    if (mode === "iso") {
      return d.toISOString().replace("T", " ").replace(/\.\d{3}Z$/, " +0000");
    }
    return `${d.toUTCString()} +0000`;
  }
}
