import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, repoRelative, runCommand } from "../runtime.js";
import { pal } from "../git/pal.js";
import { resolveRev, splitPathRev } from "../git/revspec.js";
import { findOpenedFile, readPending } from "../workspace/pending.js";
import { SodaError } from "../errors.js";
import { assertNoCarryJournal, guardedMutation } from "../workspace/carryJournal.js";
import { autoDiscoverPending } from "../reconcile/autoDiscovery.js";
import { globToRegex } from "./files.js";
import type { SdContext } from "../context.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd rewind <pathspec>[@<rev>] — rewind one or more tracked files to a past
 * revision in the worktree without moving HEAD. The source revision defaults to
 * HEAD, and pathspecs are expanded in product code by matching the commit's
 * tracked filenames via ls-tree + glob-style regexes.
 */
export function registerRewind(globals: SdGlobalOpts) {
  return async (spec: string, cmdOpts: { n?: boolean; f?: boolean }) => {
    return runCommand("rewind", globals, async (ctx) => {
      const { path: rawPath, rev } = splitPathRev(spec);
      if (!rawPath) {
        throw new SodaError({ sdMessage: `soda: rewind needs a path: <pathspec>[@<rev>].` });
      }

      const revToken = rev ?? "HEAD";
      const sha = resolveRev(revToken, ctx.repoRoot);
      if (!sha) {
        throw new SodaError({ sdMessage: `soda: cannot resolve revision @${revToken}.` });
      }

      const matches = expandTrackedPaths(rawPath, sha, ctx);
      if (matches.length === 0) {
        throw new SodaError({ sdMessage: `soda: no tracked paths matched ${rawPath}.` });
      }

      const rs = new ResultSet("rewind");
      if (cmdOpts.n) {
        for (const repoRel of matches) {
          rs.addRecord(
            [{ tag: "status", value: "preview" }, { tag: "path", value: repoRel }, { tag: "rev", value: revToken }, { tag: "commit", value: sha }],
            `would rewind ${repoRel} to ${sha} (@${revToken}).`,
          );
        }
        return rs;
      }

      assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "rewinding files");
      if (!cmdOpts.f) {
        const pending = readPending(ctx.workspaceDir, ctx.wtName);
        for (const repoRel of matches) {
          const abs = path.resolve(ctx.repoRoot, repoRel);
          if (findOpenedFile(pending, abs)) {
            throw new SodaError({
              sdMessage: `soda: ${repoRel} is opened.`,
              hint: "Revert it first, or pass -f.",
            });
          }
        }
      }

      await guardedMutation(ctx.workspaceDir, ctx.wtName, "rewinding files", async () => {
        for (const repoRel of matches) {
          globals.undoWorktreeRecorder?.record(repoRel);
        }
        for (const repoRel of matches) {
          const co = pal.worktree.checkoutPath(sha, repoRel, ctx.repoRoot);
          if (co.status !== 0) {
            throw new SodaError({ sdMessage: `soda: failed to rewind ${repoRel}@${revToken}: ${co.stderr.trim()}` });
          }
        }
      });

      // Rewind rewrites tracked bytes without moving HEAD, so the worktree now
      // differs from HEAD. Every later command mirrors that divergence into the
      // default changelist on its next context build. Settle it here so the
      // recorded post-state matches the workspace a subsequent undo will find,
      // rather than leaving a phantom edit for the next command to materialize.
      await autoDiscoverPending(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);

      for (const repoRel of matches) {
        rs.addRecord(
          [{ tag: "status", value: "rewound" }, { tag: "path", value: repoRel }, { tag: "rev", value: revToken }, { tag: "commit", value: sha }],
          `Rewound ${repoRel} to ${sha} (@${revToken}).`,
        );
      }
      return rs;
    });
  };
}

function expandTrackedPaths(rawPath: string, ref: string, ctx: SdContext): string[] {
  const r = pal.commit.lsTreeNameOnly(ref, ctx.repoRoot);
  if (r.status !== 0) {
    return [];
  }
  const all = r.stdout.split(/\r?\n/).filter(Boolean);
  const patterns = buildMatchPatterns(rawPath, ctx, all);
  const regexes = patterns.map((pattern) => globToRegex(pattern));
  return all.filter((repoRel) => regexes.some((re) => re.test(repoRel)));
}

function buildMatchPatterns(rawPath: string, ctx: SdContext, trackedPaths: readonly string[]): string[] {
  const cleaned = rawPath.replace(/^\/\/depot\//, "");
  if (cleaned === "." || cleaned === "./") {
    const repoRel = repoRelative(resolveFileArg(cleaned, ctx), ctx);
    return [repoRel === "" || repoRel === "." ? "..." : `${repoRel}/...`];
  }
  if (hasWildcard(cleaned)) {
    return [cleaned];
  }

  const repoRel = repoRelative(resolveFileArg(cleaned, ctx), ctx);
  if (repoRel === "" || repoRel === ".") {
    return ["..."];
  }

  const patterns: string[] = [repoRel];
  const prefix = `${repoRel}/`;
  const explicitDir = cleaned.endsWith("/");
  const hasChildren = trackedPaths.some((candidate) => candidate.startsWith(prefix));
  if (explicitDir || hasChildren) {
    patterns.push(`${repoRel}/...`);
  }
  return patterns;
}

function hasWildcard(spec: string): boolean {
  return spec.includes("*") || spec.includes("?") || spec.includes("...");
}
