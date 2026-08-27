import path from "node:path";
import { tmpdir } from "node:os";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { fs } from "../../src/platform/hostFs.js";
import { readArchive } from "../../src/pack/zip.js";
import { TestRepo } from "./harness.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

function parseCatalog(stdout: string): { commands?: unknown[] } {
  const parsed = /* SAFETY: asserted as { commands?: unknown[] }. */ JSON.parse(stdout) as { commands?: unknown[] };
  return parsed;
}

function isUnknownCommandEnvelope(result: { stdout: string; stderr: string }): boolean {
  try {
    const parsed = /* SAFETY: asserted as { ok?: boolean; error?: string; hint?: string }. */ JSON.parse(result.stdout) as { ok?: boolean; error?: string; hint?: string };
    return parsed.ok === false && isRuntimeString(parsed.error) && /unknown command/i.test(parsed.error);
  } catch {
    return false;
  }
}

describe("report command surface", () => {
  it("registers report create and report inspect in the schema", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const result = await repo.runSd(["schema", "report"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);

      const catalog = parseCatalog(result.stdout);
      const specs = Array.isArray(catalog.commands) ? catalog.commands : [];
      assert.ok(Array.isArray(specs), `expected schema catalog array, got ${JSON.stringify(catalog)}`);

      const paths = specs.map((spec) => (/* SAFETY: asserted as { path?: unknown }. */ spec as { path?: unknown }).path);
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 1 && path[0] === "report"),
        `missing report schema entry: ${JSON.stringify(paths)}`,
      );
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 2 && path[0] === "report" && path[1] === "inspect"),
        `missing report inspect schema entry: ${JSON.stringify(paths)}`,
      );
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 2 && path[0] === "report" && path[1] === "create"),
        `missing report create schema entry: ${JSON.stringify(paths)}`,
      );
    } finally {
      repo.destroy();
    }
  });

  it("routes report create as a known command", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const result = await repo.runSd(["report", "create"]);
      assert.equal(result.status, 0, `expected report routing to succeed, got status ${result.status}: ${result.stdout}\n${result.stderr}`);
      assert.equal(
        isUnknownCommandEnvelope(result),
        false,
        `expected report routing to succeed, got unknown-command envelope: ${result.stdout}\n${result.stderr}`,
      );
    } finally {
      repo.destroy();
    }
  });

  it("writes a diagnostic archive bundle for report create in temp", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    let archivePath: string | undefined;
    try {
      const journalResult = await repo.runSd(["status"]);
      assert.equal(journalResult.status, 0, journalResult.stderr || journalResult.stdout);

      const result = await repo.runSd(["report", "create"]);
      assert.equal(result.status, 0, `expected report archive command to succeed, got status ${result.status}: ${result.stdout}\n${result.stderr}`);

      const envelope = /* SAFETY: asserted as { data?: { path?: unknown }; path?: unknown }. */ JSON.parse(result.stdout) as { data?: { path?: unknown }; path?: unknown };
      const payload = /* SAFETY: asserted as { path?: unknown }. */ (envelope.data && isObjectOrNull(envelope.data) ? envelope.data : envelope) as { path?: unknown };
      assert.equal(runtimeTypeName(payload.path), "string", `expected report payload to include generated path, got ${result.stdout}`);
      archivePath = /* SAFETY: asserted as string. */ payload.path as string;
      assert.equal(path.dirname(archivePath), tmpdir(), `expected report archive in temp, got ${archivePath}`);
      assert.match(path.basename(archivePath), /^soda-report-.+-\d{4}-\d{2}-\d{2}T.+Z-\d+\.zip$/);

      assert.equal(fs.existsSync(archivePath), true, `expected report archive to exist at ${archivePath}`);

      const archive = await readArchive(archivePath);
      const entries = [...archive.keys()];
      assert.ok(entries.includes("manifest.json"), `missing manifest.json in ${entries.join(", ")}`);
      assert.ok(entries.some((entry) => entry.startsWith("journal/")), `missing journal/ entry in ${entries.join(", ")}`);

      const manifestRaw = archive.get("manifest.json");
      assert.ok(manifestRaw, "expected manifest.json bytes in archive");
      const manifest = /* SAFETY: asserted as { kind?: unknown; version?: unknown; command?: unknown; repository?: unknown; worktree?: unknown; entries?: unknown; }. */ JSON.parse(manifestRaw.toString("utf8")) as {
        kind?: unknown;
        version?: unknown;
        command?: unknown;
        repository?: unknown;
        worktree?: unknown;
        entries?: unknown;
      };

      assert.equal(manifest.kind, "soda-report");
      assert.equal(manifest.version, 1);
      assert.equal(manifest.command, "report");
      assert.equal(runtimeTypeName(manifest.repository), "string");
      assert.ok((/* SAFETY: asserted as string. */ manifest.repository as string).length > 0);
      assert.equal(runtimeTypeName(manifest.worktree), "string");
      assert.ok((/* SAFETY: asserted as string. */ manifest.worktree as string).length > 0);
      assert.ok(Array.isArray(manifest.entries));
      assert.ok((/* SAFETY: asserted as unknown[]. */ manifest.entries as unknown[]).length > 0);
    } finally {
      if (archivePath && fs.existsSync(archivePath)) {
        fs.unlinkSync(archivePath);
      }
      repo.destroy();
    }
  });

  it("reads a report archive and returns a structured inspect summary", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    let archivePath: string | undefined;
    try {
      const journalResult = await repo.runSd(["status"]);
      assert.equal(journalResult.status, 0, journalResult.stderr || journalResult.stdout);

      const writeResult = await repo.runSd(["report", "create"]);
      assert.equal(writeResult.status, 0, `expected report archive command to succeed, got status ${writeResult.status}: ${writeResult.stdout}\n${writeResult.stderr}`);
      const writeEnvelope = /* SAFETY: asserted as { data?: { path?: unknown }; path?: unknown }. */ JSON.parse(writeResult.stdout) as { data?: { path?: unknown }; path?: unknown };
      const writePayload = /* SAFETY: asserted as { path?: unknown }. */ (writeEnvelope.data && isObjectOrNull(writeEnvelope.data) ? writeEnvelope.data : writeEnvelope) as { path?: unknown };
      assert.equal(runtimeTypeName(writePayload.path), "string", `expected report payload to include generated path, got ${writeResult.stdout}`);
      archivePath = /* SAFETY: asserted as string. */ writePayload.path as string;

      const result = await repo.runSd(["report", "inspect", archivePath]);
      assert.equal(result.status, 0, `expected report inspect command to succeed, got status ${result.status}: ${result.stdout}\n${result.stderr}`);

      const envelope = /* SAFETY: asserted as { data?: unknown }. */ JSON.parse(result.stdout) as { data?: unknown };
      const payload = /* SAFETY: asserted as { archivePath?: unknown; manifest?: { kind?: unknown; version?: unknown; command?: unknown }; entryCount?: unknown; entries?: unknown[]; journalEntryCount?: unknown; journalEntrySummary?: unknown; }. */ (envelope.data && isObjectOrNull(envelope.data) ? envelope.data : envelope) as {
        archivePath?: unknown;
        manifest?: { kind?: unknown; version?: unknown; command?: unknown };
        entryCount?: unknown;
        entries?: unknown[];
        journalEntryCount?: unknown;
        journalEntrySummary?: unknown;
      };

      assert.equal(payload.archivePath, archivePath, `expected inspect payload to report ${archivePath}, got ${result.stdout}`);
      assert.ok(payload.manifest, "expected inspect payload to include manifest metadata");
      assert.equal(payload.manifest?.kind, "soda-report");
      assert.equal(payload.manifest?.version, 1);
      assert.equal(payload.manifest?.command, "report");
      assert.ok(Array.isArray(payload.entries), "expected inspect payload to include an entry list");
      assert.ok((/* SAFETY: asserted as unknown[]. */ payload.entries as unknown[]).length > 0, "expected inspect payload to include at least one archive entry");
      assert.ok(
        (isRuntimeNumber(payload.entryCount) && (/* SAFETY: asserted as number. */ payload.entryCount as number) > 0) ||
          (Array.isArray(payload.entries) && (/* SAFETY: asserted as unknown[]. */ payload.entries as unknown[]).length > 0),
        "expected inspect payload to include a positive entry count",
      );
      assert.ok(
        (isRuntimeNumber(payload.journalEntryCount) && (/* SAFETY: asserted as number. */ payload.journalEntryCount as number) > 0) ||
          (isRuntimeString(payload.journalEntrySummary) && (/* SAFETY: asserted as string. */ payload.journalEntrySummary as string).length > 0),
        "expected inspect payload to include journal summary information",
      );
    } finally {
      if (archivePath && fs.existsSync(archivePath)) {
        fs.unlinkSync(archivePath);
      }
      repo.destroy();
    }
  });

  it("includes latest failed command evidence in lastError manifest and inspect summary", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    let archivePath: string | undefined;
    try {
      const missingArchivePath = path.resolve(repo.cwd, "does-not-exist.zip");
      const failingResult = await repo.runSd(["report", "inspect", missingArchivePath]);
      assert.notEqual(failingResult.status, 0, `expected report inspect command to fail, got status ${failingResult.status}: ${failingResult.stdout}\n${failingResult.stderr}`);
      const failureText = `${failingResult.stdout}\n${failingResult.stderr}`;
      assert.match(
        failureText,
        /ENOENT|missing|not found|no such file|unknown/i,
        `expected report inspect failure to mention missing, not found, or unknown, got: ${failureText}`,
      );

      const reportResult = await repo.runSd(["report", "create"]);
      assert.equal(reportResult.status, 0, `expected report archive command to succeed, got status ${reportResult.status}: ${reportResult.stdout}\n${reportResult.stderr}`);
      const reportEnvelope = /* SAFETY: asserted as { data?: { path?: unknown }; path?: unknown }. */ JSON.parse(reportResult.stdout) as { data?: { path?: unknown }; path?: unknown };
      const reportPayload = /* SAFETY: asserted as { path?: unknown }. */ (reportEnvelope.data && isObjectOrNull(reportEnvelope.data) ? reportEnvelope.data : reportEnvelope) as { path?: unknown };
      assert.equal(runtimeTypeName(reportPayload.path), "string", `expected report payload to include generated path, got ${reportResult.stdout}`);
      archivePath = /* SAFETY: asserted as string. */ reportPayload.path as string;

      const archive = await readArchive(archivePath);
      const manifestRaw = archive.get("manifest.json");
      assert.ok(manifestRaw, "expected manifest.json bytes in archive");
      const manifest = /* SAFETY: asserted as { lastError?: { eventId?: unknown; command?: unknown; argv?: unknown; status?: unknown; exitCode?: unknown; errorMessage?: unknown; }; }. */ JSON.parse(manifestRaw.toString("utf8")) as {
        lastError?: {
          eventId?: unknown;
          command?: unknown;
          argv?: unknown;
          status?: unknown;
          exitCode?: unknown;
          errorMessage?: unknown;
        };
      };
      const lastError = manifest.lastError;
      assert.ok(lastError, "expected manifest lastError payload");
      assert.equal(runtimeTypeName(lastError?.eventId), "string", `expected lastError.eventId to be a string, got ${JSON.stringify(lastError)}`);
      assert.ok((/* SAFETY: asserted as string. */ lastError?.eventId as string).length > 0, `expected non-empty lastError.eventId, got ${JSON.stringify(lastError)}`);
      assert.equal(lastError?.command, "report", `expected lastError.command to be report, got ${JSON.stringify(lastError)}`);
      assert.ok(Array.isArray(lastError?.argv), `expected lastError.argv to be an array, got ${JSON.stringify(lastError)}`);
      assert.ok(
        (/* SAFETY: asserted as unknown[]. */ lastError?.argv as unknown[]).some((argument) => argument === "inspect"),
        `expected lastError.argv to include inspect, got ${JSON.stringify(lastError)}`,
      );
      assert.ok(
        (/* SAFETY: asserted as unknown[]. */ lastError?.argv as unknown[]).some((argument) => argument === missingArchivePath),
        `expected lastError.argv to include ${missingArchivePath}, got ${JSON.stringify(lastError)}`,
      );
      assert.equal(lastError?.status, "error", `expected lastError.status to be error, got ${JSON.stringify(lastError)}`);
      assert.equal(runtimeTypeName(lastError?.exitCode), "number", `expected lastError.exitCode to be a number, got ${JSON.stringify(lastError)}`);
      assert.ok((/* SAFETY: asserted as number. */ lastError?.exitCode as number) !== 0, `expected lastError.exitCode to be non-zero, got ${JSON.stringify(lastError)}`);
      assert.equal(runtimeTypeName(lastError?.errorMessage), "string", `expected lastError.errorMessage to be a string, got ${JSON.stringify(lastError)}`);
      assert.ok((/* SAFETY: asserted as string. */ lastError?.errorMessage as string).length > 0, `expected non-empty lastError.errorMessage, got ${JSON.stringify(lastError)}`);
      assert.match(
        /* SAFETY: asserted as string. */ lastError?.errorMessage as string,
        /missing|not found|unknown/i,
        `expected lastError.errorMessage to mention missing, not found, or unknown, got ${JSON.stringify(lastError)}`,
      );

      const inspectResult = await repo.runSd(["report", "inspect", archivePath]);
      assert.equal(inspectResult.status, 0, `expected report inspect command to succeed, got status ${inspectResult.status}: ${inspectResult.stdout}\n${inspectResult.stderr}`);
      const inspectEnvelope = /* SAFETY: asserted as { data?: unknown }. */ JSON.parse(inspectResult.stdout) as { data?: unknown };
      const inspectPayload = /* SAFETY: asserted as { lastError?: { command?: unknown; status?: unknown; exitCode?: unknown; errorMessage?: unknown; }; }. */ (inspectEnvelope.data && isObjectOrNull(inspectEnvelope.data) ? inspectEnvelope.data : inspectEnvelope) as {
        lastError?: {
          command?: unknown;
          status?: unknown;
          exitCode?: unknown;
          errorMessage?: unknown;
        };
      };
      const inspectLastError = inspectPayload.lastError;
      assert.ok(inspectLastError, "expected inspect payload to include lastError");
      assert.equal(inspectLastError?.command, "report", `expected inspect lastError.command to be report, got ${JSON.stringify(inspectLastError)}`);
      assert.equal(inspectLastError?.status, "error", `expected inspect lastError.status to be error, got ${JSON.stringify(inspectLastError)}`);
      assert.equal(runtimeTypeName(inspectLastError?.exitCode), "number", `expected inspect lastError.exitCode to be a number, got ${JSON.stringify(inspectLastError)}`);
      assert.ok((/* SAFETY: asserted as number. */ inspectLastError?.exitCode as number) !== 0, `expected inspect lastError.exitCode to be non-zero, got ${JSON.stringify(inspectLastError)}`);
      assert.equal(runtimeTypeName(inspectLastError?.errorMessage), "string", `expected inspect lastError.errorMessage to be a string, got ${JSON.stringify(inspectLastError)}`);
      assert.ok((/* SAFETY: asserted as string. */ inspectLastError?.errorMessage as string).length > 0, `expected non-empty inspect lastError.errorMessage, got ${JSON.stringify(inspectLastError)}`);
      assert.match(
        /* SAFETY: asserted as string. */ inspectLastError?.errorMessage as string,
        /missing|not found|unknown/i,
        `expected inspect lastError.errorMessage to mention missing, not found, or unknown, got ${JSON.stringify(inspectLastError)}`,
      );
    } finally {
      if (archivePath && fs.existsSync(archivePath)) {
        fs.unlinkSync(archivePath);
      }
      repo.destroy();
    }
  });
});
