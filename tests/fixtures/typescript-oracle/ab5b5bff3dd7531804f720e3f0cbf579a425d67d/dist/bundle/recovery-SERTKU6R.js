import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  scanRecoveryArtifacts
} from "./chunk-7HWW5ZXF.js";
import "./chunk-SKXBSMAV.js";
import {
  readArchive,
  writeArchive
} from "./chunk-QCC7B5UR.js";
import "./chunk-FUS2ZEMR.js";
import {
  invocationWorkingDir,
  resolveFilesystemArtifactPath
} from "./chunk-ANZCHQB5.js";
import {
  refreshStaleCheckout,
  runCommand,
  runDiagnosticCommand,
  runMutatingCommand
} from "./chunk-IPXSZ7BA.js";
import {
  mutateGlobalSidequests,
  readGlobalSidequests,
  readPending
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  mainGitDir,
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/stateArchive.ts
import path from "node:path";
var MANIFEST = "manifest.json";
var SIDEQUESTS = "sidequests.json";
var WORKSPACE_PREFIX = "workspace/";
var WORKTREE_PREFIX = "worktree/";
async function exportState(ctx, output, command) {
  if (!output) {
    throw new SodaError({ sdMessage: `soda: ${command} requires -o <file>.` });
  }
  const out = resolveFilesystemArtifactPath(invocationWorkingDir(ctx.globals ?? {}), output);
  const head = readHeadDirect(ctx.repoRoot);
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = scopedSidequests(ctx.homeDir, mainRepoRoot);
  const worktreeEntries = pendingWorktreeFiles(ctx.workspaceDir, ctx.wtName);
  const workspaceEntries = workspaceFiles(ctx.workspaceDir).map((rel) => ({
    name: `${WORKSPACE_PREFIX}${rel}`,
    sourcePath: path.join(ctx.workspaceDir, rel)
  }));
  const manifest = {
    kind: "soda-state-export",
    version: 1,
    exportedAt: (/* @__PURE__ */ new Date()).toISOString(),
    repoRoot: mainRepoRoot,
    worktree: ctx.wtName,
    head: head.sha,
    ref: head.ref,
    workspaceFiles: workspaceEntries.length,
    worktreeFiles: worktreeEntries.length,
    sidequests: Object.keys(sidequests.sidequests).length
  };
  await writeArchive(out, [
    { name: MANIFEST, data: Buffer.from(JSON.stringify(manifest, null, 2) + "\n", "utf8") },
    { name: SIDEQUESTS, data: Buffer.from(JSON.stringify(sidequests, null, 2) + "\n", "utf8") },
    ...workspaceEntries,
    ...worktreeEntries
  ]);
  return new StructuredResult(command, { file: out, workspaceFiles: workspaceEntries.length, sidequests: manifest.sidequests });
}
async function importState(ctx, from, command) {
  if (!from) {
    throw new SodaError({ sdMessage: `soda: ${command} requires -i <file>.` });
  }
  const archive = await readArchive(resolveFilesystemArtifactPath(invocationWorkingDir(ctx.globals ?? {}), from));
  if (!archive.has(MANIFEST)) {
    throw new SodaError({ sdMessage: `soda: ${command} archive is missing manifest.json.` });
  }
  let workspaceFiles2 = 0;
  for (const [entry, data] of archive) {
    if (!entry.startsWith(WORKSPACE_PREFIX)) {
      continue;
    }
    const rel = entry.slice(WORKSPACE_PREFIX.length);
    assertSafeArchivePath(rel);
    const dest = path.join(ctx.workspaceDir, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, data);
    workspaceFiles2 += 1;
  }
  let worktreeFiles = 0;
  for (const [entry, data] of archive) {
    if (!entry.startsWith(WORKTREE_PREFIX)) {
      continue;
    }
    const rel = entry.slice(WORKTREE_PREFIX.length);
    assertSafeArchivePath(rel);
    const dest = path.join(ctx.repoRoot, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, data);
    worktreeFiles += 1;
  }
  const sidequests = archive.get(SIDEQUESTS);
  let sidequestCount = 0;
  if (sidequests) {
    const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
    const parsed = (
      /* SAFETY: asserted as ReturnType<typeof readGlobalSidequests>. */
      JSON.parse(sidequests.toString("utf8"))
    );
    await mutateGlobalSidequests(ctx.homeDir, (registry) => {
      for (const [name, entry] of Object.entries(parsed.sidequests ?? {})) {
        registry.sidequests[name] = { ...entry, repoRoot: mainRepoRoot };
        sidequestCount += 1;
      }
    });
  }
  return new StructuredResult(command, { workspaceFiles: workspaceFiles2, worktreeFiles, sidequests: sidequestCount });
}
function pendingWorktreeFiles(workspaceDir, wtName) {
  const entries = [];
  const pending = readPending(workspaceDir, wtName);
  for (const changelist of Object.values(pending.changelists)) {
    for (const file of changelist.files) {
      if (file.action === "delete" || !fs.existsSync(file.workspacePath)) {
        continue;
      }
      const rel = path.relative(path.dirname(workspaceDir), file.workspacePath).split(path.sep).join("/");
      if (rel.startsWith("..") || path.isAbsolute(rel)) {
        continue;
      }
      entries.push({ name: `${WORKTREE_PREFIX}${rel}`, sourcePath: file.workspacePath });
    }
  }
  return entries;
}
function workspaceFiles(workspaceDir) {
  const out = [];
  const walk = (dir, prefix) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === "journal") {
        continue;
      }
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const abs = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(abs, rel);
      } else if (entry.isFile()) {
        out.push(rel);
      }
    }
  };
  if (fs.existsSync(workspaceDir)) {
    walk(workspaceDir, "");
  }
  return out.sort();
}
function scopedSidequests(homeDir, repoRoot) {
  const registry = readGlobalSidequests(homeDir);
  const sidequests = Object.fromEntries(
    Object.entries(registry.sidequests).filter(([, entry]) => path.resolve(entry.repoRoot) === path.resolve(repoRoot))
  );
  return { version: registry.version, sidequests };
}
function assertSafeArchivePath(rel) {
  if (rel === "" || rel.includes("\0") || path.isAbsolute(rel) || rel.split("/").includes("..")) {
    throw new SodaError({ sdMessage: `soda: unsafe state archive path ${JSON.stringify(rel)}.` });
  }
}

