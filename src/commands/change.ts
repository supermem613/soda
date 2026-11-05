import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { ensureChangelist, mutatePending, readPending } from "../workspace/pending.js";
import { checkpointChangelists } from "../chunks/ownership.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

type ChangeCommandOpts = {
 delete?: boolean;
 blockSubmit?: string;
 allowSubmit?: string;
 message?: string;
};

/**
* sd change [cl] — create, delete, or protect/unprotect a named pending changelist.
*
* Modes:
*   sd change <name>             — create the named CL if absent, else report it exists
*   sd change delete <cl>         — delete the named changelist
*   sd change -b <cl> [-d <reason>] — mark a CL as protected from submit
*   sd change -a <cl>             — clear submit protection from a CL
*
* A pending CL is just a named bucket: the name is its identity. Files enter a
* CL via `sd assign -c <name>`; a description is the commit message and is set
* at submit time (`sd submit -d`), not on the pending CL. The old SD form
* surfaces (`-o` output form, `-i` stdin form) were cut, so pending CLs no
* longer carry an editable description.
*/
export function registerChange(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: ChangeCommandOpts) => {
    return runCommand("change", globals, async (ctx) => {
      const hasProtectionFlag = cmdOpts.blockSubmit !== undefined || cmdOpts.allowSubmit !== undefined;
      if (hasProtectionFlag && cmdOpts.delete) {
        throw new SodaError({ sdMessage: "Use either change delete <cl> or a protection flag, not both." });
      }

      if (cmdOpts.blockSubmit !== undefined) {
        return setSubmitProtection(ctx.workspaceDir, ctx.wtName, cmdOpts.blockSubmit, cmdOpts.message);
      }

      if (cmdOpts.allowSubmit !== undefined) {
        return clearSubmitProtection(ctx.workspaceDir, ctx.wtName, cmdOpts.allowSubmit);
      }

      // `change delete <cl>` deletes the named changelist.
      if (cmdOpts.delete) {
        if (cl === undefined) {
          throw new SodaError({ sdMessage: "Usage: change delete <cl>" });
        }
        return deleteChange(ctx.workspaceDir, ctx.wtName, cl);
      }

      // Bareword `sd change <name>`: create the named CL if absent, else
      // report it. This is the agentic primitive for "make a step bucket".
      // Idempotent so an agent can call it at the start of every step
      // regardless of whether the CL already exists.
      if (cl !== undefined) {
        return createNamedChange(ctx.workspaceDir, ctx.wtName, cl);
      }

      // No CL name and no flags: there is nothing to do.
      throw new SodaError({
        sdMessage: "soda: 'sd change' requires a changelist name or the delete subcommand.",
      });
    });
  };
}

async function createNamedChange(workspaceDir: string, wtName: string, cl: string): Promise<ResultSet> {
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
      { tag: "action", value: action },
    ],
    exists ? `${label} already exists.` : `${label} created.`,
  );
  return rs;
}

async function setSubmitProtection(workspaceDir: string, wtName: string, cl: string, reason?: string): Promise<ResultSet> {
  await mutatePending(workspaceDir, wtName, (state) => {
    const target = state.changelists[cl];
    if (!target) {
      throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
    }
    const nextBlocks = (target.blocks ?? []).filter((block) => block.op !== "submit");
    nextBlocks.push({ op: "submit", reason: reason ?? null });
    target.blocks = nextBlocks;
    target.updatedAt = new Date().toISOString();
  });
  const rs = new ResultSet("change");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: "block-submit" },
    ],
    `Submit protection enabled for Change ${cl}.`,
  );
  return rs;
}

async function clearSubmitProtection(workspaceDir: string, wtName: string, cl: string): Promise<ResultSet> {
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
    target.updatedAt = new Date().toISOString();
  });
  const rs = new ResultSet("change");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: "allow-submit" },
    ],
    `Submit protection disabled for Change ${cl}.`,
  );
  return rs;
}

async function deleteChange(workspaceDir: string, wtName: string, cl: string): Promise<ResultSet> {
  if (cl === DEFAULT_CL) {
    throw new SodaError({ sdMessage: "Default change can't be deleted." });
  }
  await mutatePending(workspaceDir, wtName, (state) => {
    const target = state.changelists[cl];
    if (!target) {
      throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
    }
    if (target.files && target.files.length > 0) {
      const n = target.files.length;
      throw new SodaError({
        sdMessage: `Change ${cl} has ${n} opened file(s) associated with it and can't be deleted.`,
        hint: `Run 'sd revert -c ${cl} ...' to release the files first.`,
      });
    }
    if (Object.values(state.ownership ?? {}).some((checkpoint) => checkpointChangelists(checkpoint).has(cl))) {
      throw new SodaError({
        code: "OWNERSHIP_UNRESOLVED",
        sdMessage: `Change ${cl} still has ownership claims and can't be deleted.`,
        hint: "Resolve or explicitly reassign its file ownership first.",
      });
    }
    delete state.changelists[cl];
  });
  const rs = new ResultSet("change");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "action", value: "deleted" },
    ],
    `Change ${cl} deleted.`,
  );
  return rs;
}
