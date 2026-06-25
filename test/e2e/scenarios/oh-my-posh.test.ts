import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..", "..");
const EXTENSION_PATH = path.join(REPO_ROOT, "extensions", "oh-my-posh", "sd-status.ps1");
const POWERSHELL = process.platform === "win32" ? "powershell" : "pwsh";
const POWERSHELL_PREFIX = process.platform === "win32"
  ? ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]
  : ["-NoProfile", "-Command"];
const skipPowerShell = !powershellAvailable();

interface PromptExtensionRecord {
  text: string;
  hasLocalChanges: string;
  colorStatus: string;
  syncStatus: string;
}

interface RawPromptExtensionRecord {
  text: string;
  hasLocalChanges: string | null;
  colorStatus: string | null;
  syncStatus: string | null;
}

function powershellAvailable(): boolean {
  const result = spawnSync(POWERSHELL, ["-NoProfile", "-Command", "$PSVersionTable.PSVersion.ToString()"], {
    encoding: "utf8",
  });
  return result.status === 0;
}

function quotePowerShellString(value: string): string {
  return `'${value.replace(/'/g, "''")}'`;
}

function decodeUtf8Base64(value: string): string {
  return Buffer.from(value, "base64").toString("utf8");
}

function normalizePromptRecord(record: RawPromptExtensionRecord): PromptExtensionRecord {
  return {
    text: decodeUtf8Base64(record.text),
    hasLocalChanges: record.hasLocalChanges ?? "",
    colorStatus: record.colorStatus ?? "",
    syncStatus: record.syncStatus ?? "",
  };
}

function viewStep(viewBody: string): string {
  return `
$view = [pscustomobject]@{
${viewBody}
}
Set-SdPromptViewEnv -View $view
$records += [pscustomobject]@{
  text = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($env:SD_PROMPT_TEXT))
  hasLocalChanges = $env:SD_PROMPT_HAS_LOCAL_CHANGES
  colorStatus = $env:SD_PROMPT_COLOR_STATUS
  syncStatus = $env:SD_PROMPT_SYNC_STATUS
}
`;
}

function runPromptExtensionSequence(viewBodies: string[]): PromptExtensionRecord[] {
  const script = `
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
. ${quotePowerShellString(EXTENSION_PATH)}
$env:SD_PROMPT_TEXT = 'stale'
$env:SD_PROMPT_HAS_CONFLICTS = 'stale'
$env:SD_PROMPT_HAS_LOCAL_CHANGES = 'stale'
$env:SD_PROMPT_COLOR_STATUS = 'stale'
$env:SD_PROMPT_SYNC_STATUS = 'stale'
$records = @()
${viewBodies.map(viewStep).join("\n")}
ConvertTo-Json -InputObject $records -Compress
`;
  const result = spawnSync(POWERSHELL, [...POWERSHELL_PREFIX, script], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  const parsed = JSON.parse(result.stdout) as RawPromptExtensionRecord | RawPromptExtensionRecord[];
  return (Array.isArray(parsed) ? parsed : [parsed]).map(normalizePromptRecord);
}

function runPromptExtension(viewBody: string): PromptExtensionRecord {
  return runPromptExtensionSequence([viewBody])[0];
}

describe("oh-my-posh status extension", () => {
  it("keeps local-change color state while showing sync arrows", { skip: skipPowerShell }, () => {
    const rec = runPromptExtension(`
  stream = 'default'
  branch = 'main'
  added = 2
  changed = 1
  deleted = 0
  changelists = 1
  defaultOpened = 3
  conflicts = 0
  shelves = 0
  ahead = 6
  behind = 4
`);

    assert.equal(rec.text, "⎇ main +2 ~1 ↑6 ↓4");
    assert.equal(rec.hasLocalChanges, "1");
    assert.equal(rec.colorStatus, "changes");
    assert.equal(rec.syncStatus, "diverged");
  });

  it("keeps sync color state for clean branches with upstream work", { skip: skipPowerShell }, () => {
    const rec = runPromptExtension(`
  stream = 'default'
  branch = 'main'
  added = 0
  changed = 0
  deleted = 0
  changelists = 0
  defaultOpened = 0
  conflicts = 0
  shelves = 0
  ahead = 3
  behind = 0
`);

    assert.equal(rec.text, "⎇ main ↑3");
    assert.equal(rec.colorStatus, "ahead");
    assert.equal(rec.syncStatus, "ahead");
  });

  it("resets status-derived env vars on every view update", { skip: skipPowerShell }, () => {
    const [dirty, clean] = runPromptExtensionSequence([
      `
  stream = 'default'
  branch = 'main'
  added = 1
  changed = 0
  deleted = 0
  changelists = 1
  defaultOpened = 1
  conflicts = 0
  shelves = 0
  ahead = 2
  behind = 0
`,
      `
  stream = 'default'
  branch = 'main'
  added = 0
  changed = 0
  deleted = 0
  changelists = 0
  defaultOpened = 0
  conflicts = 0
  shelves = 0
  ahead = 0
  behind = 0
`,
    ]);

    assert.equal(dirty.colorStatus, "changes");
    assert.equal(dirty.syncStatus, "ahead");
    assert.equal(clean.text, "⎇ main");
    assert.equal(clean.hasLocalChanges, "");
    assert.equal(clean.colorStatus, "");
    assert.equal(clean.syncStatus, "");
  });
});
