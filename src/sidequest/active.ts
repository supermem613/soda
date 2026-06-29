import path from "node:path";
import { mainGitDir } from "../git/head.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";

type SidequestRegistryEntry = {
  wtName?: string;
  repoRoot?: string;
  state?: string;
  stream?: string;
  name?: string;
};

export function activeSidequestFor(repoRoot: string, wtName: string, homeDir?: string): SidequestRegistryEntry | undefined {
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  const registry = readGlobalSidequests(homeDir) as { sidequests?: Record<string, SidequestRegistryEntry> };
  return Object.values(registry.sidequests ?? {}).find(
    (entry) =>
      entry.wtName === wtName &&
      entry.repoRoot === mainRepoRoot &&
      entry.state === "active",
  );
}
