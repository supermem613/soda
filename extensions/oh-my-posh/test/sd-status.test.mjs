import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const extension = fileURLToPath(new URL("../sd-status.ps1", import.meta.url));

function prompt(summary, sidequests) {
  const script = `
    $ErrorActionPreference = 'Stop'
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new()
    . '${extension.replaceAll("'", "''")}'
    $script:response = [Console]::In.ReadToEnd() | ConvertFrom-Json
    function Get-Command { [pscustomobject]@{ Source = 'Invoke-TestSd' } }
    function Invoke-TestSd {
      $global:LASTEXITCODE = 0
      if ($args -contains '-s') {
        return (@{ data = @{ summary = $script:response.data.summary } } | ConvertTo-Json -Depth 10)
      }
      return ($script:response | ConvertTo-Json -Depth 10)
    }
    Set-EnvVar -originalStatus $true
    @{ text = [string]$env:SD_PROMPT_TEXT; color = [string]$env:SD_PROMPT_COLOR_STATUS } | ConvertTo-Json -Compress
  `;
  const result = spawnSync("pwsh", ["-NoLogo", "-NoProfile", "-Command", script], {
    cwd: root,
    encoding: "utf8",
    input: JSON.stringify({ data: { summary: { stream: "default", repoRoot: root, ...summary }, sidequests } }),
  });
  if (result.error || result.status !== 0) {
    throw result.error ?? new Error(result.stderr || result.stdout);
  }
  try {
    return JSON.parse(result.stdout);
  } catch (error) {
    throw new Error(JSON.stringify(result.stdout), { cause: error });
  }
}

test("prompt shows live sidequests and shelves with the Copilot count symbols", () => {
  assert.deepEqual(prompt({ changed: 2, shelves: 4, ahead: 1 }, [
    { state: "active" },
    { state: "published" },
    { state: "Finished" },
    { state: "abandoned" },
    { state: "orphaned" },
    null,
  ]), { text: "default ~2 \u21aa 2 \u22614 \u21911", color: "changes" });
});

for (const [name, summary, sidequests, expected] of [
  ["one sidequest from the main worktree", {}, [{ state: "active", path: "other" }],
    { text: "default \u21aa 1", color: "" }],
  ["no redundant count inside the only sidequest", { stream: "quest" }, [{ state: "active", path: root }],
    { text: "quest", color: "" }],
  ["the total from inside a sidequest at a custom root", { stream: "quest" },
    [{ state: "active", path: root }, { state: "published", path: "other" }],
    { text: "quest \u21aa 2", color: "" }],
  ["zero live sidequests and shelves", {}, [{ state: "finished" }, { state: "orphaned" }],
    { text: "default", color: "" }],
  ["a plain Git branch with no sidequest array", { initialized: false, branch: "feature", shelves: 2, ahead: 1 }, undefined,
    { text: "feature \u22612 \u21911", color: "ahead" }],
  ["an orphaned sidequest instead of stale live counts", { terminal: true, sidequestStream: "done", shelves: 2 },
    [{ state: "active" }], { text: "done", color: "orphaned" }],
]) {
  test(`prompt shows ${name}`, () => {
    assert.deepEqual(prompt(summary, sidequests), expected);
  });
}
