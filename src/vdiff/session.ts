import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { isRuntimeFunction, isRuntimeString } from "../domain/runtime-type.js";

export interface VdiffWorkerReadiness {
  ok: boolean;
  sessionId: string;
  workerPid: number;
  url: string;
  mode: string;
  window: string;
  logPath: string;
  sessionPath: string;
  startedAt: string;
  readyAt: string;
  launcher?: string;
  browserPid?: number;
  error?: string;
  hint?: string;
  status?: string;
  cwd?: string;
  repoRoot?: string;
  idleCloseReason?: string;
}

export interface VdiffWorkerReadyChannel {
  write(chunk: string): boolean;
  close?: () => void;
}

export function formatVdiffWorkerReadiness(payload: VdiffWorkerReadiness): string {
  return `${JSON.stringify(payload)}\n`;
}

export function parseVdiffWorkerReadiness(line: string): VdiffWorkerReadiness | null {
  const trimmed = line.trim();
  if (!trimmed) {
    return null;
  }
  try {
    const parsed = /* SAFETY: asserted as Partial<VdiffWorkerReadiness>. */ JSON.parse(trimmed) as Partial<VdiffWorkerReadiness>;
    return {
      ok: Boolean(parsed.ok),
      sessionId: parsed.sessionId ?? "",
      workerPid: parsed.workerPid ?? -1,
      url: parsed.url ?? "",
      mode: parsed.mode ?? "",
      window: parsed.window ?? "",
      logPath: parsed.logPath ?? "",
      sessionPath: parsed.sessionPath ?? "",
      startedAt: parsed.startedAt ?? "",
      readyAt: parsed.readyAt ?? "",
      launcher: parsed.launcher,
      browserPid: parsed.browserPid,
      error: parsed.error,
      hint: parsed.hint,
      status: parsed.status,
      cwd: isRuntimeString(parsed.cwd) ? parsed.cwd : undefined,
      repoRoot: isRuntimeString(parsed.repoRoot) ? parsed.repoRoot : undefined,
      idleCloseReason: isRuntimeString(parsed.idleCloseReason) ? parsed.idleCloseReason : undefined,
    };
  } catch {
    return null;
  }
}

export function writeVdiffWorkerReadiness(payload: VdiffWorkerReadiness): void {
  const baseDir = payload.cwd ?? (payload.sessionPath || payload.logPath ? path.dirname(payload.sessionPath || payload.logPath) : process.cwd());
  const sessionPath = payload.sessionPath || path.join(baseDir, `.sd-vdiff-${suffixForSession(payload.sessionId)}.json`);
  const logPath = payload.logPath || path.join(baseDir, `.sd-vdiff-${suffixForSession(payload.sessionId)}.log`);
  const cwd = payload.cwd ?? path.dirname(sessionPath);
  const repoRoot = payload.repoRoot ?? cwd;
  const normalized: VdiffWorkerReadiness = {
    ...payload,
    sessionId: payload.sessionId,
    workerPid: payload.workerPid ?? process.pid,
    cwd,
    repoRoot,
    sessionPath,
    logPath,
    status: payload.status ?? (payload.ok ? "ready" : "failed"),
  };

  pruneVdiffDiagnostics(path.dirname(sessionPath));
  writeAtomicFile(sessionPath, `${JSON.stringify(sessionRecord(normalized))}\n`);
  appendAtomicFile(logPath, `${JSON.stringify(logRecord(normalized))}\n`);
}

export function sendVdiffWorkerReadiness(readyChannel: VdiffWorkerReadyChannel, payload: VdiffWorkerReadiness): void {
  if (isRuntimeFunction(readyChannel.write)) {
    readyChannel.write(formatVdiffWorkerReadiness(payload));
  }
  if (isRuntimeFunction(readyChannel.close)) {
    readyChannel.close();
  }
}

function sessionRecord(payload: VdiffWorkerReadiness) {
  return {
    pid: payload.workerPid,
    cwd: payload.cwd ?? path.dirname(payload.sessionPath),
    repoRoot: payload.repoRoot ?? payload.cwd ?? path.dirname(payload.sessionPath),
    url: payload.url,
    status: payload.status,
    startedAt: payload.startedAt,
    readyAt: payload.readyAt,
    launcher: payload.launcher,
    error: payload.error,
    idleCloseReason: payload.idleCloseReason,
    sessionId: payload.sessionId,
    workerPid: payload.workerPid,
  };
}

function logRecord(payload: VdiffWorkerReadiness) {
  return {
    sessionId: payload.sessionId,
    workerPid: payload.workerPid,
    url: payload.url,
    status: payload.status,
    launcher: payload.launcher,
    error: payload.error,
    idleCloseReason: payload.idleCloseReason,
    startedAt: payload.startedAt,
    readyAt: payload.readyAt,
  };
}

function suffixForSession(sessionId: string): string {
  return sessionId.replace(/[^a-z0-9._-]+/gi, "-").toLowerCase();
}

function pruneVdiffDiagnostics(dir: string): void {
  if (!fs.existsSync(dir)) {
    return;
  }
  const staleBefore = Date.now() - 31 * 24 * 60 * 60 * 1000;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (!entry.isFile()) {
      continue;
    }
    if (!/^\.sd-vdiff-.*\.(json|log)$/.test(entry.name)) {
      continue;
    }
    const fullPath = path.join(dir, entry.name);
    try {
      if (fs.statSync(fullPath).mtimeMs < staleBefore) {
        fs.rmSync(fullPath, { force: true });
      }
    } catch {
      // Keep pruning best-effort; the next write will surface an actual error.
    }
  }
}

function writeAtomicFile(filePath: string, content: string): void {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tempPath = path.join(path.dirname(filePath), `.${path.basename(filePath)}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2)}.tmp`);
  try {
    fs.writeFileSync(tempPath, content, "utf8");
    fs.rmSync(filePath, { force: true });
    fs.renameSync(tempPath, filePath);
  } catch (err) {
    try {
      fs.rmSync(tempPath, { force: true });
    } catch {
      // Ignore cleanup errors; the original write failure is the relevant error.
    }
    throw err;
  }
}

function appendAtomicFile(filePath: string, content: string): void {
  const existing = fs.existsSync(filePath) ? fs.readFileSync(filePath, "utf8") : "";
  writeAtomicFile(filePath, `${existing}${content}`);
}
