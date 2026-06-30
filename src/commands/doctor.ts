import { ResultSet } from "../domain/ResultSet.js";
import { formatResult } from "../formatters/index.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { beginBlackboxCapture, writeBlackboxEnd } from "../runtime.js";
import { auditBrokenSidequests, auditProfileSd, auditRepoSd } from "../doctor/audit.js";
import { repairBrokenSidequests, repairProfileSd, repairRepoSd } from "../doctor/repair.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { resolveSidequestRoot, auditSidequestRoot } from "../workspace/sidequestReclaim.js";
import { scanOrphans } from "./orphan.js";
import { worktreeName } from "../git/head.js";
import { productionHost } from "../platform/host.js";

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

async function checkProfileSdStructure(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  void globals;
  const audit = auditProfileSd();
  if (!audit.available) {
    return { name: "profile-.sd-structure", ok: true, detail: "profile ~/.sd layout not present; skipped" };
  }
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "profile-.sd-structure", ok: true, detail: "profile ~/.sd layout is healthy" };
    }
    return {
      name: "profile-.sd-structure",
      ok: false,
      detail: `${audit.issues.length} profile ~/.sd structure issue(s)`,
      hint: "run `sd doctor --fix` to remove safe stray directories",
    };
  }
  const repair = await repairProfileSd(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const result: CheckResult = {
    name: "profile-.sd-structure",
    ok,
    detail: `profile ~/.sd structure: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`,
  };
  if (!ok) {
    result.hint = "some profile ~/.sd structure issues could not be removed safely";
  }
  return result;
}

async function checkRepoSdStructure(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  let repoRoot: string;
  try {
    repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  } catch {
    return { name: "repo-.sd-structure", ok: true, detail: "not in a repo; skipped" };
  }
  const audit = auditRepoSd(repoRoot);
  if (!audit.available) {
    return { name: "repo-.sd-structure", ok: true, detail: "repo .sd workspace not present; skipped" };
  }
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "repo-.sd-structure", ok: true, detail: "repo .sd layout is healthy" };
    }
    return {
      name: "repo-.sd-structure",
      ok: false,
      detail: `${audit.issues.length} repo .sd structure issue(s)`,
      hint: "run `sd doctor --fix` to remove safe stray directories",
    };
  }
  const repair = await repairRepoSd(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const result: CheckResult = {
    name: "repo-.sd-structure",
    ok,
    detail: `repo .sd structure: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`,
  };
  if (!ok) {
    result.hint = "some repo .sd structure issues could not be removed safely";
  }
  return result;
}

async function checkSidequestIntegrity(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult> {
  void globals;
  const audit = auditBrokenSidequests();
  if (!fix) {
    if (audit.issues.length === 0) {
      return { name: "sidequest-integrity", ok: true, detail: "no broken active sidequest worktree bookkeeping" };
    }
    return {
      name: "sidequest-integrity",
      ok: false,
      detail: `${audit.issues.length} broken active sidequest worktree issue(s)`,
      hint: "run `sd doctor --fix` to remove stale sidequest bookkeeping",
    };
  }
  const repair = await repairBrokenSidequests(audit);
  const ok = repair.retained.length === 0 && repair.skipped.length === 0;
  const result: CheckResult = {
    name: "sidequest-integrity",
    ok,
    detail: `active sidequest worktree integrity: removed ${repair.removed.length}, retained ${repair.retained.length}, skipped ${repair.skipped.length}`,
  };
  if (!ok) {
    result.hint = "some broken sidequest entries could not be removed safely";
  }
  return result;
}

export async function runChecks(globals: SdGlobalOpts, fix: boolean): Promise<CheckResult[]> {
  const checks = [
    checkNode(),
    await checkProfileSdStructure(globals, fix),
    await checkRepoSdStructure(globals, fix),
    await checkSidequestIntegrity(globals, fix),
    await checkSidequestRoot(globals, fix),
    await checkSemanticRecovery(globals),
  ];
  return checks;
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
  const audit = await auditSidequestRoot(repoRoot, root, { fix });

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

async function checkSemanticRecovery(globals: SdGlobalOpts): Promise<CheckResult> {
  try {
    const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
    const ctx = {
      repoRoot,
      workspaceDir: repoWorkspaceDir(repoRoot),
      wtName: worktreeName(repoRoot),
      homeDir: (globals.host ?? { homeDir: () => process.env.USERPROFILE ?? process.env.HOME ?? "" }).homeDir(),
    } as Parameters<typeof scanOrphans>[0];
    const count = scanOrphans(ctx).count;
    return count === 0
      ? { name: "semantic-recovery", ok: true, detail: "no sd recovery artifacts found" }
      : { name: "semantic-recovery", ok: false, detail: `${count} sd recovery artifact(s) found`, hint: "run `sd orphan scan` and `sd sidequest diagnose` for details" };
  } catch (err) {
    return { name: "semantic-recovery", ok: false, detail: `semantic recovery scan failed: ${(err as Error).message}` };
  }
}

export async function doctorCommand(opts: DoctorOptions, globals: SdGlobalOpts): Promise<void> {
  const io = globals.host ?? productionHost;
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
  io.out(out);
  const exitCode = allOk ? 0 : 1;
  writeBlackboxEnd(capture, { status: allOk ? "ok" : "error", exitCode, outputPreview: out });
  io.setExitCode(exitCode);
}
