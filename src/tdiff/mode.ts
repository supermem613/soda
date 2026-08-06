export type TdiffMode = "interactive" | "read-only-text" | "reject-mutation";

export interface TdiffModeInput {
  inputIsTty: boolean;
  outputIsTty: boolean;
  mutating: boolean;
}

export function determineTdiffMode(input: TdiffModeInput): TdiffMode {
  if (input.inputIsTty && input.outputIsTty) {
    return "interactive";
  }
  return input.mutating ? "reject-mutation" : "read-only-text";
}

export function assertTdiffMutationAllowed(mode: TdiffMode): void {
  if (mode !== "interactive") {
    throw new Error("tdiff mutation actions require an interactive terminal");
  }
}