// src/commands/recovery.ts
function registerRecovery(globals) {
  return async (op, opts) => {
    switch (op ?? "scan") {
      case "export":
        return runCommand("recovery", globals, (ctx) => exportState(ctx, opts.output, "recovery"));
      case "import":
        return runMutatingCommand("recovery", globals, "importing soda recovery state", (ctx) => importState(ctx, opts.from, "recovery"));
      case "scan":
        return runDiagnosticCommand("recovery", globals, async (ctx) => new StructuredResult("recovery", scanRecoveryArtifacts({
          repoRoot: ctx.repoRoot,
          workspaceDir: ctx.workspaceDir,
          wtName: ctx.wtName,
          homeDir: ctx.homeDir,
          staleCheckoutRefresh: ctx.staleCheckoutRefresh
        })), { unsubmitRecoveryAccess: "all-worktrees" });
      case "fix":
        return runMutatingCommand("recovery", globals, "repairing a stale sidequest checkout marker", async (ctx) => {
          const result = ctx.staleCheckoutRefresh.refreshed ? ctx.staleCheckoutRefresh : await refreshStaleCheckout(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
          const data = {
            op: "fix",
            worktree: ctx.wtName,
            refreshed: result.refreshed,
            action: result.refreshed ? "repaired stale checkout marker" : "no stale checkout marker"
          };
          if (result.refreshed) {
            data.from = result.from;
            data.to = result.to;
          }
          return new StructuredResult("recovery", data);
        });
      default:
        throw new SodaError({ sdMessage: `soda: unknown recovery operation "${op}".`, hint: "Use one of: export, import, scan, fix." });
    }
  };
}
export {
  registerRecovery
};
