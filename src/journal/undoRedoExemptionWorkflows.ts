// Undo/redo exemptions must name a typed workflow from this closed set, and each
// workflow authorizes only the commands listed against it here. The
// human-readable reason on a manifest entry is documentation and never the
// exemption authority, so a local mutation cannot dodge cycle coverage by
// wording its reason to match a keyword. Admitting a new command to an exemption
// is therefore a deliberate, reviewable edit to this allowlist. The command sets
// are disjoint so every command maps to at most one workflow.
export const EXEMPTION_WORKFLOW_COMMANDS = {
  "client-update": ["update"],
  "merge-conflict": ["resolve", "continue", "abort", "merge", "repair"],
  network: ["pull", "push", "sync"],
  configuration: ["config", "hooks", "dev"],
  bootstrap: ["init", "connect", "clone", "uninit"],
  recovery: ["clean", "recovery", "unsubmit"],
  "reference-tag": ["label"],
  artifact: ["pack", "apply", "report"],
  sidequest: ["sidequest"],
} as const satisfies Record<string, readonly string[]>;

export type ExemptionWorkflow = keyof typeof EXEMPTION_WORKFLOW_COMMANDS;

export const EXEMPTION_WORKFLOWS = /* SAFETY: asserted as ExemptionWorkflow[]. */ Object.keys(EXEMPTION_WORKFLOW_COMMANDS) as ExemptionWorkflow[];

export function isExemptionWorkflow(name: string): name is ExemptionWorkflow {
  return Object.prototype.hasOwnProperty.call(EXEMPTION_WORKFLOW_COMMANDS, name);
}

export function exemptionWorkflowAllowsCommand(workflow: ExemptionWorkflow, command: string): boolean {
  return (/* SAFETY: asserted as readonly string[]. */ EXEMPTION_WORKFLOW_COMMANDS[workflow] as readonly string[]).includes(command);
}
