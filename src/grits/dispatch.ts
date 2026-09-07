import type { GritsPalContext } from "./types.js";

/**
 * Map soda git argv onto the published @supermem613/grits `git` PAL.
 * Unknown argv returns null so the backend can warn and fall back.
 */
export type GritsPalCall = {
  kind: "pal";
  slot: string;
  context: GritsPalContext;
};

export type GritsConfigListCall = {
  kind: "config-list";
  localOnly: boolean;
};

export type GritsLsFilesSCall = {
  kind: "ls-files-s";
};

export type GritsDispatch = GritsPalCall | GritsConfigListCall | GritsLsFilesSCall;

function stripConfigOverrides(args: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "-c") {
      i += 1;
      continue;
    }
    out.push(args[i]!);
  }
  return out;
}

function hasFlag(args: readonly string[], flag: string): boolean {
  return args.includes(flag);
}

function afterDoubleDash(args: readonly string[]): string[] {
  const idx = args.indexOf("--");
  if (idx === -1) {
    return [];
  }
  return args.slice(idx + 1);
}

function firstPositional(args: readonly string[]): string | undefined {
  for (const token of args.slice(1)) {
    if (token === "--") {
      break;
    }
    if (!token.startsWith("-")) {
      return token;
    }
  }
  return undefined;
}

function positionals(args: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 1; i < args.length; i += 1) {
    const token = args[i]!;
    if (token === "--") {
      break;
    }
    if (token.startsWith("-")) {
      continue;
    }
    out.push(token);
  }
  return out;
}

function repoContext(cwd: string, extra: GritsPalContext = {}): GritsPalContext {
  return { repositoryPath: cwd, ...extra };
}

function dispatchStatus(args: readonly string[], cwd: string): GritsDispatch | null {
  const pathspecs = afterDoubleDash(args).map((spec) => spec.replace(/^:\(literal\)/, ""));
  if (hasFlag(args, "--porcelain=v2") && hasFlag(args, "--branch")) {
    return { kind: "pal", slot: "statusBranch", context: repoContext(cwd) };
  }
  if (hasFlag(args, "--porcelain=v1") || hasFlag(args, "--porcelain")) {
    if (hasFlag(args, "--ignored")) {
      return { kind: "pal", slot: "statusFullWithIgnored", context: repoContext(cwd) };
    }
    if (pathspecs.length === 1) {
      return { kind: "pal", slot: "statusFullScoped", context: repoContext(cwd, { path: pathspecs[0] }) };
    }
    if (pathspecs.length > 1) {
      return null;
    }
    if (hasFlag(args, "-z") || hasFlag(args, "--porcelain=v1")) {
      return { kind: "pal", slot: "statusFull", context: repoContext(cwd) };
    }
    return { kind: "pal", slot: "statusPorcelain", context: repoContext(cwd) };
  }
  return null;
}

function dispatchLsFiles(args: readonly string[]): GritsDispatch | null {
  const rest = args.slice(1);
  if (rest.length === 1 && (rest[0] === "-s" || rest[0] === "--stage")) {
    return { kind: "ls-files-s" };
  }
  return null;
}

function dispatchConfig(args: readonly string[], cwd: string): GritsDispatch | null {
  if (hasFlag(args, "--list")) {
    return { kind: "config-list", localOnly: hasFlag(args, "--local") };
  }
  if (hasFlag(args, "--get") || hasFlag(args, "--show-origin")) {
    const key = firstPositional(args);
    if (!key) {
      return null;
    }
    return { kind: "pal", slot: "configShowOrigin", context: repoContext(cwd, { path: key }) };
  }
  return null;
}

function dispatchUpdateIndex(args: readonly string[], cwd: string, stdin?: string): GritsDispatch | null {
  if (hasFlag(args, "--index-info")) {
    return { kind: "pal", slot: "updateIndexInfo", context: repoContext(cwd, { stdin }) };
  }
  if (hasFlag(args, "--force-remove")) {
    const pathspec = firstPositional(args);
    return {
      kind: "pal",
      slot: hasFlag(args, "--") ? "updateIndexForceRemovePathspec" : "updateIndexForceRemove",
      context: repoContext(cwd, { path: pathspec }),
    };
  }
  if (hasFlag(args, "--cacheinfo")) {
    return {
      kind: "pal",
      slot: "updateIndexCacheinfo",
      context: repoContext(cwd, { stdin: firstPositional(args) }),
    };
  }
  return null;
}

