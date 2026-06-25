import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { ensureVdiffBrowserProfileDir, recreateVdiffBrowserProfile, vdiffBrowserProfileDir } from "./profile.js";

export { vdiffBrowserProfileDir };

interface BrowserTarget {
  name: string;
  command: string;
}

export interface VdiffWindowLaunch {
  ok: boolean;
  launcher?: string;
  pid?: number;
  error?: string;
}

// The app window launch is decoupled from the persistent profile: a second
// `sd vdiff` invocation may be routed into an already-running browser process
// for the shared profile, so the spawned child can exit immediately even though
// the window is open. Server lifetime is therefore driven by the page heartbeat
// (see server.ts), never by this child's exit. This launcher only reports
// whether a window was opened.
export async function launchVdiffWindow(url: string): Promise<VdiffWindowLaunch> {
  // Primary: the persistent, pre-onboarded profile (no prompt, warm start).
  const persistent = ensureVdiffBrowserProfileDir();
  const result = await launchInProfile(url, persistent, false);
  if (result.ok) {
    return result;
  }

  // Fallback 1: the persistent profile may be locked or corrupt. Recreate it
  // clean and retry once.
  recreateVdiffBrowserProfile(persistent);
  const recreated = await launchInProfile(url, persistent, false);
  if (recreated.ok) {
    return recreated;
  }

  // Fallback 2: a throwaway temp profile, deleted when its window closes. Last
  // resort before the caller falls back to serving the URL only.
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-"));
  const tempResult = await launchInProfile(url, temp, true);
  if (!tempResult.ok) {
    cleanupProfile(temp);
    return { ok: false, error: result.error ?? tempResult.error };
  }
  return tempResult;
}

// First-run / sign-in / sync suppression. The persistent pre-onboarded profile
// is the primary mechanism; these flags suppress residual nudges (default
// browser, sync sign-in, search-engine and first-run UI). Unknown feature names
// passed to --disable-features are ignored by the browser, so listing
// Edge-specific identity features here is safe across Chromium and Edge builds.
export function vdiffBrowserArgs(url: string, profileDir: string): string[] {
  return [
    `--user-data-dir=${profileDir}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--disable-search-engine-choice-screen",
    "--disable-features=msEdgeIdentityFre,msImplicitSignin,ChromeWhatsNewUI,EdgeFirstRunUI",
    `--app=${url}`,
  ];
}

function browserTargets(): BrowserTarget[] {
  if (process.platform === "darwin") {
    return existingApps([
      ["Microsoft Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"],
      ["Google Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
      ["Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"],
    ]);
  }

  if (process.platform === "win32") {
    return [
      ...existingApps([
        ["Microsoft Edge", "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe"],
        ["Microsoft Edge", "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"],
        ["Google Chrome", "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"],
        ["Google Chrome", "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe"],
      ]),
      { name: "Microsoft Edge", command: "msedge" },
      { name: "Google Chrome", command: "chrome" },
    ];
  }

  return [
    { name: "Microsoft Edge", command: "microsoft-edge" },
    { name: "Google Chrome", command: "google-chrome" },
    { name: "Chromium", command: "chromium" },
    { name: "Chromium Browser", command: "chromium-browser" },
  ];
}

function existingApps(apps: Array<[string, string]>): BrowserTarget[] {
  return apps
    .filter(([, command]) => fs.existsSync(command))
    .map(([name, command]) => ({ name, command }));
}

async function launchInProfile(url: string, profileDir: string, cleanup: boolean): Promise<VdiffWindowLaunch> {
  const args = vdiffBrowserArgs(url, profileDir);
  const failures: string[] = [];
  for (const target of browserTargets()) {
    const result = await tryLaunch(target.command, args, cleanup ? profileDir : undefined);
    if (result.ok) {
      return { ...result, launcher: target.name };
    }
    failures.push(`${target.name}: ${result.error}`);
  }
  return {
    ok: false,
    error: failures.length > 0 ? failures.join("; ") : "no app-window launcher is configured for this platform",
  };
}

function tryLaunch(command: string, args: string[], cleanupDir: string | undefined): Promise<VdiffWindowLaunch> {
  return new Promise((resolve) => {
    let settled = false;
    const child = spawn(command, args, { stdio: "ignore" });
    const finish = (result: VdiffWindowLaunch): void => {
      if (settled) {
        return;
      }
      settled = true;
      resolve(result);
    };
    child.once("error", (err) => {
      cleanupProfile(cleanupDir);
      finish({ ok: false, error: err.message });
    });
    child.once("spawn", () => {
      // Detach the browser from our event loop: process lifetime is governed by
      // the server heartbeat, not by this child. A shared persistent profile can
      // keep the browser process alive across several vdiff windows, so holding
      // a reference here would hang the CLI after its own window is closed.
      child.unref();
      if (cleanupDir) {
        // Only the throwaway fallback profile is collected, and only when its
        // own child exits. The persistent profile is never deleted.
        child.once("exit", () => cleanupProfile(cleanupDir));
      }
      finish({ ok: true, pid: child.pid });
    });
  });
}

function cleanupProfile(profileDir: string | undefined): void {
  if (!profileDir) {
    return;
  }
  fs.rmSync(profileDir, { recursive: true, force: true });
}
