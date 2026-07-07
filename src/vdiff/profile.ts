import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { profileDir } from "../config/paths.js";

// The vdiff app window runs in a dedicated, persistent browser profile so the
// browser's first-run / sign-in / sync experience runs at most once and the
// browser warm-starts on every later launch. It lives under the user-scoped
// soda dir and, unlike the old per-launch temp profile, is never auto-deleted.
// Treat it like ~/.gitconfig: user-owned, persistent, recreated only when it is
// found to be locked or corrupt.
export function vdiffBrowserProfileDir(homeDir?: string): string {
  return path.join(profileDir(homeDir), "vdiff", "browser-profile");
}

export function ensureVdiffBrowserProfileDir(homeDir?: string): string {
  const dir = vdiffBrowserProfileDir(homeDir);
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

// Best-effort recreate of a profile that failed to launch (e.g. a stale
// SingletonLock or a corrupt profile blocking startup). The directory is
// removed and recreated empty so the next launch onboards a clean profile.
// An active profile is preserved so a concurrently running session keeps its
// existing profile directory intact.
export function recreateVdiffBrowserProfile(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
  if (fs.existsSync(path.join(dir, ".active"))) {
    return;
  }
  try {
    fs.rmSync(dir, { recursive: true, force: true });
  } catch {
    // The profile may be held open; the retry will surface the real error.
  }
  fs.mkdirSync(dir, { recursive: true });
}
