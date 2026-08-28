import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, runMutatingCommand, runReadCommand, toDepotPath } from "../runtime.js";
import { fileAlreadyOpened, invalidPendingClName, SodaError } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending, readPending } from "../workspace/pending.js";
import { pal } from "../git/pal.js";
import { toRepoRel, writeWorktreeFiltered } from "../git/materialize.js";
import { nextCl } from "../workspace/counter.js";
import { counterPath } from "../workspace/paths.js";
import { depotToWorkspace, DEPOT_PREFIX } from "../domain/depotPath.js";
import { assertNoStagedIndexChange } from "./stagedIndex.js";
import { readArchive } from "../pack/zip.js";
import { decodeManifest, facetNames, facetStem, ocdPresent, type PackRecord } from "../pack/manifest.js";
import { isValidPendingClName, type OpenAction, type OpenedFile, type SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";

/**
 * sd apply <file.dpk> [-f] — unpack a soda or SDPack archive into a
 * new pending changelist.
 *
 * Supported scope and refusals:
 *  - Reads DPK record-format versions 1, 2, 3, and 6. Refuses other versions.
 *  - Applies records with a `changed` facet (or a delete with no
 *    facets). Refuses records that need normal-diff reconstruction.
 *  - Refuses branch / integrate actions and any pack containing
 *    integration adjunct records.
 *  - Refuses depot prefixes other than `//depot/`.
 *  - Refuses apple / symlink types.
 *
 * Failure handling: preflight all records first. If any refusal
 * fires, exit non-zero and touch nothing on disk and nothing in the
 * workspace. If preflight passes, mint a new pending CL, then write
 * files. A mid-apply failure rolls back the disk changes from in
 * memory backups before surfacing the error; the pending CL entries
 * are removed so the workspace reflects reality.
 */
export function registerApply(globals: SdGlobalOpts) {
  return async (file: string | undefined, cmdOpts: { f?: boolean; c?: string; dryRun?: boolean; explain?: string }) => {
    const dryRun = cmdOpts.dryRun === true;

    const applyBody = async (ctx: SdContext) => {
      if (cmdOpts.explain !== undefined && cmdOpts.dryRun !== true) {
        throw new SodaError({ sdMessage: "soda: -d <text> requires -n." });
      }
      if (!file) {
        throw new SodaError({ sdMessage: "Usage: apply <file.dpk> [-f] [-c <cl>] [-n] [-d <text>]" });
      }
      const absPath = path.resolve(ctx.globals.workingDir ?? process.cwd(), file);
      if (!fs.existsSync(absPath)) {
        throw new SodaError({ sdMessage: `soda: ${absPath} does not exist.` });
      }

      const entries = await readArchive(absPath);
      const manBuf = entries.get("_MANIFEST");
      if (!manBuf) {
        throw new SodaError({ sdMessage: `soda: ${absPath} is missing _MANIFEST entry; not a valid .dpk archive.` });
      }
      const decoded = decodeManifest(manBuf.toString("utf8"));

      if (decoded.integrations.length > 0) {
        throw new SodaError({
          sdMessage: `soda: ${absPath} contains integration adjunct records; branch/integrate is not supported.`,
        });
      }

      // Preflight every record before any disk mutation.
      const plan = preflightAll(decoded.records, entries, ctx.workspaceDir, ctx.wtName, ctx.repoRoot, cmdOpts.f === true);

      // Target CL: explicit -c selects a pending CL (default or
      // numbered, existing or to-be-created). Default behaviour
      // mints a new numbered CL.
      const targetCl = cmdOpts.c;
      let cl: string;
      if (targetCl) {
        validateTargetCl(targetCl);
        cl = targetCl;
      } else if (dryRun) {
        cl = previewNextCl(ctx.workspaceDir, ctx.meta.clonePrefix);
      } else {
        cl = await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix);
      }

      if (dryRun) {
        return new StructuredResult("apply", [
          {
            dryRun: true,
            explain: cmdOpts.explain !== undefined,
            cl,
            changelist: cl,
            fileCount: plan.length,
            paths: plan.map((s) => depotToRepoRel(s.depot)),
            plan: plan.map((step) => ({
              path: depotToRepoRel(step.depot),
              action: step.action,
              type: step.type,
              reason: cmdOpts.explain !== undefined
                ? `planned ${step.action} ${depotToRepoRel(step.depot)} into ${cl}`
                : undefined,
            })),
            reason: plan.length === 0 ? "no files would be applied" : undefined,
            provenance: decoded.meta.provenance ?? {},
          },
        ]);
      }

      const backups = new Map<string, Buffer | null>();
      try {
        for (const step of plan) {
          if (step.action === "delete") {
            backups.set(step.absPath, fs.readFileSync(step.absPath));
            fs.unlinkSync(step.absPath);
          } else {
            if (fs.existsSync(step.absPath)) {
              backups.set(step.absPath, fs.readFileSync(step.absPath));
            } else {
              backups.set(step.absPath, null);
            }
            writeWorktreeFiltered(ctx.repoRoot, toRepoRel(ctx.repoRoot, step.absPath), { bytes: step.contentBytes! });
          }
        }
      } catch (err) {
        rollback(backups);
        throw err instanceof SodaError ? err : new SodaError({
          sdMessage: `soda: apply failed mid-flight, rolled back: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        });
      }

      // Record workspace entries under the target CL. For minted CLs
      // and CLs created on demand we set the description from the
      // pack; for pre-existing CLs we preserve the user's existing
      // description so apply does not overwrite intent.
      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
        const alreadyExisted = Object.prototype.hasOwnProperty.call(state.changelists, cl);
        ensureChangelist(state, cl);
        if (!alreadyExisted) {
          const desc = decoded.meta.description.length > 0
            ? decoded.meta.description
            : `Apply of ${path.basename(absPath)}`;
          state.changelists[cl].description = desc;
        }
        const now = new Date().toISOString();
        for (const step of plan) {
          const opened: OpenedFile = {
            workspacePath: step.absPath,
            depotPath: step.depot,
            action: step.action,
            type: step.type,
            haveRev: step.action === "add" ? "0" : "head",
            openedAt: now,
          };
          state.changelists[cl].files.push(opened);
        }
        state.changelists[cl].updatedAt = now;
      });

      return new StructuredResult("apply", [
        {
          cl,
          fileCount: plan.length,
          paths: plan.map((s) => depotToRepoRel(s.depot)),
          provenance: decoded.meta.provenance ?? {},
        },
      ]);
    };

    if (dryRun) {
      return runReadCommand("apply", globals, applyBody);
    }
    return runMutatingCommand("apply", globals, "applying a pack", applyBody);
  };
}

function previewNextCl(workspaceDir: string, clonePrefix: string): string {
  const counterFile = counterPath(workspaceDir);
  let seq = 1;
  try {
    const raw = fs.readFileSync(counterFile, "utf8").trim();
    const n = parseInt(raw, 10);
    if (Number.isFinite(n) && n >= 1) {
      seq = n;
    }
  } catch {
    // No counter file yet: default to the first minted CL.
  }
  return `${clonePrefix}.${seq}`;
}

interface ApplyStep {
  depot: string;
  absPath: string;
  action: OpenAction;
  type: string;
  contentBytes: Buffer | null;
}

/**
 * `-c <cl>` must name a pending CL: `default`, an auto CL of the shape
 * `<clonePrefix>.<seq>`, or a chosen name like `fix-auth`. A submitted change
 * is identified by its commit sha, which is bare hex with no separator; apply
 * rejects that shape (case-insensitively, since git resolves uppercase hex)
 * so it never targets a submitted change. If the named CL is absent from
 * pending, mutatePending creates it on the fly.
 */
function validateTargetCl(cl: string): void {
  if (cl.length === 0) {
    throw new SodaError({ sdMessage: "soda: -c requires a changelist name." });
  }
  if (!isValidPendingClName(cl)) {
    throw invalidPendingClName(cl);
  }
}

function preflightAll(
  records: PackRecord[],
  entries: Map<string, Buffer>,
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
  force: boolean,
): ApplyStep[] {
  const pending = readPendingSafe(workspaceDir, wtName);
  const plan: ApplyStep[] = [];

  for (const r of records) {
    if (r.action === "branch" || r.action === "integrate") {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - action "${r.action}" is not supported.`,
      });
    }
    if (r.type === "apple" || r.type === "symlink") {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - file type "${r.type}" is not supported.`,
      });
    }
    if (!r.depotSpec.startsWith(DEPOT_PREFIX)) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - depot prefix not supported; soda maps only ${DEPOT_PREFIX}<path>.`,
      });
    }

    const absPath = depotToWorkspace(r.depotSpec, repoRoot);
    const existing = findOpenedFile(pending, absPath);
    if (existing) {
      throw fileAlreadyOpened(depotToRepoRel(r.depotSpec), existing.file.action, existing.cl);
    }

    const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
    assertNoStagedIndexChange(r.depotSpec, rel, repoRoot);

    const presence = r.ocd.length === 3 ? ocdPresent(r.ocd) : presenceFromEntries(r, entries);

    if (r.action === "edit" || r.action === "add") {
      if (!presence.changed) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - record requires diff-based reconstruction; soda does not implement this. Use SDPack to apply.`,
        });
      }
    }

    const stem = facetStem(r.seqno, r.depotSpec, r.baseRev);
    const names = facetNames(stem);

    if (r.action === "add") {
      if (fs.existsSync(absPath)) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - add target already exists in working tree.`,
        });
      }
      const data = entries.get(names.changed);
      if (!data) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - changed facet "${names.changed}" missing from archive.`,
        });
      }
      plan.push({ depot: r.depotSpec, absPath, action: "add", type: r.type, contentBytes: data });
      continue;
    }

    if (r.action === "delete") {
      if (!fs.existsSync(absPath)) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - delete target does not exist in working tree.`,
        });
      }
      plan.push({ depot: r.depotSpec, absPath, action: "delete", type: r.type, contentBytes: null });
      continue;
    }

    // edit
    if (!fs.existsSync(absPath)) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - edit target does not exist in working tree.`,
      });
    }
    if (presence.orig && !force) {
      const origData = entries.get(names.orig);
      if (!origData) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - orig facet "${names.orig}" missing from archive.`,
        });
      }
      const headBuf = readHeadBuf(absPath, repoRoot);
      if (headBuf === null || !buffersEqual(headBuf, origData)) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - base revision mismatch (have HEAD, pack expects pre-image bytes).`,
          hint: "Re-run with -f to overwrite with pack's changed content.",
        });
      }
    }
    const changedData = entries.get(names.changed);
    if (!changedData) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - changed facet "${names.changed}" missing from archive.`,
      });
    }
    plan.push({ depot: r.depotSpec, absPath, action: "edit", type: r.type, contentBytes: changedData });
  }
  return plan;
}

