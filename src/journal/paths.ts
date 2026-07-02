import { fs } from "../platform/hostFs.js";
import path from "node:path";

/**
 * The journal log lives under the per-repo soda workspace (`<repo>/.sd/journal`).
 * `.sd/` is already excluded from the target git repo, so the recorder keeps soda's
 * zero-footprint contract. Shared by the capture path (writer) and the
 * `sd journal` read verbs so they never disagree on the location.
 */
export function journalDir(workspaceDir: string): string {
  const journalRoot = path.join(workspaceDir, "journal");
  fs.mkdirSync(journalRoot, { recursive: true });
  return journalRoot;
}
