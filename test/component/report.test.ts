import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { fs } from "../../src/platform/hostFs.js";
import { readArchive } from "../../src/pack/zip.js";
import { TestRepo } from "./harness.js";

function parseCatalog(stdout: string): { commands?: unknown[] } {
  const parsed = JSON.parse(stdout) as { commands?: unknown[] };
  return parsed;
}

function isUnknownCommandEnvelope(result: { stdout: string; stderr: string }): boolean {
  try {
    const parsed = JSON.parse(result.stdout) as { ok?: boolean; error?: string; hint?: string };
    return parsed.ok === false && typeof parsed.error === "string" && /unknown command/i.test(parsed.error);
  } catch {
    return false;
  }
}

describe("report command surface", () => {
  it("registers report and report inspect in the schema", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const result = await repo.runSd(["schema", "report"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);

      const catalog = parseCatalog(result.stdout);
      const specs = Array.isArray(catalog.commands) ? catalog.commands : [];
      assert.ok(Array.isArray(specs), `expected schema catalog array, got ${JSON.stringify(catalog)}`);

      const paths = specs.map((spec) => (spec as { path?: unknown }).path);
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 1 && path[0] === "report"),
        `missing report schema entry: ${JSON.stringify(paths)}`,
      );
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 2 && path[0] === "report" && path[1] === "inspect"),
        `missing report inspect schema entry: ${JSON.stringify(paths)}`,
      );
    } finally {
      repo.destroy();
    }
  });

  it("routes report as a known command", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const result = await repo.runSd(["report"]);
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

  it("writes a diagnostic archive bundle for report", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const journalResult = await repo.runSd(["status"]);
      assert.equal(journalResult.status, 0, journalResult.stderr || journalResult.stdout);

      const archivePath = path.resolve(repo.cwd, "report.zip");
      const result = await repo.runSd(["report", "-o", archivePath]);
      assert.equal(result.status, 0, `expected report archive command to succeed, got status ${result.status}: ${result.stdout}\n${result.stderr}`);

      const envelope = JSON.parse(result.stdout) as { data?: { path?: unknown }; path?: unknown };
      const payload = (envelope.data && typeof envelope.data === "object" ? envelope.data : envelope) as { path?: unknown };
      assert.equal(payload.path, archivePath, `expected report payload to report ${archivePath}, got ${result.stdout}`);

      assert.equal(fs.existsSync(archivePath), true, `expected report archive to exist at ${archivePath}`);

      const archive = await readArchive(archivePath);
      const entries = [...archive.keys()];
      assert.ok(entries.includes("manifest.json"), `missing manifest.json in ${entries.join(", ")}`);
      assert.ok(entries.some((entry) => entry.startsWith("journal/")), `missing journal/ entry in ${entries.join(", ")}`);

      const manifestRaw = archive.get("manifest.json");
      assert.ok(manifestRaw, "expected manifest.json bytes in archive");
      const manifest = JSON.parse(manifestRaw.toString("utf8")) as {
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
      assert.equal(typeof manifest.repository, "string");
      assert.ok((manifest.repository as string).length > 0);
      assert.equal(typeof manifest.worktree, "string");
      assert.ok((manifest.worktree as string).length > 0);
      assert.ok(Array.isArray(manifest.entries));
      assert.ok((manifest.entries as unknown[]).length > 0);
    } finally {
      repo.destroy();
    }
  });

  it("reads a report archive and returns a structured inspect summary", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const journalResult = await repo.runSd(["status"]);
      assert.equal(journalResult.status, 0, journalResult.stderr || journalResult.stdout);

      const archivePath = path.resolve(repo.cwd, "report.zip");
      const writeResult = await repo.runSd(["report", "-o", archivePath]);
      assert.equal(writeResult.status, 0, `expected report archive command to succeed, got status ${writeResult.status}: ${writeResult.stdout}\n${writeResult.stderr}`);

      const result = await repo.runSd(["report", "inspect", archivePath]);
      assert.equal(result.status, 0, `expected report inspect command to succeed, got status ${result.status}: ${result.stdout}\n${result.stderr}`);

      const envelope = JSON.parse(result.stdout) as { data?: unknown };
      const payload = (envelope.data && typeof envelope.data === "object" ? envelope.data : envelope) as {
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
      assert.ok((payload.entries as unknown[]).length > 0, "expected inspect payload to include at least one archive entry");
      assert.ok(
        (typeof payload.entryCount === "number" && (payload.entryCount as number) > 0) ||
          (Array.isArray(payload.entries) && (payload.entries as unknown[]).length > 0),
        "expected inspect payload to include a positive entry count",
      );
      assert.ok(
        (typeof payload.journalEntryCount === "number" && (payload.journalEntryCount as number) > 0) ||
          (typeof payload.journalEntrySummary === "string" && (payload.journalEntrySummary as string).length > 0),
        "expected inspect payload to include journal summary information",
      );
    } finally {
      repo.destroy();
    }
  });
});
