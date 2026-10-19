import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  pal
} from "./chunk-EV4QPXXP.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";

// src/commands/stagedIndex.ts
import path from "node:path";
function normalizePath(value) {
  return path.posix.normalize(value.replace(/\\/g, "/"));
}
function stagedIndexPaths(repoRoot) {
  const diff = pal.index.stagedNames(repoRoot);
  const entries = diff.stdout.split("\0");
  const staged = /* @__PURE__ */ new Set();
  for (const entry of entries) {
    if (!entry) {
      continue;
    }
    staged.add(normalizePath(entry));
  }
  return staged;
}
function assertPathNotStaged(depot, rel, stagedPaths) {
  if (stagedPaths.has(normalizePath(rel))) {
    throw new SodaError({
      sdMessage: `${depot} - has staged changes in the git index.`,
      hint: `git reset HEAD ${rel} first.`
    });
  }
}
function assertNoStagedIndexChange(depot, rel, repoRoot) {
  assertPathNotStaged(depot, rel, stagedIndexPaths(repoRoot));
}

export {
  stagedIndexPaths,
  assertPathNotStaged,
  assertNoStagedIndexChange
};
