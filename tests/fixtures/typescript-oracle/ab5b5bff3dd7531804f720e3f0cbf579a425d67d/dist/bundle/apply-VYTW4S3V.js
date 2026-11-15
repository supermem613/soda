import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  decodeManifest,
  facetNames,
  facetStem,
  ocdPresent
} from "./chunk-WS73DXWQ.js";
import {
  readArchive
} from "./chunk-QCC7B5UR.js";
import {
  nextCl
} from "./chunk-PGKDNGCN.js";
import {
  assertNoStagedIndexChange
} from "./chunk-B5K2X74M.js";
import {
  DEPOT_PREFIX,
  depotToRepoRel,
  depotToWorkspace,
  runMutatingCommand,
  runReadCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  ensureChangelist,
  findOpenedFile,
  isValidPendingClName,
  mutatePending,
  pal,
  readPending,
  toRepoRel,
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  counterPath
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  fileAlreadyOpened,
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

// src/commands/apply.ts
import path from "node:path";
function registerApply(globals) {
  return async (file, cmdOpts) => {
    const dryRun = cmdOpts.dryRun === true;
    const applyBody = async (ctx) => {
      if (cmdOpts.explain !== void 0 && cmdOpts.dryRun !== true) {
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
          sdMessage: `soda: ${absPath} contains integration adjunct records; branch/integrate is not supported.`
        });
      }
      const plan = preflightAll(decoded.records, entries, ctx.workspaceDir, ctx.wtName, ctx.repoRoot, cmdOpts.f === true);
      const targetCl = cmdOpts.c;
      let cl;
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
            explain: cmdOpts.explain !== void 0,
            cl,
            changelist: cl,
            fileCount: plan.length,
            paths: plan.map((s) => depotToRepoRel(s.depot)),
            plan: plan.map((step) => ({
              path: depotToRepoRel(step.depot),
              action: step.action,
              type: step.type,
              reason: cmdOpts.explain !== void 0 ? `planned ${step.action} ${depotToRepoRel(step.depot)} into ${cl}` : void 0
            })),
            reason: plan.length === 0 ? "no files would be applied" : void 0,
            provenance: decoded.meta.provenance ?? {}
          }
        ]);
      }
      const backups = /* @__PURE__ */ new Map();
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
            writeWorktreeFiltered(ctx.repoRoot, toRepoRel(ctx.repoRoot, step.absPath), { bytes: step.contentBytes });
          }
        }
      } catch (err) {
        rollback(backups);
        throw err instanceof SodaError ? err : new SodaError({
          sdMessage: `soda: apply failed mid-flight, rolled back: ${/* SAFETY: asserted as Error. */
          err.message}`
        });
      }
      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
        const alreadyExisted = Object.prototype.hasOwnProperty.call(state.changelists, cl);
        ensureChangelist(state, cl);
        if (!alreadyExisted) {
          const desc = decoded.meta.description.length > 0 ? decoded.meta.description : `Apply of ${path.basename(absPath)}`;
          state.changelists[cl].description = desc;
        }
        const now = (/* @__PURE__ */ new Date()).toISOString();
        for (const step of plan) {
          const opened = {
            workspacePath: step.absPath,
            depotPath: step.depot,
            action: step.action,
            type: step.type,
            haveRev: step.action === "add" ? "0" : "head",
            openedAt: now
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
          provenance: decoded.meta.provenance ?? {}
        }
      ]);
    };
    if (dryRun) {
      return runReadCommand("apply", globals, applyBody);
    }
    return runMutatingCommand("apply", globals, "applying a pack", applyBody);
  };
}
function previewNextCl(workspaceDir, clonePrefix) {
  const counterFile = counterPath(workspaceDir);
  let seq = 1;
  try {
    const raw = fs.readFileSync(counterFile, "utf8").trim();
    const n = parseInt(raw, 10);
    if (Number.isFinite(n) && n >= 1) {
      seq = n;
    }
  } catch {
  }
  return `${clonePrefix}.${seq}`;
}
function validateTargetCl(cl) {
  if (cl.length === 0) {
    throw new SodaError({ sdMessage: "soda: -c requires a changelist name." });
  }
  if (!isValidPendingClName(cl)) {
    throw invalidPendingClName(cl);
  }
}
function preflightAll(records, entries, workspaceDir, wtName, repoRoot, force) {
  const pending = readPendingSafe(workspaceDir, wtName);
  const plan = [];
  for (const r of records) {
    if (r.action === "branch" || r.action === "integrate") {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - action "${r.action}" is not supported.`
      });
    }
    if (r.type === "apple" || r.type === "symlink") {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - file type "${r.type}" is not supported.`
      });
    }
    if (!r.depotSpec.startsWith(DEPOT_PREFIX)) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - depot prefix not supported; soda maps only ${DEPOT_PREFIX}<path>.`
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
          sdMessage: `${r.depotSpec} - record requires diff-based reconstruction; soda does not implement this. Use SDPack to apply.`
        });
      }
    }
    const stem = facetStem(r.seqno, r.depotSpec, r.baseRev);
    const names = facetNames(stem);
    if (r.action === "add") {
      if (fs.existsSync(absPath)) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - add target already exists in working tree.`
        });
      }
      const data = entries.get(names.changed);
      if (!data) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - changed facet "${names.changed}" missing from archive.`
        });
      }
      plan.push({ depot: r.depotSpec, absPath, action: "add", type: r.type, contentBytes: data });
      continue;
    }
    if (r.action === "delete") {
      if (!fs.existsSync(absPath)) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - delete target does not exist in working tree.`
        });
      }
      plan.push({ depot: r.depotSpec, absPath, action: "delete", type: r.type, contentBytes: null });
      continue;
    }
    if (!fs.existsSync(absPath)) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - edit target does not exist in working tree.`
      });
    }
    if (presence.orig && !force) {
      const origData = entries.get(names.orig);
      if (!origData) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - orig facet "${names.orig}" missing from archive.`
        });
      }
      const headBuf = readHeadBuf(absPath, repoRoot);
      if (headBuf === null || !buffersEqual(headBuf, origData)) {
        throw new SodaError({
          sdMessage: `${r.depotSpec} - base revision mismatch (have HEAD, pack expects pre-image bytes).`,
          hint: "Re-run with -f to overwrite with pack's changed content."
        });
      }
    }
    const changedData = entries.get(names.changed);
    if (!changedData) {
      throw new SodaError({
        sdMessage: `${r.depotSpec} - changed facet "${names.changed}" missing from archive.`
      });
    }
    plan.push({ depot: r.depotSpec, absPath, action: "edit", type: r.type, contentBytes: changedData });
  }
  return plan;
}
function presenceFromEntries(r, entries) {
  const stem = facetStem(r.seqno, r.depotSpec, r.baseRev);
  const names = facetNames(stem);
  return {
    orig: entries.has(names.orig),
    changed: entries.has(names.changed),
    diff: entries.has(names.diff)
  };
}
function rollback(backups) {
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
    }
  }
}
function readPendingSafe(workspaceDir, wtName) {
  try {
    return readPending(workspaceDir, wtName);
  } catch (err) {
    throw new SodaError({ sdMessage: `soda: cannot read pending state: ${/* SAFETY: asserted as Error. */
    err.message}` });
  }
}
function readHeadBuf(absPath, repoRoot) {
  const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
  const r = pal.objects.showBlob(`HEAD:${rel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}
function buffersEqual(a, b) {
  if (a.length !== b.length) {
    return false;
  }
  return Buffer.compare(a, b) === 0;
}
export {
  registerApply,
  toDepotPath
};
