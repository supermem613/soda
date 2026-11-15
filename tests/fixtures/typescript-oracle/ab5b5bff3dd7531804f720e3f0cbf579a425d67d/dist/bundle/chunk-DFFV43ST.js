import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  revParse
} from "./chunk-EV4QPXXP.js";

// src/workspace/remoteTip.ts
function resolveBindingRemoteTip(repoRoot, binding) {
  if (!binding?.remoteBranch) {
    return null;
  }
  const remote = binding.remote ?? "origin";
  const tracked = revParse(`refs/remotes/${remote}/${binding.remoteBranch}`, repoRoot);
  if (tracked) {
    return tracked;
  }
  return binding.pr?.lastSeenRemoteTip ?? binding.lastPushedTip ?? null;
}

export {
  resolveBindingRemoteTip
};
