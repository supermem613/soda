import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  DEFAULT_STREAM,
  readStreams
} from "./chunk-EV4QPXXP.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";

// src/workspace/streamIdentity.ts
function normalizeBranchRef(ref) {
  if (!ref) {
    return null;
  }
  return ref.startsWith("refs/heads/") ? ref.slice("refs/heads/".length) : ref;
}
function makeDiagnostic(kind, message) {
  return { kind, message };
}
function resolveStreamIdentity(repoRoot, workspaceDir, wtName, options = {}) {
  const worktreeName = wtName ?? "main";
  const state = readStreams(workspaceDir, {
    wtName: worktreeName,
    ensureDefaultStream: options.ensureDefaultStream ?? false,
    migrate: options.migrate ?? true
  });
  const head = readHeadDirect(repoRoot);
  const hasCurrentPointer = Object.prototype.hasOwnProperty.call(state.current, worktreeName);
  const currentStreamName = hasCurrentPointer ? state.current[worktreeName] ?? DEFAULT_STREAM : DEFAULT_STREAM;
  const hasStreamEntry = Boolean(state.streams[currentStreamName]);
  const isDefaultStream = currentStreamName === DEFAULT_STREAM;
  const attachedBranchRef = head.ref ?? null;
  const diagnostics = [];
  if (!hasCurrentPointer) {
    diagnostics.push(makeDiagnostic("missing-current-pointer", `workspace stream current binding for worktree ${worktreeName} is missing`));
  }
  if (!hasStreamEntry) {
    diagnostics.push(makeDiagnostic("missing-stream-entry", `workspace stream entry ${currentStreamName} is missing`));
  }
  if (isDefaultStream && !state.defaultBranch) {
    diagnostics.push(makeDiagnostic("missing-default-binding", `default stream binding is missing`));
  }
  if (isDefaultStream && !attachedBranchRef) {
    diagnostics.push(makeDiagnostic("detached-head", `default stream is attached to a detached HEAD`));
  }
  if (isDefaultStream && state.defaultBranch && attachedBranchRef) {
    const storedBranch = normalizeBranchRef(state.defaultBranch);
    const attachedBranch = normalizeBranchRef(attachedBranchRef);
    if (storedBranch && attachedBranch && storedBranch !== attachedBranch) {
      diagnostics.push(makeDiagnostic("branch-upstream-mismatch", `default stream binding ${storedBranch} diverges from attached branch ${attachedBranch}`));
    }
  }
  if (!isDefaultStream && attachedBranchRef) {
    const attachedBranch = normalizeBranchRef(attachedBranchRef);
    diagnostics.push(
      makeDiagnostic(
        "named-stream-attached-head",
        `stream ${currentStreamName} is a named stream but HEAD is attached to branch ${attachedBranch}; named streams require a detached HEAD`
      )
    );
  }
  const binding = {
    kind: isDefaultStream ? "default" : "named-stream",
    streamName: currentStreamName,
    branchRef: isDefaultStream ? state.defaultBranch ?? null : null
  };
  return {
    currentStreamName,
    currentStream: currentStreamName,
    streamName: currentStreamName,
    canonicalLabel: currentStreamName === DEFAULT_STREAM ? DEFAULT_STREAM : currentStreamName,
    storageKey: currentStreamName,
    binding,
    attachedBranchRef,
    attachedRef: attachedBranchRef,
    diagnostics
  };
}

export {
  resolveStreamIdentity
};
