import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";

interface LaunchCandidate {
  name: string;
  command: string;
  args: string[];
}

export interface VdiffWindowLaunch {
  ok: boolean;
  launcher?: string;
  pid?: number;
  error?: string;
  closed?: Promise<void>;
}

export async function launchVdiffWindow(url: string): Promise<VdiffWindowLaunch> {
  const failures: string[] = [];
  for (const candidate of launchCandidates(url)) {
    const result = await tryLaunch(candidate);
    if (result.ok) {
      return { ...result, launcher: candidate.name };
    }
    failures.push(`${candidate.name}: ${result.error}`);
  }
  return {
    ok: false,
    error: failures.length > 0 ? failures.join("; ") : "no app-window launcher is configured for this platform",
  };
}

function launchCandidates(url: string): LaunchCandidate[] {
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-"));
  const args = [`--user-data-dir=${profileDir}`, "--no-first-run", `--app=${url}`];
  if (process.platform === "darwin") {
    return [
      ...existingApps([
        ["Microsoft Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"],
        ["Google Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
        ["Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"],
      ], args, profileDir),
    ];
  }

  if (process.platform === "win32") {
    return [
      ...existingApps([
        ["Microsoft Edge", "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe"],
        ["Microsoft Edge", "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"],
        ["Google Chrome", "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"],
        ["Google Chrome", "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe"],
      ], args, profileDir),
      { name: "Microsoft Edge", command: "msedge", args: withCleanupArg(args, profileDir) },
      { name: "Google Chrome", command: "chrome", args: withCleanupArg(args, profileDir) },
    ];
  }

  return [
    { name: "Microsoft Edge", command: "microsoft-edge", args: withCleanupArg(args, profileDir) },
    { name: "Google Chrome", command: "google-chrome", args: withCleanupArg(args, profileDir) },
    { name: "Chromium", command: "chromium", args: withCleanupArg(args, profileDir) },
    { name: "Chromium Browser", command: "chromium-browser", args: withCleanupArg(args, profileDir) },
  ];
}

function existingApps(apps: Array<[string, string]>, args: string[], profileDir: string): LaunchCandidate[] {
  return apps
    .filter(([, command]) => fs.existsSync(command))
    .map(([name, command]) => ({ name, command, args: withCleanupArg(args, profileDir) }));
}

function withCleanupArg(args: string[], profileDir: string): string[] {
  return [...args, `--soda-vdiff-profile=${profileDir}`];
}

function tryLaunch(candidate: LaunchCandidate): Promise<VdiffWindowLaunch> {
  return new Promise((resolve) => {
    let settled = false;
    const profileDir = profileDirFromArgs(candidate.args);
    const browserArgs = candidate.args.filter((arg) => !arg.startsWith("--soda-vdiff-profile="));
    const child = spawn(candidate.command, browserArgs, { stdio: "ignore" });
    const finish = (result: VdiffWindowLaunch): void => {
      if (settled) {
        return;
      }
      settled = true;
      resolve(result);
    };
    child.once("error", (err) => {
      cleanupProfile(profileDir);
      finish({ ok: false, error: err.message });
    });
    child.once("spawn", () => {
      const closed = new Promise<void>((closedResolve) => {
        child.once("exit", () => {
          cleanupProfile(profileDir);
          closedResolve();
        });
      });
      finish({ ok: true, pid: child.pid, closed });
    });
  });
}

function profileDirFromArgs(args: string[]): string | undefined {
  const arg = args.find((value) => value.startsWith("--soda-vdiff-profile="));
  return arg?.slice("--soda-vdiff-profile=".length);
}

function cleanupProfile(profileDir: string | undefined): void {
  if (!profileDir) {
    return;
  }
  fs.rmSync(profileDir, { recursive: true, force: true });
}
