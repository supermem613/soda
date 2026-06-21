import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, repoRelative } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import { findOpenedFile, readPending } from "../sidecar/pending.js";
import { readStreams, currentStream } from "../sidecar/streams.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { resolveCommit } from "../git/plumbing.js";
import { runReconcile } from "./reconcileShared.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd sync [files...] — the super-set daily-loop command: reconcile inbound and
 * publish in one step, or sync the workspace to a specific revision.
 *
 * Bare `sd sync` is exactly `sd pull` followed by `sd push`: it fetches the
 * upstream, unions append-only / disjoint-path divergence, fast-forwards the
 * working tree, and publishes the reconciled tip with a contention-retried
 * compare-and-swap. This is what eidos and agents run to keep a shared
 * append-only branch converged without git's merge friction. `sd pull` does
 * the inbound half without publishing; `sd push` does the publish half alone.
 *
 * Arg forms supported:
 *   sd sync                    → reconcile inbound + publish (pull + push).
 *   sd sync @<cl>              → checkout the commit recorded for CL <cl>;
 *                                detaches HEAD onto that commit.
 *   sd sync @<YYYY/MM/DD[...]> → checkout the commit at or before that date
 *                                on the current branch.
 *   sd sync <path>@<rev>       → checkout that path at <rev> only; HEAD ref
 *                                is not moved. Useful for unwinding a single
 *                                file to a prior state.
 *   sd sync <path>             → no-op for now (workspace already at HEAD);
 *                                surfaces as "up-to-date" record.
 *
 * Flags:
 *   -r  remote name (default origin) for the bare reconcile form.
 *   -n  preview. Lists what would change without applying.
 *   -f  force. Required when there are opened files.
 *
 * Revspec resolution:
 *   - date form (matches /^\d{4}\/\d{1,2}\/\d{1,2}/) → git rev-list --before.
 *   - anything else → git rev-parse (full sha, short sha, branch, tag,
 *     HEAD~N). Submitted changes are referenced by their commit sha.
 *   - unresolvable → error.
 */
