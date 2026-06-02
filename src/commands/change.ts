import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { ensureChangelist, mutatePending, readPending } from "../sidecar/pending.js";
import { SodaError } from "../errors.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd change [cl] — create or edit a pending changelist description.
 *
 * Modes:
 *   sd change                 — create new pending CL, open form in $EDITOR
 *   sd change <cl>            — edit existing CL description in $EDITOR
 *   sd change -d <desc>       — set description non-interactively
 *   sd change -o [cl]         — output form to stdout
 *   sd change -i              — read form from stdin and apply
 *
 * The "form" is a simple text format:
 *   Change: <cl>|new
 *   Description:
 *           <multi-line text indented one tab>
 *
 * MVP: -o and -i implemented for scripting; interactive editor mode is v1.
 */
export function registerChange(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: { d?: string; o?: boolean; i?: boolean }) => {
    return runCommand("change", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);

      // -o: dump the form for the named CL (or a fresh "new" template).
      if (cmdOpts.o) {
        const target = cl ?? "new";
        const desc = (cl && pending.changelists[cl]?.description) || "<enter description here>";
        const text = renderForm(target, desc);
        const rs = new ResultSet("change");
        rs.addRecord([{ tag: "form", value: text }], text);
        return rs;
      }

      // -i: read form from stdin.
      if (cmdOpts.i) {
        const form = readStdinSync();
        const parsed = parseForm(form);
        if (!parsed) {
          throw new SodaError({ sdMessage: "soda: invalid changelist form on stdin." });
        }
        return applyForm(ctx.repoId, ctx.wtName, parsed.cl, parsed.description, "change");
      }

      // -d: set description non-interactively.
      if (cmdOpts.d !== undefined) {
        return applyForm(ctx.repoId, ctx.wtName, cl ?? "new", cmdOpts.d, "change");
      }

      // No flags: refuse interactive editor mode in MVP (would require env
      // var reads). Tell the user to use -d or -i.
      throw new SodaError({
        sdMessage: "soda: 'sd change' requires -d <description>, -o (to dump form), or -i (to read form from stdin).",
        hint: "Interactive editor mode is not implemented in this release.",
      });
    });
  };
}

function renderForm(cl: string, desc: string): string {
  const indented = desc
    .split(/\r?\n/)
    .map((l) => `\t${l}`)
    .join("\n");
  return `# A Soda Change Specification.\n#\n#  Change:      The change number ('new' for a new CL).\n#  Description: Comments about the changelist.\n\nChange: ${cl}\n\nDescription:\n${indented}\n`;
}

interface ParsedForm {
  cl: string;
  description: string;
}

function parseForm(text: string): ParsedForm | null {
  const lines = text.split(/\r?\n/);
  let cl: string | null = null;
  let inDesc = false;
  const descLines: string[] = [];
  for (const line of lines) {
    if (line.startsWith("#")) {
      continue;
    }
    if (!inDesc) {
      const cm = line.match(/^Change:\s*(\S+)/);
      if (cm) {
        cl = cm[1];
        continue;
      }
      if (/^Description:\s*$/.test(line)) {
        inDesc = true;
        continue;
      }
    } else {
      if (line.startsWith("\t")) {
        descLines.push(line.substring(1));
      } else if (line === "") {
        descLines.push("");
      } else {
        break;
      }
    }
  }
  if (!cl) {
    return null;
  }
  return { cl, description: descLines.join("\n").replace(/\n+$/, "") };
}

async function applyForm(
  repoId: string,
  wtName: string,
  cl: string,
  description: string,
  cmd: string,
): Promise<ResultSet> {
  let assignedCl = cl;
  if (cl === "new") {
    assignedCl = await pickFreshClName(repoId, wtName);
  }
  await mutatePending(repoId, wtName, (state) => {
    const ch = ensureChangelist(state, assignedCl);
    ch.description = description;
    ch.updatedAt = new Date().toISOString();
  });
  const rs = new ResultSet(cmd);
  const label = assignedCl === DEFAULT_CL ? "default change" : `Change ${assignedCl}`;
  rs.addRecord(
    [
      { tag: "change", value: assignedCl },
      { tag: "action", value: "updated" },
    ],
    `${label} updated.`,
  );
  return rs;
}

async function pickFreshClName(repoId: string, _wtName: string): Promise<string> {
  const { readMeta } = await import("../sidecar/repoMeta.js");
  const { nextCl } = await import("../sidecar/counter.js");
  const meta = readMeta(repoId);
  if (!meta) {
    throw new SodaError({ sdMessage: "soda: repo meta missing; this shouldn't happen." });
  }
  return nextCl(repoId, meta.clonePrefix);
}

function readStdinSync(): string {
  try {
    return fs.readFileSync(0, "utf8");
  } catch {
    return "";
  }
}