function dispatchRevList(args: readonly string[], cwd: string): GritsDispatch | null {
  if (hasFlag(args, "--parents")) {
    return {
      kind: "pal",
      slot: "revListParents",
      context: repoContext(cwd, { rev: firstPositional(args) ?? "HEAD" }),
    };
  }
  if (hasFlag(args, "--objects")) {
    return {
      kind: "pal",
      slot: "revListObjects",
      context: repoContext(cwd, { rev: firstPositional(args) ?? "HEAD" }),
    };
  }
  if (hasFlag(args, "--count")) {
    const range = firstPositional(args);
    if (!range || range.includes("..")) {
      return null;
    }
    return { kind: "pal", slot: "revListCount", context: repoContext(cwd, { rev: range }) };
  }
  if (hasFlag(args, "--max-parents=0")) {
    return { kind: "pal", slot: "firstCommit", context: repoContext(cwd, { rev: "HEAD" }) };
  }
  return null;
}

function dispatchHashObject(args: readonly string[], cwd: string, stdin?: string): GritsDispatch | null {
  const write = hasFlag(args, "-w");
  const stdinFlag = hasFlag(args, "--stdin");
  const stdinPaths = hasFlag(args, "--stdin-paths");
  const pathFlag = args.find((token) => token.startsWith("--path="));
  if (stdinPaths) {
    const paths = (stdin ?? "").split(/\r?\n/).filter((line) => line.length > 0);
    return {
      kind: "pal",
      slot: write ? "hashObjectWriteBatch" : "hashObjectWriteBatchAsync",
      context: repoContext(cwd, { paths, stdin }),
    };
  }
  if (stdinFlag) {
    const extra = pathFlag ? { path: pathFlag.slice("--path=".length), stdin } : { stdin };
    return {
      kind: "pal",
      slot: write ? "hashObjectStdin" : "hashObjectNoWrite",
      context: repoContext(cwd, extra),
    };
  }
  const filePath = firstPositional(args);
  if (!filePath) {
    return null;
  }
  return {
    kind: "pal",
    slot: write ? "hashObjectForPath" : "hashObjectForPathNoWrite",
    context: repoContext(cwd, { path: filePath }),
  };
}

/**
 * Translate one GitBackend argv into a grits PAL call.
 * `stdin` is UTF-8 text when the git op piped a body; binary stdin stays unmapped.
 */
