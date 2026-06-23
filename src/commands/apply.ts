import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runMutatingCommand, toDepotPath } from "../runtime.js";
import { fileAlreadyOpened, invalidPendingClName, SodaError } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending, readPending } from "../workspace/pending.js";
import { git, gitBuf } from "../git/plumbing.js";
import { nextCl } from "../workspace/counter.js";
import { depotToWorkspace, DEPOT_PREFIX } from "../domain/depotPath.js";
import { readArchive } from "../pack/zip.js";
import { decodeManifest, facetNames, facetStem, ocdPresent, type PackRecord } from "../pack/manifest.js";
import { isValidPendingClName, type OpenAction, type OpenedFile, type SdGlobalOpts } from "../domain/types.js";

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
  return async (file: string | undefined, cmdOpts: { f?: boolean; c?: string }) => {
    return runMutatingCommand("apply", globals, "applying a pack", async (ctx) => {
      if (!file) {
        throw new SodaError({ sdMessage: "Usage: apply <file.dpk> [-f] [-c <cl>]" });
      }
      const absPath = path.resolve(process.cwd(), file);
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
      let mintedNew: boolean;
      if (targetCl) {
        validateTargetCl(targetCl);
        cl = targetCl;
        mintedNew = false;
      } else {
        cl = await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix);
        mintedNew = true;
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
            fs.mkdirSync(path.dirname(step.absPath), { recursive: true });
            fs.writeFileSync(step.absPath, step.contentBytes!);
          }
        }
      } catch (err) {
        rollback(backups);
        throw err instanceof SodaError ? err : new SodaError({
          sdMessage: `soda: apply failed mid-flight, rolled back: ${(err as Error).message}`,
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

      const rs = new ResultSet("apply");
      const verb = mintedNew ? "created" : "updated";
      const lines: string[] = [`Change ${cl} ${verb} with ${plan.length} open file(s).`];
      for (const step of plan) {
        const rev = step.action === "add" ? "0" : "head";
        lines.push(`${step.depot}#${rev} - opened for ${step.action}`);
      }
      rs.addRecord(
        [
          { tag: "cl", value: cl },
          { tag: "fileCount", value: plan.length },
          ...plan.map((s) => ({ tag: "path" as const, value: depotToRepoRel(s.depot) })),
        ],
        lines.join("\n"),
      );
      return rs;
    });
  };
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

    const stagedCheck = git(["diff", "--cached", "--quiet", "HEAD", "--", path.relative(repoRoot, absPath).split(path.sep).join("/")], { cwd: repoRoot });
    if (stagedCheck.status === 1) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - has staged changes in the git index.`,
        hint: `git reset HEAD ${path.relative(repoRoot, absPath)} first.`,
      });
    }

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
function presenceFromEntries(r: PackRecord, entries: Map<string, Buffer>): { orig: boolean; changed: boolean; diff: boolean } {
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
    throw new SodaError({ sdMessage: `soda: cannot read pending state: ${(err as Error).message}` });
  }
}

function readHeadBuf(absPath: string, repoRoot: string): Buffer | null {
  const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
  const r = gitBuf(["show", `HEAD:${rel}`], { cwd: repoRoot });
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
