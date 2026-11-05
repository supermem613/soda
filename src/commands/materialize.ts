import { fs } from "../platform/hostFs.js";
import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, repoRelative, runReadCommand, depotToRepoRel } from "../runtime.js";
import { findOpenedFile, normalizePath, readPending } from "../workspace/pending.js";
import { previewAutoDiscoveredPending } from "../reconcile/autoDiscovery.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { projectCheckpointOwnership } from "../chunks/ownership.js";
import { readOwnershipResolution } from "../chunks/store.js";
import { assertResolvedChunkOwnership } from "../chunks/preflight.js";
import { hashObjectForPathNoWrite, lookupBlobAt } from "../git/plumbing.js";
import { DEFAULT_CL } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { assertConcreteRepoFileArg } from "./pathPolicy.js";
import type { OpenedFile, PendingState, SdGlobalOpts } from "../domain/types.js";

/**
 * The on-wire schema version of a materialize record. A client gates support by
 * checking this; bump it when the record shape changes incompatibly.
 */
const MATERIALIZE_SCHEMA_VERSION = 2 as const;

/**
 * sd materialize <path> -c <cl> — return the two documents a native diff editor
 * needs for one file in one changelist: the base (HEAD) content and the
 * changelist-owned post-image, with split-file ownership already reconstructed.
 *
 * The point is that the client never reads .sd or reconstructs chunk ownership
 * itself: soda owns that logic and hands back finished bytes. For a file whose
 * chunks are split across changelists, `post` is HEAD plus ONLY this CL's
 * chunks, so the diff shows that changelist's contribution and not a sibling's.
 *
 * `binary` is the renderability gate: it is true for a binary-typed file OR for
 * a file soda calls text whose bytes are not valid UTF-8. In both cases `base`
 * and `post` are null so the client gates instead of rendering corrupted text.
 * For those gated files the record still carries `baseSize`/`postSize` (byte
 * counts) and `baseSha`/`postSha` (git blob ids, so equal shas mean identical
 * bytes), which a client uses to render a native binary delta without the
 * content. An add has a null `base`; a delete has a null `post`.
 */
export function registerMaterialize(globals: SdGlobalOpts) {
  return async (file: string, cmdOpts: { c?: string }) => {
    return runReadCommand("materialize", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      // Read-only runners skip auto-discovery, so a raw worktree edit is folded
      // in as an overlay here instead of being persisted into pending state.
      const pending = previewAutoDiscoveredPending(
        readPending(ctx.workspaceDir, ctx.wtName),
        ctx.repoRoot,
        undefined,
        undefined,
        { persistExplicitRebase: false },
      ).pending;
      const ch = pending.changelists[cl];
      if (!ch) {
        throw new SodaError({
          sdMessage: `soda: changelist ${cl} is unknown.`,
          hint: "Run 'sd opened' to list pending changelists and their files.",
        });
      }

      // Resolve against the CANONICAL opened entry, not the raw caller spelling:
      // path comparison must fold case on Windows and NFC-normalize, exactly like
      // findOpenedFile, or `Foo.txt` vs `foo.txt` would miss. Every downstream
      // lookup (HEAD blob, chunk ownership, depot path) keys off the stored entry.
      assertConcreteRepoFileArg("materialize", file);
      const abs = resolveFileArg(file, ctx);
      const normalized = normalizePath(abs);
      const opened = ch.files.find((f) => normalizePath(f.workspacePath) === normalized);
      if (!opened) {
        const elsewhere = findOpenedFile(pending, abs);
        const shown = depotToRepoRel(elsewhere ? elsewhere.file.depotPath : abs);
        throw new SodaError({
          sdMessage: elsewhere
            ? `soda: ${shown} is not opened in change ${cl}.`
            : `soda: ${shown} is not opened.`,
          hint: "Run 'sd opened' to see which changelist owns the file.",
        });
      }

      assertResolvedChunkOwnership(ctx.repoRoot, pending, [opened], cl);
      const depot = opened.depotPath;
      const rel = repoRelative(opened.workspacePath, ctx);
      // base and post are rendered side by side by the client, so both must be
      // in the form git checks out; a blob-form base would show every line as
      // changed on an autocrlf, LFS or custom-filter repo. The ids stay in git's
      // stored blob form, because a client compares them against git's own
      // object ids: baseSha is HEAD's blob id, and postSha is what
      // `git hash-object <path>` reports for the post-image.
      const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
      const baseSha = lookupBlobAt("HEAD", rel, ctx.repoRoot);
      const postBytes = opened.action === "delete" ? null : clOwnedPostImage(opened, depot, cl, ctx.repoRoot, pending);

      // Renderability gate: binary-typed, or any present side is not valid UTF-8.
      const baseStr = headBytes !== null ? decodeUtf8Strict(headBytes) : null;
      const postStr = postBytes !== null ? decodeUtf8Strict(postBytes) : null;
      const undecodable = (headBytes !== null && baseStr === null) || (postBytes !== null && postStr === null);
      const binary = opened.type === "binary" || undecodable;

      const rs = new ResultSet("materialize");
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(depot) },
          { tag: "cl", value: cl },
          { tag: "action", value: opened.action },
          { tag: "type", value: opened.type },
          { tag: "binary", value: binary },
          { tag: "schemaVersion", value: MATERIALIZE_SCHEMA_VERSION },
          { tag: "base", value: binary ? null : baseStr },
          { tag: "post", value: binary ? null : postStr },
          { tag: "baseSize", value: headBytes !== null ? headBytes.length : null },
          { tag: "postSize", value: postBytes !== null ? postBytes.length : null },
          { tag: "baseSha", value: baseSha },
          { tag: "postSha", value: postBytes !== null ? hashObjectForPathNoWrite(postBytes, ctx.repoRoot, rel) : null },
        ],
        `${depotToRepoRel(depot)} @ ${cl} (${opened.action})`,
      );
      return rs;
    });
  };
}

/** Decode strict UTF-8, or null when the bytes are not valid UTF-8. */
function decodeUtf8Strict(buf: Buffer): string | null {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(buf);
  } catch {
    return null;
  }
}

/**
 * The bytes changelist `cl` contributes for `opened`. For a split file (chunk
 * ownership present) this is HEAD plus only this CL's chunks; for a whole-file
 * change the worktree bytes are the CL's post-image. A non-delete file missing
 * from the worktree is an error, not a silent empty post-image.
 */
function clOwnedPostImage(
  opened: OpenedFile,
  depot: string,
  cl: string,
  repoRoot: string,
  pending: PendingState,
): Buffer {
  if (!fs.existsSync(opened.workspacePath)) {
    throw new SodaError({
      sdMessage: `soda: ${depotToRepoRel(depot)} is opened for ${opened.action} but missing from the worktree.`,
      hint: "Restore the file or revert the change before requesting its materialized content.",
    });
  }
  const workBytes = fs.readFileSync(opened.workspacePath);
  if (pending.ownership?.[depot] !== undefined) {
    return projectCheckpointOwnership(readOwnershipResolution(repoRoot, depot), cl, "include");
  }
  return workBytes;
}
