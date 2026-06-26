import { join } from "node:path";

/**
 * The blackbox log lives under the per-repo soda workspace (`<repo>/.sd/blackbox`).
 * `.sd/` is already excluded from the target git repo, so the recorder keeps soda's
 * zero-footprint contract. Shared by the capture path (writer) and the
 * `sd blackbox` read verbs so they never disagree on the location.
 */
export function blackboxDir(workspaceDir: string): string {
  return join(workspaceDir, "blackbox");
}
