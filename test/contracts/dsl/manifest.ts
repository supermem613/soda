import {
  CALL_CATEGORIES,
  PARAMETER_ROLES,
  type CallCategory,
  type ParameterRole,
} from "./types.js";
import type { JsonObject } from "../../../src/domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../../../src/domain/runtime-type.js";

export interface ContractManifestContractSource {
  file: string;
  test: string;
}

export interface ContractManifestStepSource {
  file: string;
  line: number;
  evidence: string;
}

export interface ContractManifestParameter {
  name: string;
  role: ParameterRole;
  value: unknown;
}

export interface ContractManifestStep {
  id: string;
  category: CallCategory;
  source: ContractManifestStepSource;
  fixtureId: string;
  parameters: ContractManifestParameter[];
  facets: string[];
  dependsOn: string[];
  obligations: string[];
}

export interface ContractManifestContract {
  id: string;
  source: ContractManifestContractSource;
  steps: ContractManifestStep[];
}

export interface ContractManifest {
  schemaVersion: 1;
  contracts: ContractManifestContract[];
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function isCallCategory<TUnparsed>(value: TUnparsed): value is TUnparsed & CallCategory {
  if (!isRuntimeString(value)) {
    return false;
  }
  for (const category of CALL_CATEGORIES) {
    if (category === value) {
      return true;
    }
  }
  return false;
}

function isParameterRole<TUnparsed>(value: TUnparsed): value is TUnparsed & ParameterRole {
  if (!isRuntimeString(value)) {
    return false;
  }
  for (const role of PARAMETER_ROLES) {
    if (role === value) {
      return true;
    }
  }
  return false;
}

function requireIdentifier<TUnparsed>(value: TUnparsed, description: string): asserts value is TUnparsed & string {
  if (!isRuntimeString(value) || value.length === 0) {
    throw new TypeError(`${description} must be a non-empty string`);
  }
}

function validateContractSource<TUnparsed>(
  value: TUnparsed,
  contractId: string,
): asserts value is TUnparsed & ContractManifestContractSource {
  if (!isRecord(value)) {
    throw new TypeError(`source for manifest contract ${contractId} must be an object`);
  }
  requireIdentifier(value.file, `source file for manifest contract ${contractId}`);
  requireIdentifier(value.test, `source test for manifest contract ${contractId}`);
}

function validateStepSource<TUnparsed>(
  value: TUnparsed,
  stepId: string,
): asserts value is TUnparsed & ContractManifestStepSource {
  if (!isRecord(value)) {
    throw new TypeError(`source for manifest step ${stepId} must be an object`);
  }
  requireIdentifier(value.file, `source file for manifest step ${stepId}`);
  if (!isRuntimeNumber(value.line) || !Number.isInteger(value.line)) {
    throw new TypeError(`source line for manifest step ${stepId} must be an integer`);
  }
  if (!isRuntimeString(value.evidence) || value.evidence.length === 0) {
    throw new Error(`step ${stepId} requires source evidence`);
  }
}

function validateParameter<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ContractManifestParameter {
  if (!isRecord(value)) {
    throw new TypeError("manifest parameters must be objects");
  }
  requireIdentifier(value.name, "manifest parameter name");
  if (!isParameterRole(value.role)) {
    throw new Error(`invalid parameter role: ${String(value.role)}`);
  }
  if (!("value" in value)) {
    throw new TypeError("manifest parameters must include a value");
  }
}

function validateStep<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ContractManifestStep {
  if (!isRecord(value)) {
    throw new TypeError("manifest steps must be objects");
  }
  requireIdentifier(value.id, "manifest step id");
  if (!isCallCategory(value.category)) {
    throw new Error(`invalid step category: ${String(value.category)}`);
  }
  validateStepSource(value.source, value.id);
  requireIdentifier(value.fixtureId, `fixture id for manifest step ${value.id}`);
  if (!Array.isArray(value.parameters)) {
    throw new TypeError(`parameters for manifest step ${value.id} must be an array`);
  }
  for (const parameter of value.parameters) {
    validateParameter(parameter);
  }
  if (!Array.isArray(value.facets)) {
    throw new TypeError(`facets for manifest step ${value.id} must be an array`);
  }
  for (const facet of value.facets) {
    requireIdentifier(facet, `facet for manifest step ${value.id}`);
  }
  if (!Array.isArray(value.dependsOn)) {
    throw new TypeError(`dependencies for manifest step ${value.id} must be an array`);
  }
  for (const dependency of value.dependsOn) {
    requireIdentifier(dependency, `dependency for manifest step ${value.id}`);
  }
  if (!Array.isArray(value.obligations)) {
    throw new TypeError(`obligations for manifest step ${value.id} must be an array`);
  }
  for (const obligation of value.obligations) {
    requireIdentifier(obligation, `obligation for manifest step ${value.id}`);
  }
  if (value.category === "observation") {
    if (value.obligations.length === 0) {
      throw new Error(`observation step ${value.id} requires obligations`);
    }
    if (value.facets.length === 0) {
      throw new Error(`observation step ${value.id} requires facets`);
    }
  }
}

function validateContract<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ContractManifestContract {
  if (!isRecord(value)) {
    throw new TypeError("manifest contracts must be objects");
  }
  requireIdentifier(value.id, "manifest contract id");
  validateContractSource(value.source, value.id);
  if (!Array.isArray(value.steps)) {
    throw new TypeError(`steps for manifest contract ${value.id} must be an array`);
  }
  const steps: ContractManifestStep[] = [];
  for (const rawStep of value.steps) {
    validateStep(rawStep);
    steps.push(rawStep);
  }

  const stepIds = new Set<string>();
  for (const step of steps) {
    if (stepIds.has(step.id)) {
      throw new Error(`duplicate step id: ${step.id}`);
    }
    stepIds.add(step.id);
  }
  for (const step of steps) {
    for (const dependency of step.dependsOn) {
      if (!stepIds.has(dependency)) {
        throw new Error(
          `step ${step.id} depends on missing step ${dependency}`,
        );
      }
    }
  }
}

export function validateContractManifest(manifest: ContractManifest): ContractManifest {
  if (!isRecord(manifest)) {
    throw new TypeError("contract manifest must be an object");
  }
  if (manifest.schemaVersion !== 1) {
    throw new Error("contract manifest schemaVersion must be 1");
  }
  if (!Array.isArray(manifest.contracts)) {
    throw new TypeError("contract manifest contracts must be an array");
  }

  const contractIds = new Set<string>();
  for (const contract of manifest.contracts) {
    validateContract(contract);
    if (contractIds.has(contract.id)) {
      throw new Error(`duplicate contract id: ${contract.id}`);
    }
    contractIds.add(contract.id);
  }
  return manifest;
}
