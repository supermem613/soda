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
    const parsed = JSON.parse(trimmed) as Partial<VdiffWorkerReadiness>;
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
    };
  } catch {
    return null;
  }
}

export function sendVdiffWorkerReadiness(readyChannel: VdiffWorkerReadyChannel, payload: VdiffWorkerReadiness): void {
  if (typeof readyChannel.write === "function") {
    readyChannel.write(formatVdiffWorkerReadiness(payload));
  }
  if (typeof readyChannel.close === "function") {
    readyChannel.close();
  }
}
