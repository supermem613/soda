import { parseEnvelope, parseSchemaSummary } from "./envelope.ts";
import { classifyEnvelopeFailure, malformedFailure } from "./failures.ts";
import { createProcessRunner } from "./processRunner.ts";
import { commandFor, resolveExecutable } from "./resolveExecutable.ts";
import type {
  ProcessRunner,
  SchemaSummary,
  SdClient,
  SdClientOptions,
  SdDiagnostics,
  SdFailure,
  SdResult,
  StatusSummary,
} from "./types.ts";

const REQUIRED_COMMANDS = ["status", "submit", "sync"];

function diagnostics(executable: string, args: string[], raw = ""): SdDiagnostics {
  return { executable, args, rawFirstLine: raw.split(/\r?\n/, 1)[0] ?? "" };
}

function spawnFailure(display: string, error: Error, detail: string): SdFailure {
  return {
    kind: "setup",
    message: `Cannot start ${display}: ${error.message}. Configure a full path because the host process may not inherit terminal PATH.`,
    detail: detail.split(/\r?\n/, 1)[0] ?? "",
  };
}

export function hasDefaultChangelistWorkToSubmit(
  summary: StatusSummary,
): boolean {
  return summary.defaultOpened > 0 &&
    !summary.blockedSubmit?.includes("default");
}

export function createSdClient(options: SdClientOptions): SdClient {
  const runner: ProcessRunner = options.runner ?? createProcessRunner();

  async function invoke<T>(args: string[]): Promise<SdResult<T>> {
    const resolved = resolveExecutable(options);
    if (!resolved.ok) {
      return { ok: false, failure: resolved.failure, diagnostics: diagnostics(options.executable ?? "sd", args) };
    }
    const command = commandFor(resolved.data, args, options.cwd);
    const output = await runner(command);
    const detail = output.stdout || output.stderr || output.error?.message || "";
    const meta = diagnostics(resolved.data.display, args, detail);
    if (output.error) {
      return {
        ok: false,
        failure: spawnFailure(resolved.data.display, output.error, detail),
        diagnostics: meta,
      };
    }
    const parsed = parseEnvelope<T>(output.stdout);
    if (!parsed.ok) {
      return { ok: false, failure: parsed.failure, diagnostics: meta };
    }
    if (!parsed.data.ok) {
      return { ok: false, failure: classifyEnvelopeFailure(parsed.data.error, detail), diagnostics: meta };
    }
    return { ok: true, data: parsed.data.data, diagnostics: meta };
  }

  return {
    async checkCapabilities() {
      const resolved = resolveExecutable(options);
      if (!resolved.ok) {
        return { ok: false, failure: resolved.failure, diagnostics: diagnostics(options.executable ?? "sd", ["schema", "-s"]) };
      }
      const args = ["schema", "-s"];
      const output = await runner(commandFor(resolved.data, args, options.cwd));
      const detail = output.stdout || output.stderr || output.error?.message || "";
      const meta = diagnostics(resolved.data.display, args, detail);
      if (output.error) {
        return {
          ok: false,
          failure: spawnFailure(resolved.data.display, output.error, detail),
          diagnostics: meta,
        };
      }
      const parsed = parseSchemaSummary(output.stdout);
      if (!parsed.ok) return { ok: false, failure: parsed.failure, diagnostics: meta };
      if (parsed.data.schemaVersion !== 2) {
        return {
          ok: false,
          failure: { kind: "version", message: `Expected 2 but observed ${parsed.data.schemaVersion} for schemaVersion.`, detail: meta.rawFirstLine },
          diagnostics: meta,
        };
      }
      const commands = new Set(parsed.data.commandPaths.map((parts) => parts.join(" ")));
      const missing = REQUIRED_COMMANDS.find((command) => !commands.has(command));
      if (missing) {
        return {
          ok: false,
          failure: { kind: "version", message: `Installed sd is missing required command ${missing}.`, detail: meta.rawFirstLine },
          diagnostics: meta,
        };
      }
      return { ok: true, data: { cliVersion: parsed.data.cliVersion }, diagnostics: meta };
    },

    async status() {
      const result = await invoke<{ summary: StatusSummary }>(["status", "-s"]);
      if (!result.ok) return result;
      const summary = result.data.summary;
      if (!summary || typeof summary.clean !== "boolean") {
        return { ok: false, failure: malformedFailure("status summary is missing", ""), diagnostics: result.diagnostics };
      }
      return {
        ok: true,
        data: {
          ...summary,
          hasWorkToSubmit: hasDefaultChangelistWorkToSubmit(summary),
        },
        diagnostics: result.diagnostics,
      };
    },

    async submit(description: string) {
      if (!description.trim()) {
        return {
          ok: false,
          failure: { kind: "blocked", message: "A non-empty submit description is required.", detail: "" },
          diagnostics: diagnostics(options.executable ?? "sd", ["submit"]),
        };
      }
      return invoke(["submit", "-d", description]);
    },

    async sync() {
      return invoke(["sync"]);
    },
  };
}

export type { ProcessCommand, ProcessOutput, ProcessRunner, SdClientOptions } from "./types.ts";