export function dispatchGitArgs(
  args: readonly string[],
  cwd: string,
  stdin?: string,
): GritsDispatch | null {
  const stripped = stripConfigOverrides(args);
  if (stripped.length === 0) {
    return null;
  }
  const verb = stripped[0]!;
  switch (verb) {
    case "status":
      return dispatchStatus(stripped, cwd);
    case "config":
      return dispatchConfig(stripped, cwd);
    case "ls-files":
      return dispatchLsFiles(stripped);
    case "hash-object":
      return dispatchHashObject(stripped, cwd, stdin);
    case "rev-parse":
      return { kind: "pal", slot: "revParse", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "rev-list":
      return dispatchRevList(stripped, cwd);
    case "read-tree":
      return { kind: "pal", slot: "readTree", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "write-tree":
      return { kind: "pal", slot: "writeTree", context: repoContext(cwd) };
    case "update-index":
      return dispatchUpdateIndex(stripped, cwd, stdin);
    case "update-ref": {
      if (hasFlag(stripped, "-d")) {
        return { kind: "pal", slot: "deleteRef", context: repoContext(cwd, { ref: firstPositional(stripped) }) };
      }
      const refs = positionals(stripped);
      const slot = hasFlag(stripped, "--no-deref") ? "updateRefNoDeref" : "updateRef";
      return { kind: "pal", slot, context: repoContext(cwd, { ref: refs[0], newId: refs[1] }) };
    }
    case "branch":
      if (hasFlag(stripped, "-r") && hasFlag(stripped, "--contains")) {
        return {
          kind: "pal",
          slot: "remoteBranchesContaining",
          context: repoContext(cwd, { rev: firstPositional(stripped) }),
        };
      }
      return null;
    case "checkout": {
      if (hasFlag(stripped, "--detach")) {
        return { kind: "pal", slot: "checkoutDetach", context: repoContext(cwd, { target: firstPositional(stripped) }) };
      }
      const dash = afterDoubleDash(stripped);
      if (dash.length > 0) {
        return {
          kind: "pal",
          slot: "checkoutPath",
          context: repoContext(cwd, { rev: firstPositional(stripped), path: dash[0] }),
        };
      }
      return { kind: "pal", slot: "checkout", context: repoContext(cwd, { target: firstPositional(stripped) }) };
    }
    case "reset":
      if (hasFlag(stripped, "--hard")) {
        return { kind: "pal", slot: "resetHard", context: repoContext(cwd, { target: firstPositional(stripped) ?? "HEAD" }) };
      }
      return null;
    case "merge":
      if (hasFlag(stripped, "--ff-only")) {
        return { kind: "pal", slot: "mergeFfOnly", context: repoContext(cwd, { target: firstPositional(stripped) }) };
      }
      return null;
    case "rebase":
      if (hasFlag(stripped, "--abort")) {
        return { kind: "pal", slot: "rebaseAbort", context: repoContext(cwd) };
      }
      if (hasFlag(stripped, "--onto")) {
        const pos = positionals(stripped);
        return {
          kind: "pal",
          slot: "rebaseOnto",
          context: repoContext(cwd, { target: pos[0], rev: pos[1], ref: pos[2] }),
        };
      }
      return null;
    case "tag": {
      if (hasFlag(stripped, "-d")) {
        return { kind: "pal", slot: "tagDelete", context: repoContext(cwd, { name: firstPositional(stripped) }) };
      }
      if (hasFlag(stripped, "--list")) {
        return { kind: "pal", slot: "tagList", context: repoContext(cwd, { name: firstPositional(stripped) }) };
      }
      if (hasFlag(stripped, "-a")) {
        const messageIdx = stripped.indexOf("-m");
        return {
          kind: "pal",
          slot: "tagAnnotated",
          context: repoContext(cwd, {
            name: firstPositional(stripped),
            message: messageIdx >= 0 ? stripped[messageIdx + 1] : undefined,
          }),
        };
      }
      return { kind: "pal", slot: "tagCreate", context: repoContext(cwd, { name: firstPositional(stripped) }) };
    }
    case "ls-tree": {
      const rev = firstPositional(stripped) ?? "HEAD";
      if (hasFlag(stripped, "--name-only") && hasFlag(stripped, "-z")) {
        return { kind: "pal", slot: "lsTreeNameOnlyZ", context: repoContext(cwd, { rev }) };
      }
      if (hasFlag(stripped, "--name-only")) {
        return { kind: "pal", slot: "lsTreeNameOnly", context: repoContext(cwd, { rev }) };
      }
      if (hasFlag(stripped, "-r") && hasFlag(stripped, "-z")) {
        return { kind: "pal", slot: "lsTreeRecursiveZ", context: repoContext(cwd, { rev }) };
      }
      if (hasFlag(stripped, "-z")) {
        return {
          kind: "pal",
          slot: "lsTreeInfoZ",
          context: repoContext(cwd, { rev, path: afterDoubleDash(stripped)[0] }),
        };
      }
      return {
        kind: "pal",
        slot: "lsTreePath",
        context: repoContext(cwd, { rev, path: afterDoubleDash(stripped)[0] }),
      };
    }
    case "mktree":
      return { kind: "pal", slot: "mktree", context: repoContext(cwd, { stdin }) };
    case "show":
      return { kind: "pal", slot: "show", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "log":
      return { kind: "pal", slot: "logFormat", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "diff": {
      if (hasFlag(stripped, "--no-index")) {
        const files = afterDoubleDash(stripped);
        return { kind: "pal", slot: "noIndex", context: repoContext(cwd, { path: files[0], dest: files[1] }) };
      }
      if (hasFlag(stripped, "--cached") && hasFlag(stripped, "--quiet")) {
        return {
          kind: "pal",
          slot: "cachedQuiet",
          context: repoContext(cwd, { path: afterDoubleDash(stripped)[0] }),
        };
      }
      if (hasFlag(stripped, "--cached") && hasFlag(stripped, "--name-only")) {
        return { kind: "pal", slot: "stagedNames", context: repoContext(cwd) };
      }
      if (hasFlag(stripped, "--name-only") && hasFlag(stripped, "--diff-filter=U")) {
        return { kind: "pal", slot: "unmergedNames", context: repoContext(cwd) };
      }
      if (hasFlag(stripped, "--name-status")) {
        const revs = positionals(stripped);
        if (revs.length >= 2) {
          return {
            kind: "pal",
            slot: "nameStatusZBetween",
            context: repoContext(cwd, { rev: revs[0], otherRev: revs[1] }),
          };
        }
        return { kind: "pal", slot: "nameStatusZ", context: repoContext(cwd, { rev: revs[0] }) };
      }
      return null;
    }
    case "cat-file":
      if (hasFlag(stripped, "-t")) {
        return { kind: "pal", slot: "catFileType", context: repoContext(cwd, { rev: firstPositional(stripped) }) };
      }
      return { kind: "pal", slot: "catBlob", context: repoContext(cwd, { rev: firstPositional(stripped) }) };
    case "commit-tree": {
      const pos = positionals(stripped);
      const messageIdx = stripped.indexOf("-m");
      const parents: string[] = [];
      for (let i = 0; i < stripped.length; i += 1) {
        if (stripped[i] === "-p" && stripped[i + 1]) {
          parents.push(stripped[i + 1]!);
        }
      }
      return {
        kind: "pal",
        slot: "commitTree",
        context: repoContext(cwd, {
          tree: pos[0],
          message: messageIdx >= 0 ? stripped[messageIdx + 1] : undefined,
          parents,
        }),
      };
    }
    case "blame":
      return {
        kind: "pal",
        slot: hasFlag(stripped, "--contents") ? "porcelain" : "revPath",
        context: repoContext(cwd, { path: afterDoubleDash(stripped)[0] ?? firstPositional(stripped) }),
      };
    case "merge-base":
      return {
        kind: "pal",
        slot: "mergeBase",
        context: repoContext(cwd, { rev: positionals(stripped)[0], otherRev: positionals(stripped)[1] }),
      };
    case "sparse-checkout":
      if (hasFlag(stripped, "init")) {
        return { kind: "pal", slot: "sparseCheckoutInitCone", context: repoContext(cwd) };
      }
      return { kind: "pal", slot: "sparseCheckoutSet", context: repoContext(cwd, { paths: afterDoubleDash(stripped) }) };
    case "worktree": {
      const action = stripped[1];
      if (action === "remove") {
        return { kind: "pal", slot: "removeForce", context: repoContext(cwd, { path: firstPositional(stripped.slice(1)) }) };
      }
      if (action === "move") {
        const pos = positionals(stripped);
        return { kind: "pal", slot: "move", context: repoContext(cwd, { path: pos[0], dest: pos[1] }) };
      }
      if (action === "prune") {
        return { kind: "pal", slot: "prune", context: repoContext(cwd) };
      }
      if (action === "add" && hasFlag(stripped, "--detach")) {
        const pos = positionals(stripped);
        return { kind: "pal", slot: "addDetach", context: repoContext(cwd, { dest: pos[0], rev: pos[1] }) };
      }
      if (action === "add") {
        const pos = positionals(stripped);
        return { kind: "pal", slot: "addNoCheckout", context: repoContext(cwd, { dest: pos[0], rev: pos[1] }) };
      }
      return null;
    }
    default:
      return null;
  }
}
