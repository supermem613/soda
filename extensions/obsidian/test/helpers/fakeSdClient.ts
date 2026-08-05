import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { hasDefaultChangelistWorkToSubmit } from "../../src/sd/client.ts";
import type {
  SdClient,
  SdFailure,
  SdResult,
  StatusSummary,
} from "../../src/sd/types.ts";

const fixture = JSON.parse(
  fs.readFileSync(
    path.join(
      path.dirname(fileURLToPath(import.meta.url)),
      "..",
      "fixtures",
      "sd-status-summary.recorded.json",
    ),
    "utf8",
  ),
);

const diagnostics = {
  executable: "C:\\tools\\sd.cmd",
  args: [],
  rawFirstLine: "",
};

function success<T>(data: T): SdResult<T> {
  return { ok: true, data, diagnostics };
}

function failure(value: SdFailure): SdResult<never> {
  return { ok: false, failure: value, diagnostics };
}

export function createFakeSdClient(options: {
  status?: Partial<StatusSummary>;
  submitFailure?: SdFailure;
  syncFailure?: SdFailure;
  holdSubmit?: boolean;
} = {}) {
  const calls: string[] = [];
  let activeMutations = 0;
  let maxActiveMutations = 0;
  let releaseSubmit = () => {};
  let markSubmitStarted = () => {};
  const submitGate = new Promise<void>((resolve) => {
    releaseSubmit = resolve;
  });
  const submitStarted = new Promise<void>((resolve) => {
    markSubmitStarted = resolve;
  });

  const client: SdClient = {
    async checkCapabilities() {
      calls.push("capabilities");
      return success({ cliVersion: "0.41.3" });
    },
    async status() {
      calls.push("status");
      const base = structuredClone(fixture.data.summary);
      const summary = { ...base, ...options.status };
      return success({
        ...summary,
        hasWorkToSubmit: hasDefaultChangelistWorkToSubmit(summary),
      });
    },
    async submit(description: string) {
      calls.push(`submit:${description}`);
      activeMutations += 1;
      maxActiveMutations = Math.max(maxActiveMutations, activeMutations);
      markSubmitStarted();
      if (options.holdSubmit) await submitGate;
      activeMutations -= 1;
      return options.submitFailure ? failure(options.submitFailure) : success({});
    },
    async sync() {
      calls.push("sync");
      activeMutations += 1;
      maxActiveMutations = Math.max(maxActiveMutations, activeMutations);
      activeMutations -= 1;
      return options.syncFailure ? failure(options.syncFailure) : success({});
    },
  };

  return {
    calls,
    client,
    submitStarted,
    releaseSubmit,
    maxActiveMutations: () => maxActiveMutations,
  };
}