export function registerSync(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { f?: boolean; n?: boolean; r?: string }) => {
    return runCommand("sync", globals, async (ctx) => {
      const rs = new ResultSet("sync");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.ref) {
        // On a named stream HEAD is detached at the stream tip. Publishing a
        // stream maps to the stream-to-PR flow (Phase C), which is not built;
        // refuse with that reason rather than the generic detached-HEAD message.
        const stream = currentStream(readStreams(ctx.sidecarDir), ctx.wtName);
        if (stream !== DEFAULT_STREAM) {
          throw new SodaError({
            sdMessage: `soda: sd sync cannot publish stream ${stream} yet (stream publishing is Phase C).`,
            hint: "Use 'sd pull' to rebase the stream onto the latest base, or 'sd switch' to the default branch to publish it directly.",
          });
        }
        throw new SodaError({ sdMessage: "soda: sync requires a branch checkout (detached HEAD)." });
      }

      const parsed = files.map(parseArg);
      const hasRev = parsed.some((p) => p.rev !== null);

      const pending = readPending(ctx.sidecarDir, ctx.wtName);

      if (hasRev) {
        // Resolve every rev once; reject early if any is unresolvable.
        const resolved = parsed.map((p) => ({
          ...p,
          sha: p.rev ? resolveRev(p.rev, ctx) : null,
        }));
        for (const r of resolved) {
          if (r.rev && !r.sha) {
            throw new SodaError({ sdMessage: `soda: cannot resolve revision @${r.rev}` });
          }
        }

        // A preview never mutates HEAD or the workspace, so opened files are
        // allowed without -f. Real sync still protects pending edits.
        if (!cmdOpts.f && !cmdOpts.n) {
          for (const r of resolved) {
            if (r.path) {
              const abs = resolveFileArg(r.path, ctx);
              if (findOpenedFile(pending, abs)) {
                throw new SodaError({
                  sdMessage: `soda: ${r.path} is opened. Revert it or pass -f.`,
                });
              }
            }
          }
          const anyPathless = resolved.some((r) => !r.path);
          const openedTotal = Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
          if (anyPathless && openedTotal > 0) {
            throw new SodaError({
              sdMessage: "soda: cannot sync workspace to a revision with opened files. Run 'sd revert' first, or pass -f.",
            });
          }
        }

        for (const r of resolved) {
          if (!r.sha) {
            continue;
          }
          if (r.path) {
            // Single-path checkout: doesn't move HEAD.
            const abs = resolveFileArg(r.path, ctx);
            const rel = repoRelative(abs, ctx);
            if (cmdOpts.n) {
              rs.addRecord(
                [{ tag: "preview", value: `${rel}@${r.rev}` }],
                `would sync ${rel} to ${r.sha} (@${r.rev})`,
              );
              continue;
            }
            const co = git(["checkout", r.sha, "--", rel], { cwd: ctx.repoRoot });
            if (co.status !== 0) {
              throw new SodaError({
                sdMessage: `soda: failed to sync ${rel}@${r.rev}: ${co.stderr.trim()}`,
              });
            }
            rs.addRecord(
              [{ tag: "path", value: rel }, { tag: "rev", value: r.rev ?? "" }, { tag: "sha", value: r.sha }],
              `${rel} synced to ${r.sha} (@${r.rev})`,
            );
          } else {
            if (cmdOpts.n) {
              rs.addRecord(
                [{ tag: "preview", value: `@${r.rev}` }],
                `would checkout ${r.sha} (@${r.rev})`,
              );
              continue;
            }
            // Workspace-wide checkout to a specific commit. Detached HEAD.
            const co = git(["checkout", r.sha], { cwd: ctx.repoRoot });
            if (co.status !== 0) {
              throw new SodaError({
                sdMessage: `soda: failed to checkout @${r.rev}: ${co.stderr.trim()}`,
              });
            }
            rs.addRecord(
              [{ tag: "rev", value: r.rev ?? "" }, { tag: "sha", value: r.sha }],
              `workspace synced to ${r.sha} (@${r.rev}); HEAD is now detached`,
            );
          }
        }
        return rs;
      }

      // No @rev forms.
      // Per-path sync without @rev: treat as "files already match HEAD".
      if (files.length > 0) {
        const openedTotal = Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
        if (openedTotal > 0 && !cmdOpts.f && !cmdOpts.n) {
          throw new SodaError({
            sdMessage: "soda: cannot sync with opened files. Run 'sd revert' first, or pass -f to force.",
          });
        }
        for (const p of parsed) {
          rs.addRecord(
            [{ tag: "path", value: p.path ?? "" }, { tag: "result", value: "up-to-date" }],
            `${p.path} - file(s) up-to-date.`,
          );
        }
        return rs;
      }

      // Bare `sd sync`: reconcile inbound and publish (pull + push). This is the
      // super-set form eidos and agents run to converge a shared append-only
      // branch without git's working-tree merge friction.
      return runReconcile(ctx, {
        publish: true,
        force: !!cmdOpts.f,
        preview: !!cmdOpts.n,
        remote: cmdOpts.r ?? "origin",
        label: "sync",
      });
    });
  };
}

interface ParsedArg {
  path: string | null;
  rev: string | null;
}

function parseArg(raw: string): ParsedArg {
  const at = raw.indexOf("@");
  if (at < 0) {
    return { path: raw, rev: null };
  }
  const path = raw.substring(0, at) || null;
  const rev = raw.substring(at + 1) || null;
  return { path, rev };
}

const DATE_RE = /^\d{4}\/\d{1,2}\/\d{1,2}([T :]\d{1,2}:\d{1,2}(:\d{1,2})?)?$/;

function resolveRev(rev: string, ctx: { sidecarDir: string; repoRoot: string }): string | null {
  // 1. Date form → git rev-list -1 --before=<rev> HEAD.
  if (DATE_RE.test(rev)) {
    // Translate YYYY/MM/DD to YYYY-MM-DD which git accepts natively.
    const gitDate = rev.replace(/\//g, "-");
    const r = git(["rev-list", "-1", `--before=${gitDate}`, "HEAD"], { cwd: ctx.repoRoot });
    const sha = r.stdout.trim();
    return sha || null;
  }
  // 2. Any git rev (sha, short sha, branch, tag, HEAD~N) → full commit sha.
  return resolveCommit(rev, ctx.repoRoot);
}
