import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { readHeadDirect, mainGitDir } from "../git/head.js";
import { readArchive, writeArchive, type DpkEntry } from "../pack/zip.js";
import { runCommand, runMutatingCommand } from "../runtime.js";
import { readGlobalSidequests, mutateGlobalSidequests } from "../workspace/globalSidequests.js";
import { readPending } from "../workspace/pending.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";
import { ownershipStateEvidenceEntries, validateImportedOwnershipEvidence } from "../chunks/evidence.js";
import { assertSafeArchivePath } from "../pack/stateSubset.js";
import type { StateSubsetContext } from "../pack/stateSubset.js";

export { writeVerifiedStateSubset } from "../pack/stateSubset.js";

interface ExportStateOptions {
  output?: string;
}

interface ImportStateOptions {
  from?: string;
}

const MANIFEST = "manifest.json";
const SIDEQUESTS = "sidequests.json";
const WORKSPACE_PREFIX = "workspace/";
const WORKTREE_PREFIX = "worktree/";

export function registerExportState(globals: SdGlobalOpts) {
  return async (opts: ExportStateOptions) => {
    return runCommand("export-state", globals, async (ctx) => {
      return exportState(ctx, opts.output, "export-state");
    });
  };
}

export function registerImportState(globals: SdGlobalOpts) {
  return async (opts: ImportStateOptions) => {
    return runMutatingCommand("import-state", globals, "importing soda state", async (ctx) => {
      return importState(ctx, opts.from, "import-state");
    });
  };
}

type StateContext = StateSubsetContext & {
  homeDir: string;
  globals?: Pick<SdGlobalOpts, "workingDir">;
};

export async function exportState(ctx: StateContext, output: string | undefined, command: string): Promise<StructuredResult> {
  if (!output) {
    throw new SodaError({ sdMessage: `soda: ${command} requires -o <file>.` });
  }
  const out = resolveFilesystemArtifactPath(invocationWorkingDir(ctx.globals ?? {}), output);
  const head = readHeadDirect(ctx.repoRoot);
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = scopedSidequests(ctx.homeDir, mainRepoRoot);
  const worktreeEntries = pendingWorktreeFiles(ctx.workspaceDir, ctx.wtName);
  const workspacePaths = workspaceFiles(ctx.workspaceDir);
  const pendingSnapshots = new Map<string, Buffer>();
  for (const rel of workspacePaths) {
    if (/^worktrees\/[^/]+\/(?:pending|carry-journal)\.json$/.test(rel)) {
      pendingSnapshots.set(rel, fs.readFileSync(path.join(ctx.workspaceDir, rel)));
    }
  }
  const evidence = await ownershipStateEvidenceEntries(ctx.workspaceDir, [...pendingSnapshots.values()]);
  const workspaceEntriesByName = new Map<string, DpkEntry>(workspacePaths.map((rel): [string, DpkEntry] => {
    const name = `${WORKSPACE_PREFIX}${rel}`;
    const data = pendingSnapshots.get(rel);
    return [name, data === undefined ? { name, sourcePath: path.join(ctx.workspaceDir, rel) } : { name, data }];
  }));
  for (const [name, data] of evidence) {
    workspaceEntriesByName.set(name, { name, data });
  }
  const workspaceEntries = [...workspaceEntriesByName.values()];
  const manifest = {
    kind: "soda-state-export",
    version: 1,
    exportedAt: new Date().toISOString(),
    repoRoot: mainRepoRoot,
    worktree: ctx.wtName,
    head: head.sha,
    ref: head.ref,
    workspaceFiles: workspaceEntries.length,
    worktreeFiles: worktreeEntries.length,
    sidequests: Object.keys(sidequests.sidequests).length,
  };
  await writeArchive(out, [
    { name: MANIFEST, data: Buffer.from(JSON.stringify(manifest, null, 2) + "\n", "utf8") },
    { name: SIDEQUESTS, data: Buffer.from(JSON.stringify(sidequests, null, 2) + "\n", "utf8") },
    ...workspaceEntries,
    ...worktreeEntries,
  ]);
  return new StructuredResult(command, { file: out, workspaceFiles: workspaceEntries.length, sidequests: manifest.sidequests });
}

export async function importState(ctx: StateContext, from: string | undefined, command: string): Promise<StructuredResult> {
  if (!from) {
    throw new SodaError({ sdMessage: `soda: ${command} requires -i <file>.` });
  }
  const archive = await readArchive(resolveFilesystemArtifactPath(invocationWorkingDir(ctx.globals ?? {}), from));
  if (!archive.has(MANIFEST)) {
    throw new SodaError({ sdMessage: `soda: ${command} archive is missing manifest.json.` });
  }
  const pendingSnapshots: Buffer[] = [];
  for (const [entry, data] of archive) {
    if (entry.startsWith(WORKSPACE_PREFIX)) {
      const rel = entry.slice(WORKSPACE_PREFIX.length);
      assertSafeArchivePath(rel);
      if (/^worktrees\/[^/]+\/(?:pending|carry-journal)\.json$/.test(rel)) {
        pendingSnapshots.push(data);
      }
    } else if (entry.startsWith(WORKTREE_PREFIX)) {
      assertSafeArchivePath(entry.slice(WORKTREE_PREFIX.length));
    }
  }
  await validateImportedOwnershipEvidence(archive, pendingSnapshots);
  let workspaceFiles = 0;
  for (const [entry, data] of archive) {
    if (!entry.startsWith(WORKSPACE_PREFIX)) {
      continue;
    }
    const rel = entry.slice(WORKSPACE_PREFIX.length);
    assertSafeArchivePath(rel);
    const dest = path.join(ctx.workspaceDir, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, data);
    workspaceFiles += 1;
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
    const parsed = /* SAFETY: asserted as ReturnType<typeof readGlobalSidequests>. */ JSON.parse(sidequests.toString("utf8")) as ReturnType<typeof readGlobalSidequests>;
    await mutateGlobalSidequests(ctx.homeDir, (registry) => {
      for (const [name, entry] of Object.entries(parsed.sidequests ?? {})) {
        registry.sidequests[name] = { ...entry, repoRoot: mainRepoRoot };
        sidequestCount += 1;
      }
    });
  }
  return new StructuredResult(command, { workspaceFiles, worktreeFiles, sidequests: sidequestCount });
}

function pendingWorktreeFiles(workspaceDir: string, wtName: string): DpkEntry[] {
  const entries: DpkEntry[] = [];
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

function workspaceFiles(workspaceDir: string): string[] {
  const out: string[] = [];
  const walk = (dir: string, prefix: string): void => {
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

function scopedSidequests(homeDir: string, repoRoot: string): ReturnType<typeof readGlobalSidequests> {
  const registry = readGlobalSidequests(homeDir);
  const sidequests = Object.fromEntries(
    Object.entries(registry.sidequests).filter(([, entry]) => path.resolve(entry.repoRoot) === path.resolve(repoRoot)),
  );
  return { version: registry.version, sidequests };
}

