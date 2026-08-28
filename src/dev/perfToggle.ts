import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { repoWorkspaceDir, ensureDir } from "../workspace/paths.js";

// Marker persisted under <repo>/.sd/dev/perf.json. Presence with enabled:true
// means every sd command in this repo captures a perf breakdown. Read on a hot
// path, so it must never throw: an unreadable or absent marker means disabled.
export function perfTogglePath(workspaceDir: string): string {
  return path.join(workspaceDir, "dev", "perf.json");
}

export function readPerfToggle(repoRoot: string): boolean {
  try {
    const markerPath = perfTogglePath(repoWorkspaceDir(repoRoot));
    if (!fs.existsSync(markerPath)) {
      return false;
    }
    const parsed = /* SAFETY: asserted as { enabled?: boolean }. */ JSON.parse(fs.readFileSync(markerPath, "utf8")) as { enabled?: boolean };
    return parsed.enabled === true;
  } catch {
    return false;
  }
}

export function writePerfToggle(repoRoot: string, enabled: boolean): boolean {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const markerPath = perfTogglePath(workspaceDir);
  if (!enabled) {
    try {
      fs.rmSync(markerPath, { force: true });
    } catch {
      /* already absent */
    }
    return false;
  }
  ensureDir(path.dirname(markerPath));
  fs.writeFileSync(markerPath, JSON.stringify({ version: 1, enabled: true }, null, 2), "utf8");
  return true;
}
