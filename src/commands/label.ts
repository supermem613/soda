import { ResultSet } from "../domain/ResultSet.js";
import { runCommand, runReadCommand } from "../runtime.js";
import { pal } from "../git/pal.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd label [-d <annotated-msg>] <name>
 *   sd label <name>                  → create lightweight tag at HEAD.
 *   sd label -d "<msg>" <name>       → create annotated tag at HEAD.
 *   sd label delete <name>            → delete the tag.
 *
 * Maps to git's tag verbs:
 *   create lightweight: git tag <name>
 *   create annotated:   git tag -a <name> -m <msg>
 *   delete:             git tag -d <name>
 *
 * Labels in SD are a named pointer to a depot state; git tags are the
 * closest equivalent. We deliberately do NOT mirror SD's `sd label` form
 * editor — only the imperative create/delete shape is supported.
 */
export function registerLabel(globals: SdGlobalOpts) {
  return async (name: string | undefined, cmdOpts: { delete?: boolean; message?: string }) => {
    return runCommand("label", globals, async (ctx) => {
      if (!name) {
        throw new SodaError({ sdMessage: "Usage: label [delete] <name> [-d <annotated-msg>]" });
      }
      const rs = new ResultSet("label");

      if (cmdOpts.delete) {
        const r = pal.refs.tagDelete(name, ctx.repoRoot);
        if (r.status !== 0) {
          throw new SodaError({ sdMessage: `soda: could not delete label ${name}: ${r.stderr.trim()}` });
        }
        rs.addRecord(
          [{ tag: "label", value: name }, { tag: "action", value: "deleted" }],
          `Label ${name} deleted.`,
        );
        return rs;
      }

      const r = cmdOpts.message
        ? pal.refs.tagAnnotated(name, cmdOpts.message, ctx.repoRoot)
        : pal.refs.tagCreate(name, ctx.repoRoot);
      if (r.status !== 0) {
        throw new SodaError({ sdMessage: `soda: could not create label ${name}: ${r.stderr.trim()}` });
      }
      rs.addRecord(
        [
          { tag: "label", value: name },
          { tag: "action", value: cmdOpts.message ? "created-annotated" : "created" },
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
    return runReadCommand("labels", globals, async (ctx) => {
      const rs = new ResultSet("labels");
      const r = pal.refs.tagList(pattern, ctx.repoRoot);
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