/**
 * For DPK record-format versions 1, 2, and 3 (which lack an OCD field),
 * infer facet presence directly from which entries the archive contains.
 */
type PresenceFromEntriesResultContract = { orig: boolean; changed: boolean; diff: boolean };
function presenceFromEntries(r: PackRecord, entries: Map<string, Buffer>): PresenceFromEntriesResultContract {
  const stem = facetStem(r.seqno, r.depotSpec, r.baseRev);
  const names = facetNames(stem);
  return {
    orig: entries.has(names.orig),
    changed: entries.has(names.changed),
    diff: entries.has(names.diff),
  };
}

function rollback(backups: Map<string, Buffer | null>): void {
  for (const [absPath, content] of backups) {
    try {
      if (content === null) {
        if (fs.existsSync(absPath)) {
          fs.unlinkSync(absPath);
        }
      } else {
        fs.mkdirSync(path.dirname(absPath), { recursive: true });
        fs.writeFileSync(absPath, content);
      }
    } catch {
      // Best effort. The error that triggered rollback is what we'll
      // re-throw; secondary rollback failures are swallowed so the
      // primary cause is visible to the user.
    }
  }
}

function readPendingSafe(workspaceDir: string, wtName: string) {
  try {
    return readPending(workspaceDir, wtName);
  } catch (err) {
    throw new SodaError({ sdMessage: `soda: cannot read pending state: ${(/* SAFETY: asserted as Error. */ err as Error).message}` });
  }
}

function readHeadBuf(absPath: string, repoRoot: string): Buffer | null {
  const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
  const r = pal.objects.showBlob(`HEAD:${rel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}

function buffersEqual(a: Buffer, b: Buffer): boolean {
  if (a.length !== b.length) {
    return false;
  }
  return Buffer.compare(a, b) === 0;
}

// Avoid unused-import lint by re-exporting; tests may want toDepotPath
// for setting up scenarios.
export { toDepotPath };
