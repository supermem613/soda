import {
  validateContractManifest,
  type ContractManifestContract,
} from "./manifest.js";
import { withContractCallProvenance } from "../../support/contractCoverage.js";
import { isRuntimeFunction } from "../../../src/domain/runtime-type.js";

export type ManifestStepHandler = () => void | Promise<void>;
export type ManifestStepHandlers = Record<string, ManifestStepHandler>;

export async function runManifestContract(
  contract: ContractManifestContract,
  handlers: ManifestStepHandlers,
  options: { reviewer: string },
): Promise<string[]> {
  validateContractManifest({ schemaVersion: 1, contracts: [contract] });

  const stepIds = contract.steps.map((step) => step.id);
  const handlerIds = Object.keys(handlers);
  const expectedIds = new Set(stepIds);
  const actualIds = new Set(handlerIds);

  if (
    handlerIds.length !== stepIds.length ||
    handlerIds.some((id) => !expectedIds.has(id)) ||
    stepIds.some((id) => !actualIds.has(id))
  ) {
    throw new Error("handlers must contain exactly one handler for each manifest step");
  }

  for (const step of contract.steps) {
    if (!isRuntimeFunction(handlers[step.id])) {
      throw new TypeError(`handler for manifest step ${step.id} must be a function`);
    }
  }

  const completed = new Set<string>();
  for (const step of contract.steps) {
    for (const dependency of step.dependsOn) {
      if (!completed.has(dependency)) {
        throw new Error(
          `manifest step ${step.id} depends on incomplete step ${dependency}`,
        );
      }
    }

    await withContractCallProvenance(
      {
        contractId: contract.id,
        stepId: step.id,
        obligationId: `${contract.id}:${step.id}`,
        reviewer: options.reviewer,
      },
      () => handlers[step.id](),
    );
    completed.add(step.id);
  }

  return [...completed];
}
