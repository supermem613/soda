import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd label [-o] [-t <annotated-msg>] <name>
 *   sd label <name>                  → create lightweight tag at HEAD.
 *   sd label -t "<msg>" <name>       → create annotated tag at HEAD.
 *   sd label -o <name>               → delete the tag.
 *
 * Maps to git's tag verbs:
 *   create lightweight: git tag <name>
 *   create annotated:   git tag -a <name> -m <msg>
 *   delete:             git tag -d <name>
 *
 * Labels in SD are a named pointer to a depot state; git tags are the
 * closest equivalent. We deliberately do NOT mirror SD's `sd label` form
 * editor — for v1 we accept only the imperative create/delete shape.
 */
export function registerLabel(globals: SdGlobalOpts) {
  return async (name: string | undefined, cmdOpts: { o?: boolean; t?: string }) => {
    return runCommand("label", globals, async (ctx) => {
      if (!name) {
        throw new SodaError({ sdMessage: "Usage: label [-o] [-t <annotated-msg>] <name>" });
      }
      const rs = new ResultSet("label");

      if (cmdOpts.o) {
        const r = git(["tag", "-d", name], { cwd: ctx.repoRoot });
        if (r.status !== 0) {
          throw new SodaError({ sdMessage: `soda: could not delete label ${name}: ${r.stderr.trim()}` });
        }
        rs.addRecord(
          [{ tag: "label", value: name }, { tag: "action", value: "deleted" }],
          `Label ${name} deleted.`,
        );
        return rs;
      }

      const args = cmdOpts.t
        ? ["tag", "-a", name, "-m", cmdOpts.t]
        : ["tag", name];
      const r = git(args, { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        throw new SodaError({ sdMessage: `soda: could not create label ${name}: ${r.stderr.trim()}` });
      }
      rs.addRecord(
        [
          { tag: "label", value: name },
          { tag: "action", value: cmdOpts.t ? "created-annotated" : "created" },
        ],
        `Label ${name} created.`,
      );
      return rs;
    });
  };
}

/**
 * sd labels [pattern] — list labels (git tags). Optional substring pattern
 * filter so users can do `sd labels release-*` style queries (we pass through
 * to `git tag --list <pattern>`).
 */
export function registerLabels(globals: SdGlobalOpts) {
  return async (pattern: string | undefined) => {
    return runCommand("labels", globals, async (ctx) => {
      const rs = new ResultSet("labels");
      const args = pattern ? ["tag", "--list", pattern] : ["tag", "--list"];
      const r = git(args, { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        throw new SodaError({ sdMessage: `soda: could not list labels: ${r.stderr.trim()}` });
      }
      for (const line of r.stdout.split(/\r?\n/)) {
        const name = line.trim();
        if (!name) {
          continue;
        }
        rs.addRecord([{ tag: "label", value: name }], `Label ${name} ''`);
      }
      return rs;
    });
  };
}
