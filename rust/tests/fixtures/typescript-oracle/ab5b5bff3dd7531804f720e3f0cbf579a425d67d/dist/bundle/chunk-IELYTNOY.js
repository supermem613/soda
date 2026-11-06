import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ConfigResolver
} from "./chunk-IPXSZ7BA.js";
import {
  repoWorkspaceDir
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";

// src/sidequest/policy.ts
function sidequestsEnabledForRepo(ctx) {
  const enabled = new ConfigResolver({
    repoRoot: ctx.repoRoot,
    workspaceDir: ctx.workspaceDir ?? repoWorkspaceDir(ctx.repoRoot),
    homeDir: ctx.homeDir
  }).resolve("sidequest.enabled")?.value ?? "true";
  return enabled !== "false";
}
function assertSidequestsEnabledForRepo(ctx) {
  if (sidequestsEnabledForRepo(ctx)) {
    return;
  }
  throw new SodaError({
    sdMessage: "soda: sidequests are disabled in this repo.",
    hint: "Run 'sd config set sidequest.enabled true' to enable them.",
    detail: { enabled: false }
  });
}

export {
  sidequestsEnabledForRepo,
  assertSidequestsEnabledForRepo
};
