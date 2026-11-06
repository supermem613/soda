import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  deleteShelf,
  readShelf
} from "./chunk-YECF7FQW.js";
import {
  listShelfEntries,
  removeManifestEntry
} from "./chunk-SKXBSMAV.js";
import {
  resolveShelfOperand
} from "./chunk-UI4THKP5.js";
import "./chunk-WS73DXWQ.js";
import "./chunk-QCC7B5UR.js";
import {
  readConflicts,
  writeConflictsDirect
} from "./chunk-M3UCV6DB.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  depotToWorkspace,
  runMutatingCommand,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  ensureChangelist,
  isValidPendingClName,
  lookupBlobAt,
  mergeTips,
  mutatePending,
  readHeadWorktreeForm,
  worktreeForm
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  invalidPendingClName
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

// src/commands/shelfRestore.ts
import path from "node:path";
function registerShelfRestore(globals) {
  return async (id, cmdOpts) => {
    const dryRun = cmdOpts.dryRun === true;
    const force = cmdOpts.f === true;
    const keep = cmdOpts.keep === true;
    const body = async (ctx) => {
      if (cmdOpts.explain !== void 0 && !dryRun) {
        throw new SodaError({ sdMessage: "soda: -d <text> requires -n." });
      }
      const resolved = resolveShelfOperand(id, listShelfEntries(ctx.workspaceDir), {
        commandHint: "sd shelf restore"
      });
      const src = resolved.id;
      const dst = cmdOpts.c ?? DEFAULT_CL;
      if (!isValidPendingClName(dst)) {
        throw invalidPendingClName(dst);
      }
      const shelf = await readShelf(ctx.workspaceDir, src);
      if (!shelf) {
        throw new SodaError({ sdMessage: `soda: no shelf ${src}.` });
      }
      const head = readHeadDirect(ctx.repoRoot);
      const existingConflicts = readConflicts(ctx.workspaceDir, ctx.wtName);
      const steps = [];
      const conflicts = [];
      const plannedAt = (/* @__PURE__ */ new Date()).toISOString();
      for (const f of shelf.files) {
        if (f.action !== "delete" && f.content === null) {
          throw new SodaError({
            sdMessage: `soda: shelf ${src} is missing changed payload for ${depotToRepoRel(f.depotPath)}.`,
            hint: `Replace shelf ${src} with a complete archive, then retry. 'sd shelf show ${src}' lists its records.`
          });
        }
        const abs = depotToWorkspace(f.depotPath, ctx.repoRoot);
        const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
        const current = fs.existsSync(abs) ? fs.readFileSync(abs) : null;
        const theirs = readHeadWorktreeForm(ctx.repoRoot, rel);
        const ours = f.action === "delete" ? null : f.content;
        const isPristine = current === null ? theirs === null : theirs !== null && current.equals(theirs);
        const isShelved = current !== null && ours !== null && current.equals(ours);
        if (current !== null && !isPristine && !isShelved) {
          throw new SodaError({
            sdMessage: `soda: workspace file ${f.depotPath} differs from shelf and has local edits; refusing to overwrite.`,
            hint: "Move the local file aside or revert it, then re-run shelf restore."
          });
        }
        const base = f.orig === null ? null : worktreeForm(ctx.repoRoot, rel, { bytes: f.orig });
        let outcome;
        if (force) {
          outcome = ours === null ? { kind: "clean-delete" } : { kind: "clean-write", bytes: ours };
        } else if (theirs === null && ours !== null && f.action === "edit") {
          outcome = { kind: "clean-write", bytes: ours };
        } else {
          outcome = mergeTips(ctx.repoRoot, {
            base,
            ours,
            theirs
          });
        }
        const headBlob = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
        const action = f.action === "edit" && headBlob === null ? "add" : f.action;
        const haveRev = action === "add" ? "0" : headBlob ?? "0";
        steps.push({ f, abs, rel, outcome, action, haveRev });
        if (outcome.kind === "conflict") {
          conflicts.push({
            path: rel,
            cls: [dst],
            base: encodeSide(base),
            ours: encodeSide(ours),
            theirs: encodeSide(theirs),
            materialized: outcome.markerBytes.toString("base64"),
            viewFlushed: false,
            createdAt: plannedAt,
            origin: "carry"
          });
        }
      }
      if (dryRun) {
        return new StructuredResult("shelf restore", [
          {
            dryRun: true,
            explain: cmdOpts.explain !== void 0,
            force,
            id: src,
            cl: dst,
            inferred: resolved.inferred,
            fileCount: steps.length,
            paths: steps.map((s) => depotToRepoRel(s.f.depotPath)),
            plan: steps.map((s) => ({
              path: depotToRepoRel(s.f.depotPath),
              action: s.action,
              outcome: s.outcome.kind,
              reason: cmdOpts.explain !== void 0 ? `planned ${s.outcome.kind} ${depotToRepoRel(s.f.depotPath)} into ${dst}${force ? " (-f whole-file)" : ""}` : void 0
            })),
            conflictCount: conflicts.length,
            reason: steps.length === 0 ? "no files would be restored" : void 0
          }
        ]);
      }
      for (const { abs, outcome } of steps) {
        if (outcome.kind === "clean-write") {
          fs.mkdirSync(path.dirname(abs), { recursive: true });
          fs.writeFileSync(abs, outcome.bytes);
        } else if (outcome.kind === "clean-delete") {
          fs.rmSync(abs, { force: true });
        }
      }
      if (conflicts.length > 0) {
        const carriedConflicts = [...existingConflicts.conflicts, ...conflicts];
        writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
          version: existingConflicts.version,
          conflicts: carriedConflicts
        });
        for (const { abs, outcome } of steps) {
          if (outcome.kind === "conflict") {
            fs.mkdirSync(path.dirname(abs), { recursive: true });
            fs.writeFileSync(abs, outcome.markerBytes);
          }
        }
        writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
          version: existingConflicts.version,
          conflicts: [
            ...existingConflicts.conflicts,
            ...conflicts.map((conflict) => ({ ...conflict, viewFlushed: true }))
          ]
        });
      }
      const rs = new ResultSet("shelf restore");
      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
        ensureChangelist(state, dst);
        applyShelfBlockMetadata(state.changelists[dst], shelf.provenance);
        const now = (/* @__PURE__ */ new Date()).toISOString();
        for (const { f, abs, action, haveRev } of steps) {
          state.changelists[dst].files.push({
            workspacePath: abs,
            depotPath: f.depotPath,
            action,
            type: f.type,
            haveRev,
            openedAt: now
          });
          state.changelists[dst].updatedAt = now;
          rs.addRecord(
            [
              { tag: "path", value: depotToRepoRel(f.depotPath) },
              { tag: "action", value: action },
              { tag: "cl", value: dst },
              { tag: "id", value: src },
              { tag: "inferred", value: resolved.inferred }
            ],
            `${f.depotPath} - restored from shelf into change ${dst}`
          );
        }
      });
      if (!keep) {
        await deleteShelf(ctx.workspaceDir, src);
        removeManifestEntry(ctx.workspaceDir, src);
      }
      return rs;
    };
    if (dryRun) {
      return runReadCommand("shelf", globals, body);
    }
    return runMutatingCommand("shelf", globals, "restoring shelf", body);
  };
}
function encodeSide(bytes) {
  return bytes === null ? null : bytes.toString("base64");
}
function applyShelfBlockMetadata(changelist, provenance) {
  if (!provenance?.BlockedOperations?.split(",").map((operation) => operation.trim()).includes("submit")) {
    return;
  }
  const blocks = (changelist.blocks ?? []).filter((block) => block.op !== "submit");
  const submitBlock = { op: "submit" };
  if (provenance.BlockSubmitReason) {
    submitBlock.reason = provenance.BlockSubmitReason;
  }
  blocks.push(submitBlock);
  changelist.blocks = blocks;
}
export {
  registerShelfRestore
};
