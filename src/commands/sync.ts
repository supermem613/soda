import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, repoRelative } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { SodaError } from "../errors.js";
import { findOpenedFile, readPending } from "../sidecar/pending.js";
import { shaForCl } from "../sidecar/revmap.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd sync [files...] — fast-forward update or sync to a specific revision.
 *
 * Arg forms supported:
 *   sd sync                    → ff-only from upstream (existing behavior).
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
 *   -n  preview. Lists what would change without applying.
 *   -f  force. Required when there are opened files.
 *
 * Revspec resolution:
 *   - CL form (anything containing a dot or all digits) → revmap lookup.
 *   - date form (matches /^\d{4}\/\d{1,2}\/\d{1,2}/) → git rev-list --before.
 *   - bare hex (≥7 hex chars) → git rev-parse.
 *   - else → error.
 */
export function registerSync(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { f?: boolean; n?: boolean }) => {
    return runCommand("sync", globals, async (ctx) => {
      const rs = new ResultSet("sync");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.ref) {
        throw new SodaError({ sdMessage: "soda: sync requires a branch checkout (detached HEAD)." });
      }

      const parsed = files.map(parseArg);
      const hasRev = parsed.some((p) => p.rev !== null);

      const pending = readPending(ctx.repoId, ctx.wtName);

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
                `would sync ${rel} to ${r.sha.substring(0, 7)} (@${r.rev})`,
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
              [{ tag: "depotPath", value: rel }, { tag: "rev", value: r.rev ?? "" }, { tag: "sha", value: r.sha }],
              `${rel} synced to ${r.sha.substring(0, 7)} (@${r.rev})`,
            );
          } else {
            if (cmdOpts.n) {
              rs.addRecord(
                [{ tag: "preview", value: `@${r.rev}` }],
                `would checkout ${r.sha.substring(0, 7)} (@${r.rev})`,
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
              `workspace synced to ${r.sha.substring(0, 7)} (@${r.rev}); HEAD is now detached`,
            );
          }
        }
        return rs;
      }

      // No @rev forms: original fast-forward semantics.
      const openedTotal = Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
      if (openedTotal > 0 && !cmdOpts.f && !cmdOpts.n) {
        throw new SodaError({
          sdMessage: "soda: cannot sync with opened files. Run 'sd revert' first, or pass -f to force.",
        });
      }

      // Per-path sync without @rev: treat as "files already match HEAD".
      if (files.length > 0) {
        for (const p of parsed) {
          rs.addRecord(
            [{ tag: "depotPath", value: p.path ?? "" }, { tag: "result", value: "up-to-date" }],
            `${p.path} - file(s) up-to-date.`,
          );
        }
        return rs;
      }

      const upstream = git(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"], {
        cwd: ctx.repoRoot,
      });
      if (upstream.status !== 0) {
        rs.addRecord([{ tag: "result", value: "up-to-date" }], "File(s) up-to-date.");
        return rs;
      }

      const fetch = git(["fetch", "--quiet"], { cwd: ctx.repoRoot });
      if (fetch.status !== 0) {
        throw new SodaError({ sdMessage: `soda: git fetch failed: ${fetch.stderr.trim()}` });
      }

      if (cmdOpts.n) {
        const log = git(["log", "--oneline", "HEAD..@{u}"], { cwd: ctx.repoRoot });
        rs.addRecord([{ tag: "preview", value: log.stdout }], log.stdout || "(already up to date)");
        return rs;
      }

      const merge = cmdOpts.f
        ? git(["reset", "--hard", "@{u}"], { cwd: ctx.repoRoot })
        : git(["merge", "--ff-only", "@{u}"], { cwd: ctx.repoRoot });
      if (merge.status !== 0) {
        throw new SodaError({
          sdMessage: `soda: sync failed (non-fast-forward). Run 'git pull --rebase' interactively, or pass -f. Detail: ${merge.stderr.trim()}`,
        });
      }
      rs.addRecord([{ tag: "result", value: "ok" }], merge.stdout.trim() || "Sync completed.");
      return rs;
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
const HEX_RE = /^[0-9a-f]{7,40}$/i;
const CL_RE = /^[0-9a-z]+(\.[0-9]+)?$/i;

function resolveRev(rev: string, ctx: { repoId: string; repoRoot: string }): string | null {
  // 1. Date form → git rev-list -1 --before=<rev> HEAD.
  if (DATE_RE.test(rev)) {
    // Translate YYYY/MM/DD to YYYY-MM-DD which git accepts natively.
    const gitDate = rev.replace(/\//g, "-");
    const r = git(["rev-list", "-1", `--before=${gitDate}`, "HEAD"], { cwd: ctx.repoRoot });
    const sha = r.stdout.trim();
    return sha || null;
  }
  // 2. Bare hex → git rev-parse.
  if (HEX_RE.test(rev)) {
    const r = git(["rev-parse", rev], { cwd: ctx.repoRoot });
    return r.status === 0 ? r.stdout.trim() : null;
  }
  // 3. CL form (prefix.number or plain number) → revmap lookup.
  if (CL_RE.test(rev)) {
    return shaForCl(ctx.repoId, rev);
  }
  return null;
}
