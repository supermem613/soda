import { ConfigResolver } from "../config/resolver.js";
import { SodaError } from "../errors.js";
import { repoWorkspaceDir } from "../workspace/paths.js";

interface SidequestPolicyContext {
  repoRoot: string;
  homeDir: string;
  workspaceDir?: string;
}

export function sidequestsEnabledForRepo(ctx: SidequestPolicyContext): boolean {
  const enabled = new ConfigResolver({
    repoRoot: ctx.repoRoot,
    workspaceDir: ctx.workspaceDir ?? repoWorkspaceDir(ctx.repoRoot),
    homeDir: ctx.homeDir,
  }).resolve("sidequest.enabled")?.value ?? "true";
  return enabled !== "false";
}

export function assertSidequestsEnabledForRepo(ctx: SidequestPolicyContext): void {
  if (sidequestsEnabledForRepo(ctx)) {
    return;
  }
  throw new SodaError({
    sdMessage: "soda: sidequests are disabled in this repo.",
    hint: "Run 'sd config set sidequest.enabled true' to enable them.",
    detail: { enabled: false },
  });
}
