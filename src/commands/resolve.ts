import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, repoRelative, runCommand } from "../runtime.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { applyResolution } from "../merge/applyResolution.js";
import { SodaError } from "../errors.js";
import { assertConcreteRepoFileArg } from "./pathPolicy.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd resolve <file> — clear a carried conflict once the file has been
 * reconciled. The current worktree content becomes the resolution and the file
 * stays a normal opened edit. soda refuses to resolve a file that still holds
 * conflict markers, so a half-resolved file is never silently marked done.
 */
export function registerResolve(globals: SdGlobalOpts) {
  return async (file: string, cmdOpts: { accept?: string; chunk?: string; current?: boolean; incoming?: boolean; base?: boolean } = {}) => {
    return runCommand("resolve", globals, async (ctx) => {
      assertConcreteRepoFileArg("resolve", file);
      const repoRel = repoRelative(resolveFileArg(file, ctx), ctx);
      const roleAccept = acceptFromRoleFlags(cmdOpts);
      const accept = cmdOpts.accept ?? roleAccept;

      if (cmdOpts.chunk !== undefined && accept === undefined) {
        throw new SodaError({
          sdMessage: "soda: --chunk requires --accept <ref>.",
          hint: "Run 'sd conflicts --chunks' for chunk ids and side refs, then 'sd resolve <file> --chunk <id> --current|--incoming|--base'.",
        });
      }

      // Read the record, marker-check, and clear under ONE WORKSPACE lock so the
      // decision and the write are atomic against a concurrent pull that may be
      // recording a fresh conflict for this path. applyResolution skips locking
      // because we already hold WORKSPACE; mutateConflicts would re-lock it.
      await withLock(ctx.workspaceDir, async () => {
        // An interrupted pull may have left a durable carry journal: the conflict
        // is not yet recorded, so refuse rather than clear nothing / accept base.
        assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
        if (cmdOpts.chunk !== undefined) {
          applyResolution(ctx, { kind: "take-chunk-ref", path: repoRel, chunkId: cmdOpts.chunk, ref: accept! });
        } else if (accept !== undefined) {
          applyResolution(ctx, { kind: "take-ref", path: repoRel, ref: accept });
        } else {
          applyResolution(ctx, { kind: "take-worktree", path: repoRel });
        }
      });

      const rs = new ResultSet("resolve");
      rs.addRecord(
        [
          { tag: "status", value: "resolved" },
          { tag: "path", value: repoRel },
          ...(cmdOpts.chunk !== undefined ? [{ tag: "chunk", value: cmdOpts.chunk }] : []),
          ...(accept !== undefined ? [{ tag: "accepted", value: accept }] : []),
        ],
        `Resolved ${repoRel}.`,
      );
      return rs;
    });
  };
}

function acceptFromRoleFlags(cmdOpts: { current?: boolean; incoming?: boolean; base?: boolean }): string | undefined {
  const roles = [
    cmdOpts.current ? "current" : null,
    cmdOpts.incoming ? "incoming" : null,
    cmdOpts.base ? "base" : null,
  ].filter((x): x is string => x !== null);
  if (roles.length > 1) {
    throw new SodaError({ sdMessage: `soda: choose exactly one conflict role, not ${roles.join(", ")}.` });
  }
  return roles[0];
}
