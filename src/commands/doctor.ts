import { ResultSet } from "../domain/ResultSet.js";
import { formatResult } from "../formatters/index.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { beginBlackboxCapture, writeBlackboxEnd } from "../runtime.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { resolveSidequestRoot, auditSidequestRoot } from "../workspace/sidequestReclaim.js";

// CheckResult shape is the convention across rotunda/reflux/kash/sp-tools.
// Keep it stable: JSON consumers depend on it.
export interface CheckResult {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
}

export interface DoctorOptions {
  fix?: boolean;
}

function checkNode(): CheckResult {
  const major = parseInt(process.versions.node.split(".")[0], 10);
  if (major < 22) {
    return {
      name: "node",
      ok: false,
      detail: `Node ${process.versions.node} (need >=22)`,
      hint: "Install Node 22 or later from https://nodejs.org",
    };
  }
  return { name: "node", ok: true, detail: `Node ${process.versions.node}` };
}

export async function runChecks(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult[]> {
  return [
    checkNode(),
    await checkSidequestRoot(globals, fix),
    // Add more checks here. Pattern: each check is a pure function returning
    // CheckResult. Failures should always carry a `hint` with remediation.
  ];
}

/**
 * Scan this repo's sidequest root for worktree directories not backed by a live
 * (active/finishing) sidequest. Read-only by default; with `--fix` it reclaims
 * each husk best-effort and drops a matching registry entry. Skipped (ok) when
 * the command is not run inside a repo.
 */
async function checkSidequestRoot(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "sidequest-root", ok: true, detail: "not in a repo; skipped" };
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const root = resolveSidequestRoot(repoRoot, workspaceDir);
  const audit = await auditSidequestRoot(repoRoot, workspaceDir, root, { fix });

  if (fix) {
    const ok = audit.retained.length === 0;
    const detail = `reclaimed ${audit.removed.length}, retained ${audit.retained.length} stray sidequest dir(s)`;
    if (ok) {
      return { name: "sidequest-root", ok, detail };
    }
    return {
      name: "sidequest-root",
      ok,
      detail,
      hint: "a retained dir is still pinned by another process; close it and re-run",
    };
  }
  const ok = audit.reclaimable.length === 0;
  if (ok) {
    return { name: "sidequest-root", ok, detail: "no reclaimable sidequest dirs" };
  }
  return {
    name: "sidequest-root",
    ok,
    detail: `${audit.reclaimable.length} reclaimable sidequest dir(s)`,
    hint: "run `sd doctor --fix` to reclaim them",
  };
}

export async function doctorCommand(opts: DoctorOptions, globals: SdGlobalOpts): Promise<void> {
  const fix = opts.fix === true;
  // Plain `doctor` is read-only and blackbox-exempt. `doctor --fix` mutates the
  // sidequest root, so it is captured like any other write command.
  const capture = fix ? beginBlackboxCapture("doctor", globals) : null;

  const results = await runChecks(globals, fix);
  const allOk = results.every((r) => r.ok);

  // JSON-only, on the shared { ok, command, data } envelope. One record per
  // check so a generic agent consumer parses doctor like any other command.
  const rs = new ResultSet("doctor");
  for (const r of results) {
    const fields = [
      { tag: "name", value: r.name },
      { tag: "ok", value: r.ok },
      { tag: "detail", value: r.detail },
    ];
    if (r.hint) {
      fields.push({ tag: "hint", value: r.hint });
    }
    rs.addRecord(fields);
  }
  const out = formatResult(rs);
  process.stdout.write(out);
  const exitCode = allOk ? 0 : 1;
  writeBlackboxEnd(capture, { status: allOk ? "ok" : "error", exitCode, outputPreview: out });
  process.exitCode = exitCode;
}
