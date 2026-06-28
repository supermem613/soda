// In-memory git backend: parses the argv soda's plumbing passes to `git` and
// serves it from a MemGitRepo, returning git-identical stdout/status. This is
// the proc-facet backend MemoryPal binds so non-hard-verb commands never spawn
// git. Out-of-subset verbs HARD-FAIL loudly so a mis-tagged test breaks rather
// than silently passing against a fake. `merge-file` is delegated to real git
// because it is a stateless temp-file function whose output must match byte for
// byte.

import { spawnSync } from "node:child_process";
import { MemGitRepo, type IndexEntry } from "./repo.js";
import { buildCommit } from "./objects.js";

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

function ok(stdout: Buffer | string = Buffer.alloc(0)): BackendResult {
  return { status: 0, stdout: typeof stdout === "string" ? Buffer.from(stdout, "utf8") : stdout, stderr: "" };
}

function fail(stderr: string, status = 1): BackendResult {
  return { status, stdout: Buffer.alloc(0), stderr };
}

/** Verbs the in-memory subset deliberately does not emulate. */
const OUT_OF_SUBSET = new Set([
  "rebase",
  "fetch",
  "push",
  "pull",
  "worktree",
  "reset",
  "checkout",
  "merge",
  "clone",
  "gc",
  "status",
  "log",
  "show",
  "diff",
  "branch",
  "tag",
  "commit",
  "stash",
  "cherry-pick",
  "blame",
]);

export class MemGitBackend {
  private readonly repos = new Map<string, MemGitRepo>();
  /** Scratch indexes keyed by their GIT_INDEX_FILE path. */
  private readonly scratchIndexes = new Map<string, Map<string, IndexEntry>>();
  private commitClock = 1700000000;

  /** Get or create the in-memory repo anchored at `repoRoot`. */
  repoFor(repoRoot: string): MemGitRepo {
    let repo = this.repos.get(repoRoot);
    if (!repo) {
      repo = new MemGitRepo();
      this.repos.set(repoRoot, repo);
    }
    return repo;
  }

  hasRepo(repoRoot: string): boolean {
    return this.repos.has(repoRoot);
  }

  reset(): void {
    this.repos.clear();
    this.scratchIndexes.clear();
    this.commitClock = 1700000000;
  }

  run(args: string[], opts: BackendOpts): BackendResult {
    const sub = args[0];
    if (sub === "merge-file") {
      // Stateless: delegate to real git for byte-identical conflict output.
      const r = spawnSync("git", args, { cwd: opts.cwd, input: opts.stdin });
      return { status: r.status ?? -1, stdout: r.stdout ?? Buffer.alloc(0), stderr: r.stderr?.toString("utf8") ?? "" };
    }
    if (OUT_OF_SUBSET.has(sub)) {
      return fail(
        `memgit: '${sub}' is not supported by the in-memory PAL. Tag this test 'real-required' to run it on the production PAL.`,
        128,
      );
    }
    const repo = this.repoFor(opts.cwd);
    switch (sub) {
      case "hash-object":
        return this.hashObject(repo, args, opts);
      case "cat-file":
        return this.catFile(repo, args, opts);
      case "rev-parse":
        return this.revParse(repo, args);
      case "rev-list":
        return this.revList(repo, args);
      case "merge-base":
        return this.mergeBase(repo, args);
      case "ls-tree":
        return this.lsTree(repo, args);
      case "read-tree":
        return this.readTree(repo, args, opts);
      case "update-index":
        return this.updateIndex(repo, args, opts);
      case "write-tree":
        return this.writeTree(repo, opts);
      case "update-ref":
        return this.updateRef(repo, args);
      case "commit-tree":
        return this.commitTree(repo, args, opts);
      case "config":
        return this.config(args);
      default:
        return fail(`memgit: unsupported git subcommand '${sub}'`, 128);
    }
  }

  // --- scratch index helpers ---------------------------------------------

