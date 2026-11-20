import fs from "node:fs";
import path from "node:path";
import type { ProcessCommand, SdClientOptions, SdFailure, SdResult } from "./types.ts";

interface ResolvedExecutable {
  path: string;
  display: string;
  platform: NodeJS.Platform;
}

function setupFailure(configured: string): SdFailure {
  return {
    kind: "setup",
    message: `Cannot start ${configured}. Configure a full path because the host process may not inherit terminal PATH.`,
    detail: configured,
  };
}

export function resolveExecutable(
  options: SdClientOptions,
): SdResult<ResolvedExecutable> {
  const platform = options.platform ?? process.platform;
  const exists = options.pathExists ?? fs.existsSync;
  const configured = options.executable?.trim() || "sd";
  const isPath = path.isAbsolute(configured) || /[\\/]/.test(configured);

  if (isPath && !exists(configured)) {
    return {
      ok: false,
      failure: setupFailure(configured),
      diagnostics: { executable: configured, args: [], rawFirstLine: configured },
    };
  }
  return {
    ok: true,
    data: { path: configured, display: configured, platform },
    diagnostics: { executable: configured, args: [], rawFirstLine: "" },
  };
}

function quote(value: string): string {
  return /^[A-Za-z0-9_.:\\/-]+$/.test(value)
    ? value
    : `"${value.replace(/"/g, "\\\"")}"`;
}

export function commandFor(
  executable: ResolvedExecutable,
  args: string[],
  cwd: string,
): ProcessCommand {
  if (executable.platform === "win32" && executable.path.toLowerCase().endsWith(".cmd")) {
    return {
      executable: "cmd.exe",
      args: ["/d", "/s", "/c", `call ${[executable.path, ...args].map(quote).join(" ")}`],
      cwd,
    };
  }
  return { executable: executable.path, args, cwd };
}
