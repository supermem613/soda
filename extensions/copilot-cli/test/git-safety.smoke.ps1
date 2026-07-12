<#
.SYNOPSIS
  Contract smoke for the git-safety preToolUse hook.

.DESCRIPTION
  The Copilot CLI hook is PowerShell, so it cannot ride the repo's in-memory TS
  suite. This self-contained smoke feeds the hook the exact stdin shapes the CLI
  emits and asserts the decisions, guarding the two contracts that regressed
  before:
    1. batch  preToolUse fires once per turn with all calls under
              input.toolCalls; the hook must answer with a { toolCallId: reason }
              map, denying only the mutating git writes.
    2. shell  a raw git write reached through a shell string must resolve its
              effective cwd across cd-family commands (cd, Set-Location, sl,
              pushd), newlines, and chained segments, so a subdir write is not
              misclassified against the process cwd and allowed through.

  It spawns the hook as a child process, so it never trips the live hook against
  this test's own command line. Run it directly:
      pwsh -File extensions/copilot-cli/test/git-safety.smoke.ps1
  Exits 0 when every case matches, 1 otherwise.
#>
$ErrorActionPreference = 'Stop'
$hook = Join-Path $PSScriptRoot '..\hooks\git-safety.ps1'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path       # sd-managed repo root
$homeDir = Split-Path (Split-Path $repo -Parent) -Parent               # grandparent stands in for a non-sd base cwd
$relFromHome = $repo.Substring($homeDir.Length).TrimStart('\', '/')    # e.g. repos\soda

# Assemble the write verbs at runtime so this file's text never contains a raw
# `git commit` / `git switch` that a scanner could misread as a real command.
$ci = 'com' + 'mit'
$sw = 'sw' + 'itch'

function ShellArgs([string]$cmd) { @{ command = $cmd } | ConvertTo-Json -Compress }
function McpArgs([string[]]$argv, [string]$cwd) { @{ tool = 'git'; args = $argv; cwd = $cwd } | ConvertTo-Json -Compress }

# id, tool name, args JSON string, expected decision.
$cases = @(
  @{ id = 'c01'; name = 'powershell'; args = (ShellArgs "cd $repo; git $ci --allow-empty -m x");                 expect = 'deny' }
  @{ id = 'c02'; name = 'atrium-run'; args = (McpArgs @($ci, '--allow-empty', '-m', 'x') $repo);                 expect = 'deny' }
  @{ id = 'c03'; name = 'powershell'; args = (ShellArgs "cd $repo; git $sw -c probe");                           expect = 'deny' }
  @{ id = 'c04'; name = 'atrium-run'; args = (McpArgs @($sw, '-c', 'probe') $repo);                              expect = 'deny' }
  @{ id = 'c05'; name = 'powershell'; args = (ShellArgs "cd $repo`n git $ci --allow-empty -m x");                expect = 'deny' }  # newline
  @{ id = 'c06'; name = 'powershell'; args = (ShellArgs "Set-Location $repo; git $ci --allow-empty -m x");       expect = 'deny' }  # Set-Location
  @{ id = 'c07'; name = 'powershell'; args = (ShellArgs "cd $homeDir; cd $relFromHome; git $ci --allow-empty -m x"); expect = 'deny' }  # chained + relative cd
  @{ id = 'c08'; name = 'powershell'; args = (ShellArgs "sl `"$repo`"; git $sw -c probe");                       expect = 'deny' }  # sl alias + quotes
  @{ id = 'c09'; name = 'powershell'; args = (ShellArgs "cd $repo; git status");                                 expect = 'allow' }
  @{ id = 'c10'; name = 'atrium-run'; args = (McpArgs @('status') $repo);                                        expect = 'allow' }
  @{ id = 'c11'; name = 'powershell'; args = (ShellArgs "cd $repo; npm test");                                   expect = 'allow' }  # non-git
  @{ id = 'c12'; name = 'atrium-run'; args = (McpArgs @($ci, '-m', 'x') $homeDir);                               expect = 'allow' }  # non-sd cwd
)

# --- Batch contract: one preToolUse turn carrying every case ---------------
$payload = @{
  input = @{
    cwd = $homeDir
    toolCalls = @($cases | ForEach-Object { @{ id = $_.id; name = $_.name; args = $_.args } })
  }
} | ConvertTo-Json -Depth 8 -Compress

$stdinFile = Join-Path ([System.IO.Path]::GetTempPath()) ("gs-smoke-" + [guid]::NewGuid().ToString('N') + '.json')
Set-Content -Path $stdinFile -Value $payload -Encoding UTF8
try {
    $out = Get-Content $stdinFile -Raw | & powershell -NoProfile -File $hook
} finally {
    Remove-Item $stdinFile -Force -ErrorAction SilentlyContinue
}

$map  = if ($out) { $out | ConvertFrom-Json } else { $null }
$keys = if ($map) { @($map.PSObject.Properties.Name) } else { @() }

$fail = 0
foreach ($c in $cases) {
    $denied = $keys -contains $c.id
    $want   = ($c.expect -eq 'deny')
    if ($denied -ne $want) {
        $got = if ($denied) { 'deny' } else { 'allow' }
        Write-Host ("FAIL {0}: expected {1} got {2}" -f $c.id, $c.expect, $got)
        $fail++
    }
}

# The batch base cwd is non-sd; only the sd-managed writes may appear in the map.
$expectDenied = @($cases | Where-Object { $_.expect -eq 'deny' } | ForEach-Object { $_.id })
foreach ($k in $keys) {
    if ($expectDenied -notcontains $k) {
        Write-Host "FAIL: unexpected deny for $k"; $fail++
    } elseif ($map.$k -notmatch 'sd dev git-interlock disable --reason') {
        Write-Host "FAIL: $k reason missing bypass hint: $($map.$k)"; $fail++
    }
}

if ($fail -eq 0) {
    Write-Host ("git-safety smoke: PASS ({0} cases, {1} denied)" -f $cases.Count, $keys.Count)
    exit 0
}
Write-Host ("git-safety smoke: FAIL ({0} mismatches)" -f $fail)
exit 1
