import {
  CALL_CATEGORIES,
  PARAMETER_ROLES,
  type CallCategory,
  type ContractDefinition,
  type ContractObligation,
  type ContractParameter,
  type ContractStep,
  type ParameterRole,
} from "./types.js";
import type { JsonObject } from "../../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../../../src/domain/runtime-type.js";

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

function validateParameter<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ContractParameter {
  if (!isRecord(value)) {
    throw new TypeError("contract parameters must be objects");
  }
  requireIdentifier(value.name, "parameter name");
  if (!isParameterRole(value.role)) {
    throw new Error(`unknown parameter role: ${String(value.role)}`);
  }
  if (!("value" in value)) {
    throw new TypeError("contract parameters must include a value");
  }
}

function validateStep<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ContractStep {
  if (!isRecord(value)) {
    throw new TypeError("contract steps must be objects");
  }
  requireIdentifier(value.id, "step id");
  if (!Array.isArray(value.calls)) {
    throw new TypeError(`calls for step ${value.id} must be an array`);
  }
  for (const call of value.calls) {
    if (!isRecord(call)) {
      throw new TypeError(`calls for step ${value.id} must be objects`);
    }
    if (!isCallCategory(call.category)) {
      throw new Error(`unknown call category: ${String(call.category)}`);
    }
    if (!Array.isArray(call.parameters)) {
      throw new TypeError(`parameters for step ${value.id} must be an array`);
    }
    for (const parameter of call.parameters) {
      validateParameter(parameter);
    }
  }
  if (!Array.isArray(value.dependsOn)) {
    throw new TypeError(`dependencies for step ${value.id} must be an array`);
  }
  for (const dependency of value.dependsOn) {
    requireIdentifier(dependency, `dependency for step ${value.id}`);
  }
}

function validateObligation<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ContractObligation {
  if (!isRecord(value)) {
    throw new TypeError("contract obligations must be objects");
  }
  requireIdentifier(value.id, "obligation id");
  requireIdentifier(value.stepId, "obligation stepId");
  if (!isRuntimeString(value.description)) {
    throw new TypeError(`description for obligation ${value.id} must be a string`);
  }
}

function ensureUniqueIds(definition: ContractDefinition): void {
  const ids = new Set<string>();
  const add = (id: string): void => {
    if (ids.has(id)) {
      throw new Error("unique contract, step, and obligation ids are required");
    }
    ids.add(id);
  };

  add(definition.id);
  for (const step of definition.steps) {
    add(step.id);
  }
  for (const obligation of definition.obligations) {
    add(obligation.id);
  }
}

export function defineContract(definition: ContractDefinition): ContractDefinition {
  if (!isRecord(definition)) {
    throw new TypeError("contract definition must be an object");
  }
  requireIdentifier(definition.id, "contract id");
  if (!Array.isArray(definition.steps)) {
    throw new TypeError("contract steps must be an array");
  }
  if (!Array.isArray(definition.obligations)) {
    throw new TypeError("contract obligations must be an array");
  }

  for (const step of definition.steps) {
    validateStep(step);
  }
  for (const obligation of definition.obligations) {
    validateObligation(obligation);
  }

  ensureUniqueIds(definition);

  const stepIds = new Set(definition.steps.map((step) => step.id));
  for (const step of definition.steps) {
    for (const dependency of step.dependsOn) {
      if (!stepIds.has(dependency)) {
        throw new Error(`unknown dependency: ${dependency}`);
      }
    }
  }
  for (const obligation of definition.obligations) {
    if (!stepIds.has(obligation.stepId)) {
      throw new Error(`unknown obligation stepId: ${obligation.stepId}`);
    }
  }

  return definition;
}
