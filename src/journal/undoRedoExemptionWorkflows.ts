// Enforce a closed set of documented non-local workflow names for undo/redo exemptions so a local mutation cannot self-exempt with vague wording.

const documentedWorkflows = [
  { name: 'network', patterns: [/network/i] },
  { name: 'bootstrap', patterns: [/bootstrap/i, /repository initialization/i, /repository connection/i, /repository cloning/i, /tears down the repo/i, /repo workspace/i] },
  { name: 'sidequest', patterns: [/sidequest/i] },
  { name: 'merge-conflict', patterns: [/merge-conflict/i, /merge operations/i, /conflict/i] },
  { name: 'recovery', patterns: [/recovery/i] },
  { name: 'configuration', patterns: [/configuration/i, /\bconfig\b/i, /git hook/i, /hooks/i] },
  { name: 'artifact', patterns: [/artifact/i, /\.dpk/i, /diagnostic artifacts/i] },
  { name: 'reference-tag', patterns: [/\btag\b/i, /tags\b/i, /reference/i] },
  { name: 'client-update', patterns: [/self-update/i, /rebuilds the client/i] },
] as const;

export function classifyExemptionReason(reason: string): string | null {
  const normalizedReason = reason?.trim();

  if (!normalizedReason) {
    return null;
  }

  for (const workflow of documentedWorkflows) {
    if (workflow.patterns.some((pattern) => pattern.test(normalizedReason))) {
      return workflow.name;
    }
  }

  return null;
}
