import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { profileDir } from "../../src/config/paths.js";
import { listPersistentStoreDescriptors } from "../../src/workspace/persistentStores.js";
import type { PersistentStoreContext } from "../../src/workspace/schemaRegistry.js";
import * as doctorAudit from "../../src/doctor/audit.js";

function deriveRegistryStructuralCanonicalDirectoryBasenames(scope: "profile" | "workspace"): string[] {
  const ctx: PersistentStoreContext = {
    workspaceDir: "/tmp/workspace",
    repoRoot: "/tmp/repo",
    homeDir: "/tmp/home",
  };
  const root = scope === "profile" ? profileDir("/tmp/home") : "/tmp/workspace";

  const basenames = new Set<string>();
  for (const descriptor of listPersistentStoreDescriptors()) {
    if (descriptor.scope !== scope) {
      continue;
    }
    const resolvedPaths = /* SAFETY: asserted as string[]. */ descriptor.resolvePaths(ctx) as string[];
    for (const resolvedPath of resolvedPaths) {
      if (!resolvedPath) {
        continue;
      }
      const resolved = path.resolve(resolvedPath);
      const relative = path.relative(root, resolved);
      if (!relative || relative === "." || relative.startsWith("..") || path.isAbsolute(relative)) {
        continue;
      }
      const [topLevelDir] = relative.split(path.sep);
      if (topLevelDir && topLevelDir !== ".") {
        basenames.add(topLevelDir);
      }
    }
  }

  return [...basenames].sort();
}

describe("doctor structural audit", () => {
  it("profile and repo structural audit canonical directories match registry policy", () => {
    const registryProfileCanonicalDirs = deriveRegistryStructuralCanonicalDirectoryBasenames("profile");
    const registryRepoCanonicalDirs = deriveRegistryStructuralCanonicalDirectoryBasenames("workspace");

    assert.deepEqual([...doctorAudit.profileStructuralCanonicalDirs("/tmp/home")].sort(), registryProfileCanonicalDirs);
    assert.deepEqual([...doctorAudit.repoStructuralCanonicalDirs("/tmp/workspace", "/tmp/repo", "/tmp/home")].sort(), registryRepoCanonicalDirs);
  });
});
