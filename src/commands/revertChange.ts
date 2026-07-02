import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, toDepotPath } from "../runtime.js";
import { SodaError } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending, readPending } from "../workspace/pending.js";
import { pal } from "../git/pal.js";
import { lookupBlobAt, resolveCommit } from "../git/plumbing.js";
import { nextCl } from "../workspace/counter.js";
import { detectFileType } from "../domain/fileType.js";
import type { OpenAction } from "../domain/types.js";
import type { SdContext } from "../context.js";

interface DiffEntry {
  status: "A" | "M" | "D";
  path: string;
}

interface InverseAction {
  rel: string;
  workspacePath: string;
  depotPath: string;
  inverse: Extract<OpenAction, "edit" | "add" | "delete">;
  newContent: Buffer | null;
  currentBlob: string | null;
}

export async function revertSubmittedChange(
  ctx: SdContext,
  change: string,
  cmdOpts: { f?: boolean },
  verb: "undo" | "revert" = "undo",
): Promise<StructuredResult> {
  if (!change) {
    throw new SodaError({
      sdMessage: `Usage: sd ${verb} <change> [-f]`,
      hint: verb === "undo" ? "Pass the changelist number to undo." : "Pass the submitted change or commit to revert.",
    });
  }

  const pendingForArg = readPending(ctx.workspaceDir, ctx.wtName);
  if (pendingForArg.changelists[change]) {
    throw new SodaError({
      sdMessage: `soda: change ${change} is pending, not submitted.`,
      hint: `Use 'sd revert -c ${change}' to discard pending changes.`,
    });
  }

  const sha = resolveCommit(change, ctx.repoRoot);
  if (!sha) {
    throw new SodaError({ sdMessage: `Change ${change} unknown.` });
  }

  const typeCheck = pal.commit.catFileType(sha, ctx.repoRoot);
  if (typeCheck.status !== 0 || typeCheck.stdout.trim() !== "commit") {
    throw new SodaError({
      sdMessage: `soda: change ${change} points at missing or non-commit object ${sha}.`,
      hint: "Repo history may have been rewritten or pruned.",
    });
  }

  const parents = pal.commit.revListParents(sha, ctx.repoRoot);
  if (parents.status !== 0) {
    throw new Error(`rev-list --parents failed: ${parents.stderr}`);
  }
  const parentShas = parents.stdout.trim().split(/\s+/).slice(1);
  if (parentShas.length === 0) {
    throw new SodaError({ sdMessage: `soda: cannot ${verb} initial commit ${change} (no parent).` });
  }
  if (parentShas.length > 1) {
    throw new SodaError({
      sdMessage: `soda: cannot ${verb} merge commit ${change} (has ${parentShas.length} parents).`,
    });
  }
  const parent = parentShas[0];

  const diff = pal.diff.nameStatusZ(`${parent}..${sha}`, ctx.repoRoot);
  if (diff.status !== 0) {
    throw new Error(`git diff failed: ${diff.stderr}`);
  }
  const entries = parseDiffNameStatusZ(diff.stdout);
  if (entries.length === 0) {
    throw new SodaError({ sdMessage: `soda: change ${change} has no files to ${verb}.` });
  }

  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const headSha = pal.history.revParse("HEAD", ctx.repoRoot);

  const inverses: InverseAction[] = [];
  for (const e of entries) {
    const rel = e.path;
    const abs = path.resolve(ctx.repoRoot, rel);
    const depot = toDepotPath(abs, ctx);

    const existing = findOpenedFile(pending, abs);
    if (existing) {
      throw new SodaError({
        sdMessage: `${depot} - already opened for ${existing.file.action} in change ${existing.cl}.`,
        hint: `'sd revert ${rel}' first, then retry sd ${verb}.`,
      });
    }

    const targetBlob = lookupBlobAt(sha, rel, ctx.repoRoot);
    const parentBlob = lookupBlobAt(parent, rel, ctx.repoRoot);
    const headBlob = headSha ? lookupBlobAt(headSha, rel, ctx.repoRoot) : null;

    const stagedDiff = pal.diff.cachedQuiet(rel, ctx.repoRoot);
    if (stagedDiff.status === 1) {
      throw new SodaError({
        sdMessage: `${depot} - has staged changes in the git index.`,
        hint: `'git reset HEAD ${rel}' first.`,
      });
    }

    if (!cmdOpts.f && headBlob !== targetBlob) {
      throw new SodaError({
        sdMessage: `${depot} - has been modified since change ${change}.`,
        hint: `Use 'sd ${verb} -f' to overwrite later changes with the pre-${change} contents.`,
      });
    }

    if (e.status === "A") {
      inverses.push({
        rel,
        workspacePath: abs,
        depotPath: depot,
        inverse: "delete",
        newContent: null,
        currentBlob: headBlob,
      });
      continue;
    }

    if (e.status === "D") {
      if (!parentBlob) {
        throw new Error(`internal: parent blob missing for D entry ${rel}`);
      }
      if (fs.existsSync(abs)) {
        throw new SodaError({
          sdMessage: `${depot} - path already exists in working tree; would overwrite untracked file.`,
          hint: `Remove '${rel}' first or move it aside.`,
        });
      }
      const cat = pal.objects.showBlob(`${parent}:${rel}`, ctx.repoRoot);
      if (cat.status !== 0) {
        throw new Error(`cat-file ${parent}:${rel}: ${cat.stderr}`);
      }
      inverses.push({
        rel,
        workspacePath: abs,
        depotPath: depot,
        inverse: "add",
        newContent: cat.stdout,
        currentBlob: null,
      });
      continue;
    }

    if (!parentBlob) {
      throw new Error(`internal: parent blob missing for M entry ${rel}`);
    }
    const catM = pal.objects.showBlob(`${parent}:${rel}`, ctx.repoRoot);
    if (catM.status !== 0) {
      throw new Error(`cat-file ${parent}:${rel}: ${catM.stderr}`);
    }
    inverses.push({
      rel,
      workspacePath: abs,
      depotPath: depot,
      inverse: "edit",
      newContent: catM.stdout,
      currentBlob: headBlob,
    });
  }

  const newCl = await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix);

  interface Backup {
    abs: string;
    existed: boolean;
    bytes?: Buffer;
  }
  const backups: Backup[] = [];
  try {
    for (const inv of inverses) {
      const existed = fs.existsSync(inv.workspacePath);
      const bytes = existed ? fs.readFileSync(inv.workspacePath) : undefined;
      backups.push({ abs: inv.workspacePath, existed, bytes });
      if (inv.inverse === "delete") {
        if (existed) {
          fs.rmSync(inv.workspacePath, { force: true });
        }
      } else {
        fs.mkdirSync(path.dirname(inv.workspacePath), { recursive: true });
        fs.writeFileSync(inv.workspacePath, inv.newContent ?? Buffer.alloc(0));
      }
    }
  } catch (err) {
    for (const b of backups) {
      try {
        if (b.existed && b.bytes !== undefined) {
          fs.writeFileSync(b.abs, b.bytes);
        } else if (!b.existed && fs.existsSync(b.abs)) {
          fs.rmSync(b.abs, { force: true });
        }
      } catch {
        // Best-effort rollback. Surface the original error regardless.
      }
    }
    throw new SodaError({
      sdMessage: `soda: ${verb} failed mid-apply: ${(err as Error).message}. Working tree rolled back.`,
    });
  }

  const now = new Date().toISOString();
  const description = `${verb === "undo" ? "Undo" : "Revert"} of change ${sha}.`;
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ch = ensureChangelist(state, newCl);
    ch.description = description;
    for (const inv of inverses) {
      ch.files.push({
        workspacePath: inv.workspacePath,
        depotPath: inv.depotPath,
        action: inv.inverse,
        type: detectFileType(inv.workspacePath),
        haveRev: inv.currentBlob ?? "0",
        openedAt: now,
      });
    }
    ch.updatedAt = now;
  });

  return new StructuredResult(verb, [
    {
      cl: newCl,
      ...(verb === "undo" ? { undoOf: sha } : { revertOf: sha }),
      paths: inverses.map((inv) => depotToRepoRel(inv.depotPath)),
    },
  ]);
}

function parseDiffNameStatusZ(out: string): DiffEntry[] {
  const entries: DiffEntry[] = [];
  const parts = out.split("\0");
  for (let i = 0; i < parts.length - 1; ) {
    const status = parts[i];
    if (!status) {
      i += 1;
      continue;
    }
    const path = parts[i + 1];
    if (path && (status === "A" || status === "D" || status === "M")) {
      entries.push({ status, path });
    }
    i += 2;
  }
  return entries;
}