  private indexFor(repo: MemGitRepo, opts: BackendOpts): { entries: Map<string, IndexEntry>; scratch: boolean } {
    const idxFile = opts.env?.GIT_INDEX_FILE;
    if (idxFile) {
      let m = this.scratchIndexes.get(idxFile);
      if (!m) {
        m = new Map();
        this.scratchIndexes.set(idxFile, m);
      }
      return { entries: m, scratch: true };
    }
    return { entries: null as unknown as Map<string, IndexEntry>, scratch: false };
  }

  // --- subcommands --------------------------------------------------------

  private hashObject(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
    const write = args.includes("-w");
    const content = opts.stdin ?? Buffer.alloc(0);
    // --path only affects content filters; autocrlf is pinned off, so the oid
    // is the plain blob hash either way.
    const oid = write ? repo.writeBlob(content) : repo.hashBlobNoWrite(content);
    return ok(oid + "\n");
  }

  private catFile(repo: MemGitRepo, args: string[], opts: BackendOpts): BackendResult {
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
    if (args[1] === "-t") {
      const oid = repo.tryResolveOid(args[2]);
      if (!oid) {
        return fail(`fatal: Not a valid object name ${args[2]}\n`, 128);
      }
      return ok(repo.readObject(oid).type + "\n");
    }
    // cat-file <type> <sha> or cat-file blob <sha>
    const oid = repo.tryResolveOid(args[2]);
    if (!oid) {
      return fail(`fatal: Not a valid object name ${args[2]}\n`, 128);
    }
    return ok(repo.readObject(oid).body);
  }

  private revParse(repo: MemGitRepo, args: string[]): BackendResult {
    // rev-parse --verify --quiet <rev>^{commit}
    const rest = args.slice(1).filter((a) => a !== "--verify" && a !== "--quiet");
    const rev = rest[0];
    const oid = repo.resolveRevToCommit(rev);
    if (!oid) {
      // --quiet wants an empty stdout + nonzero status.
      return args.includes("--quiet") ? { status: 1, stdout: Buffer.alloc(0), stderr: "" } : fail(`fatal: bad revision '${rev}'\n`, 128);
    }
    return ok(oid + "\n");
  }

  private revList(repo: MemGitRepo, args: string[]): BackendResult {
    const wantCount = args.includes("--count");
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
      return repo.isAncestor(a, b) ? ok() : { status: 1, stdout: Buffer.alloc(0), stderr: "" };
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
    const set = (path: string, mode: string, oid: string): void => {
      if (idx.scratch) {
        idx.entries.set(path, { mode, oid, path });
      } else {
        repo.updateIndexAdd(path, mode, oid);
      }
    };
    const remove = (path: string): void => {
      if (idx.scratch) {
        idx.entries.delete(path);
      } else {
        repo.updateIndexRemove(path);
      }
    };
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

  private writeTree(repo: MemGitRepo, opts: BackendOpts): BackendResult {
    const idx = this.indexFor(repo, opts);
    const entries = idx.scratch ? [...idx.entries.values()] : repo.indexEntries();
    const oid = repo.writeTreeFromEntries(entries);
    return ok(oid + "\n");
  }

  private updateRef(repo: MemGitRepo, args: string[]): BackendResult {
    if (args[1] === "-d") {
      repo.deleteRef(args[2]);
      return ok();
    }
    if (args[1] === "--no-deref" && args[2] === "HEAD") {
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
    const { oid, body } = buildCommit({
      tree,
      parents,
      author: ident,
      committer: ident,
      message: message.endsWith("\n") ? message : message + "\n",
    });
    repo.writeObject("commit", body);
    void opts;
    return ok(oid + "\n");
  }

  private config(args: string[]): BackendResult {
    // The only config reads soda makes through git are remote.origin.url and a
    // per-key get. The in-memory repo has no remote/config, so report "not set".
    void args;
    return { status: 1, stdout: Buffer.alloc(0), stderr: "" };
  }
}
