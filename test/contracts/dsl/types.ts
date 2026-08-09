export const CALL_CATEGORIES = ["setup", "product", "asserted", "observation"] as const;

export type CallCategory = (typeof CALL_CATEGORIES)[number];

export const PARAMETER_ROLES = ["incidental", "generated", "semantic", "facet"] as const;

export type ParameterRole = (typeof PARAMETER_ROLES)[number];

export interface ContractParameter {
  name: string;
  role: ParameterRole;
  value: unknown;
}

export interface ContractCall {
  category: CallCategory;
  parameters: ContractParameter[];
}

export interface ContractStep {
  id: string;
  calls: ContractCall[];
  dependsOn: string[];
}

export interface ContractObligation {
  id: string;
  stepId: string;
  description: string;
}

export interface ContractDefinition {
  id: string;
  steps: ContractStep[];
  obligations: ContractObligation[];
}
