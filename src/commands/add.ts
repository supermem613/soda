import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import { DEFAULT_CL, type SdGlobalOpts } from "../domain/types.js";
import { resolveFileType } from "../domain/fileType.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { fs } from "../platform/hostFs.js";
import { assertNotSymlink, depotToRepoRel, resolveFileArg, runMutatingCommand, toDepotPath } from "../runtime.js";
import { ensureChangelist, findOpenedFile, mutatePending, normalizePath, readPending } from "../workspace/pending.js";

function isMetadata(rel: string): boolean {
  return rel.split("/").some((part) => part.toLowerCase() === ".git" || part.toLowerCase() === ".sd");
}

export function registerAdd(globals: SdGlobalOpts) {
  return async (paths: string[], opts: { f?: boolean }) => {
    return runMutatingCommand("add", globals, "opening files for add", async (ctx) => {
      const scopes = paths.map((arg) => {
        const abs = path.resolve(resolveFileArg(arg, ctx));
        const rel = path.relative(ctx.repoRoot, abs) === "" ? "." : depotToRepoRel(toDepotPath(abs, ctx));
        if (isMetadata(rel)) {
          throw new SodaError({ sdMessage: `${arg} - repository metadata cannot be added.` });
        }
        assertNotSymlink(abs, arg);
        const stat = fs.existsSync(abs) ? fs.statSync(abs) : undefined;
        if (!stat || (!stat.isFile() && !stat.isDirectory())) {
          throw new SodaError({ sdMessage: `${arg} - not a file or directory.` });
        }
        return rel;
      });
      const status = pal.index.statusWithIgnoreRules(ctx.repoRoot, scopes, opts.f === true);
      if (status.status !== 0) {
        throw new SodaError({ sdMessage: `soda: could not enumerate files to add: ${status.stderr}` });
      }
      const candidates = new Set<string>();
      for (const entry of status.stdout.split("\0")) {
        const rel = entry.slice(3);
        const key = normalizePath(rel);
        if ((entry.startsWith("?? ") || (opts.f && entry.startsWith("!! ")))
          && scopes.some((scope) => scope === "." || key === normalizePath(scope) || key.startsWith(`${normalizePath(scope)}/`))
          && !isMetadata(rel)) {
          candidates.add(rel);
        }
      }
      const additions = [...candidates].sort().map((rel) => {
        const abs = path.join(ctx.repoRoot, rel);
        toDepotPath(abs, ctx);
        assertNotSymlink(abs, rel);
        if (!fs.statSync(abs).isFile()) {
          throw new SodaError({ sdMessage: `${rel} - not a regular file.` });
        }
        ctx.globals.undoWorktreeRecorder?.record(rel);
        return { rel, abs, type: resolveFileType(abs) };
      });
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      for (const scope of scopes) {
        if (scope !== "." && !fs.statSync(path.join(ctx.repoRoot, scope)).isDirectory()
          && !additions.some(({ rel }) => normalizePath(rel) === normalizePath(scope))
          && !findOpenedFile(pending, path.join(ctx.repoRoot, scope))
          && !pal.history.lookupBlobAt("HEAD", scope, ctx.repoRoot)) {
          throw new SodaError({
            sdMessage: `${scope} - file is ignored.`,
            hint: "Use sd add -f to include ignored files.",
          });
        }
      }
      const records: Array<{ path: string; action: string; cl: string }> = [];
      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
        ensureChangelist(state, DEFAULT_CL);
        const now = new Date().toISOString();
        for (const { rel, abs, type } of additions) {
          const existing = findOpenedFile(state, abs);
          if (existing) {
            records.push({ path: rel, action: existing.file.action, cl: existing.cl });
            continue;
          }
          state.changelists[DEFAULT_CL].files.push({
            workspacePath: abs,
            depotPath: toDepotPath(abs, ctx),
            action: "add",
            type,
            haveRev: "0",
            openedAt: now,
          });
          state.changelists[DEFAULT_CL].updatedAt = now;
          records.push({ path: rel, action: "add", cl: DEFAULT_CL });
        }
      });
      return new StructuredResult("add", records);
    });
  };
}
