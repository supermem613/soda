import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  dropAllAssignmentsForCl,
  ensureChangelist,
  isValidPendingClName,
  mutatePending,
  readPending
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError,
  invalidPendingClName
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/change.ts
function registerChange(globals) {
  return async (cl, cmdOpts) => {
    return runCommand("change", globals, async (ctx) => {
      const hasProtectionFlag = cmdOpts.blockSubmit !== void 0 || cmdOpts.allowSubmit !== void 0;
      if (hasProtectionFlag && cmdOpts.delete) {
        throw new SodaError({ sdMessage: "Use either change delete <cl> or a protection flag, not both." });
      }
      if (cmdOpts.blockSubmit !== void 0) {
        return setSubmitProtection(ctx.workspaceDir, ctx.wtName, cmdOpts.blockSubmit, cmdOpts.message);
      }
      if (cmdOpts.allowSubmit !== void 0) {
        return clearSubmitProtection(ctx.workspaceDir, ctx.wtName, cmdOpts.allowSubmit);
      }
      if (cmdOpts.delete) {
        if (cl === void 0) {
          throw new SodaError({ sdMessage: "Usage: change delete <cl>" });
        }
        return deleteChange(ctx.workspaceDir, ctx.wtName, cl);
      }
      if (cl !== void 0) {
        return createNamedChange(ctx.workspaceDir, ctx.wtName, cl);
      }
      throw new SodaError({
        sdMessage: "soda: 'sd change' requires a changelist name or the delete subcommand."
      });
    });
  };
}
async function createNamedChange(workspaceDir, wtName, cl) {
  if (!isValidPendingClName(cl)) {
    throw invalidPendingClName(cl);
  }
  const pending = readPending(workspaceDir, wtName);
  const exists = !!pending.changelists[cl];
  if (!exists) {
    await mutatePending(workspaceDir, wtName, (state) => {
      ensureChangelist(state, cl);
    });
  }
  const rs = new ResultSet("change");
  const action = exists ? "exists" : "created";
  const label = cl === DEFAULT_CL ? "default change" : `Change ${cl}`;
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: action }
    ],
    exists ? `${label} already exists.` : `${label} created.`
  );
  return rs;
}
async function setSubmitProtection(workspaceDir, wtName, cl, reason) {
  await mutatePending(workspaceDir, wtName, (state) => {
    const target = state.changelists[cl];
    if (!target) {
      throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
    }
    const nextBlocks = (target.blocks ?? []).filter((block) => block.op !== "submit");
    nextBlocks.push({ op: "submit", reason: reason ?? null });
    target.blocks = nextBlocks;
    target.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  const rs = new ResultSet("change");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: "block-submit" }
    ],
    `Submit protection enabled for Change ${cl}.`
  );
  return rs;
}
async function clearSubmitProtection(workspaceDir, wtName, cl) {
  await mutatePending(workspaceDir, wtName, (state) => {
    const target = state.changelists[cl];
    if (!target) {
      throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
    }
    const nextBlocks = (target.blocks ?? []).filter((block) => block.op !== "submit");
    if (nextBlocks.length > 0) {
      target.blocks = nextBlocks;
    } else {
      delete target.blocks;
    }
    target.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  const rs = new ResultSet("change");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: "allow-submit" }
    ],
    `Submit protection disabled for Change ${cl}.`
  );
  return rs;
}
async function deleteChange(workspaceDir, wtName, cl) {
  if (cl === DEFAULT_CL) {
    throw new SodaError({ sdMessage: "Default change can't be deleted." });
  }
  const pending = readPending(workspaceDir, wtName);
  const target = pending.changelists[cl];
  if (!target) {
    throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
  }
  if (target.files && target.files.length > 0) {
    const n = target.files.length;
    throw new SodaError({
      sdMessage: `Change ${cl} has ${n} opened file(s) associated with it and can't be deleted.`,
      hint: `Run 'sd revert -c ${cl} ...' to release the files first.`
    });
  }
  await mutatePending(workspaceDir, wtName, (state) => {
    delete state.changelists[cl];
    dropAllAssignmentsForCl(state.chunkOwnership, cl);
  });
  const rs = new ResultSet("change");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: "deleted" }
    ],
    `Change ${cl} deleted.`
  );
  return rs;
}
export {
  registerChange
};
