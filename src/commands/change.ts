import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { ensureChangelist, mutatePending, readPending } from "../sidecar/pending.js";
import { shelfExists } from "../sidecar/shelves.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd change [cl] — create, edit, or delete a pending changelist.
 *
 * Modes:
 *   sd change <name>          — create the named CL if absent, else report it
 *   sd change <cl>            — (with -o) dump the CL form
 *   sd change -d <cl>         — DELETE the named changelist
 *   sd change -o [cl]         — output form to stdout
 *   sd change -i              — read form from stdin and apply
 *
 * The "form" is a simple text format:
 *   Change: <cl>|new
 *   Description:
 *           <multi-line text indented one tab>
 *
 * Note: `-d` matches canonical Source Depot semantics (delete CL). Callers
 * that want to set a description non-interactively must pipe a form to
 * `sd change -i`. The bare `sd change <name>` create path is the agentic
 * shortcut for minting a named step bucket without a form.
 *
 * The interactive `$EDITOR` launcher is not wired up; use -i instead.
 */
export function registerChange(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: { d?: string; o?: boolean; i?: boolean }) => {
    return runCommand("change", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);

      // -d <cl>: delete the named changelist.
      if (cmdOpts.d !== undefined) {
        return deleteChange(ctx.repoId, ctx.wtName, cmdOpts.d);
      }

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

      // Bareword `sd change <name>`: create the named CL if absent, else
      // report it. This is the agentic primitive for "make a step bucket"
      // without piping an SD form. Idempotent so an agent can call it at the
      // start of every step regardless of whether the CL already exists.
      if (cl !== undefined) {
        return createNamedChange(ctx.repoId, ctx.wtName, cl);
      }

      // No CL name and no flags: refuse interactive editor mode. Tell the
      // user to name a CL or use -i.
      throw new SodaError({
        sdMessage: "soda: 'sd change' requires a changelist name, -i (read form from stdin), -o (dump form), or -d <cl> (delete CL).",
        hint: "Interactive editor mode is not implemented in this release.",
      });
    });
  };
}

async function createNamedChange(repoId: string, wtName: string, cl: string): Promise<ResultSet> {
  if (!isValidPendingClName(cl)) {
    throw invalidPendingClName(cl);
  }
  const pending = readPending(repoId, wtName);
  const exists = !!pending.changelists[cl];
  if (!exists) {
    await mutatePending(repoId, wtName, (state) => {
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

async function deleteChange(repoId: string, wtName: string, cl: string): Promise<ResultSet> {
  if (cl === DEFAULT_CL) {
    throw new SodaError({ sdMessage: "Default change can't be deleted." });
  }
  const pending = readPending(repoId, wtName);
  const target = pending.changelists[cl];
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
  if (shelfExists(repoId, cl)) {
    throw new SodaError({
      sdMessage: `Change ${cl} has shelved files associated with it and can't be deleted.`,
      hint: `Run 'sd shelve -d -c ${cl}' to remove the shelf first.`,
    });
  }
  await mutatePending(repoId, wtName, (state) => {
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
  const isFresh = cl === "new";
  if (isFresh) {
    assignedCl = await pickFreshClName(repoId, wtName);
  } else if (!isValidPendingClName(cl)) {
    throw invalidPendingClName(cl);
  }
  // The default CL is pre-seeded by readPending so "wasCreated" tracks
  // numbered CLs only. SD prints "Change N created." when the CL did not
  // previously exist and "Change N updated." otherwise. The default CL is
  // always "updated" because users never create it explicitly.
  let wasCreated = false;
  await mutatePending(repoId, wtName, (state) => {
    wasCreated = assignedCl !== DEFAULT_CL && !state.changelists[assignedCl];
    const ch = ensureChangelist(state, assignedCl);
    ch.description = description;
    ch.updatedAt = new Date().toISOString();
  });
  const rs = new ResultSet(cmd);
  const action = wasCreated ? "created" : "updated";
  const label = assignedCl === DEFAULT_CL ? "default change" : `Change ${assignedCl}`;
  rs.addRecord(
    [
      { tag: "cl", value: assignedCl },
      { tag: "action", value: action },
    ],
    `${label} ${action}.`,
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
