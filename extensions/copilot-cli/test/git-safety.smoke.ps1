<#
.SYNOPSIS
  Contract smoke for the git-safety preToolUse hook.

.DESCRIPTION
  The Copilot CLI hook is PowerShell, so it runs outside the Rust test suite.
  This self-contained smoke builds a throwaway sd-managed repo fixture
  and a plain-git fixture in a temp directory, then feeds the hook the exact
  stdin shapes the CLI emits and asserts the decisions. Because it fabricates
  its own fixtures, it works in any clone or CI, not just an sd-managed checkout.

  It guards the contracts that regressed before:
    1. batch  preToolUse fires once per turn with all calls under
              input.toolCalls; the hook must answer with a { toolCallId: reason }
              map, denying only the mutating git writes.
    2. shell  a raw git write reached through a shell string resolves its
              effective cwd across cd-family commands (cd, Set-Location, sl,
              pushd), newlines, and chained segments, and because a cd may fail
              or be skipped by a && / || guard, every reachable cwd is checked
              (fail closed) rather than only the last one.
    3. scope  plain git repos and non-git dirs are always allowed; only
              sd-managed repos (with .sd/meta.json + non-empty .sd/repo-id, no
              developer bypass marker) are denied.

  The hook runs as a child process, so this test never trips the live hook
  against its own command line. Run it directly:
      pwsh -File extensions/copilot-cli/test/git-safety.smoke.ps1
  Exits 0 when every case matches, 1 otherwise.
#>
$ErrorActionPreference = 'Stop'
$hook = Join-Path $PSScriptRoot '..\hooks\git-safety.ps1'

# Assemble the write verbs at runtime so this file's text never contains a raw
# `git commit` / `git switch` that a scanner could misread as a real command.
$ci = 'com' + 'mit'
$sw = 'sw' + 'itch'

# --- Build throwaway fixtures ------------------------------------------------
$root  = Join-Path ([System.IO.Path]::GetTempPath()) ("gs-fix-" + [guid]::NewGuid().ToString('N'))
$sd    = Join-Path $root 'sdrepo'      # sd-managed repo
$plain = Join-Path $root 'plainrepo'   # plain git repo, no .sd
New-Item -ItemType Directory -Path (Join-Path $sd '.git') -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $sd '.sd') -Force | Out-Null
Set-Content -Path (Join-Path $sd '.sd\meta.json') -Value '{}' -Encoding UTF8
Set-Content -Path (Join-Path $sd '.sd\repo-id') -Value 'smoke-repo-id' -Encoding UTF8
New-Item -ItemType Directory -Path (Join-Path $plain '.git') -Force | Out-Null

function ShellArgs([string]$cmd) { @{ command = $cmd } | ConvertTo-Json -Compress }
function McpArgs([string[]]$argv, [string]$cwd) { @{ tool = 'git'; args = $argv; cwd = $cwd } | ConvertTo-Json -Compress }

# id, tool name, args JSON string, expected decision. Batch base cwd = $root
# (a non-git dir), so shell calls must reach the repo through their own cd.
$cases = @(
  @{ id = 'c01'; name = 'powershell'; args = (ShellArgs "cd $sd; git $ci --allow-empty -m x");                 expect = 'deny' }
  @{ id = 'c02'; name = 'atrium-run'; args = (McpArgs @($ci, '--allow-empty', '-m', 'x') $sd);                 expect = 'deny' }
  @{ id = 'c03'; name = 'powershell'; args = (ShellArgs "cd $sd; git $sw -c probe");                           expect = 'deny' }
  @{ id = 'c04'; name = 'atrium-run'; args = (McpArgs @($sw, '-c', 'probe') $sd);                              expect = 'deny' }
  @{ id = 'c05'; name = 'powershell'; args = (ShellArgs "cd $sd`n git $ci --allow-empty -m x");                expect = 'deny' }  # newline
  @{ id = 'c06'; name = 'powershell'; args = (ShellArgs "Set-Location $sd; git $ci --allow-empty -m x");       expect = 'deny' }  # Set-Location
  @{ id = 'c07'; name = 'powershell'; args = (ShellArgs "cd $root; cd sdrepo; git $ci --allow-empty -m x");    expect = 'deny' }  # chained + relative cd
  @{ id = 'c08'; name = 'powershell'; args = (ShellArgs "sl `"$sd`"; git $sw -c probe");                       expect = 'deny' }  # sl alias + quotes
  @{ id = 'c09'; name = 'powershell'; args = (ShellArgs "cd $sd || cd $plain; git $ci --allow-empty -m x");    expect = 'deny' }  # || guard: sd reachable
  @{ id = 'c10'; name = 'powershell'; args = (ShellArgs "cd $plain && cd $sd; git $ci --allow-empty -m x");    expect = 'deny' }  # && guard: sd reachable
  @{ id = 'c11'; name = 'powershell'; args = (ShellArgs "cd $sd; git status");                                 expect = 'allow' }
  @{ id = 'c12'; name = 'atrium-run'; args = (McpArgs @('status') $sd);                                        expect = 'allow' }
  @{ id = 'c13'; name = 'powershell'; args = (ShellArgs "cd $sd; npm test");                                   expect = 'allow' }  # non-git
  @{ id = 'c14'; name = 'atrium-run'; args = (McpArgs @($ci, '--allow-empty', '-m', 'x') $plain);              expect = 'allow' }  # plain git repo
  @{ id = 'c15'; name = 'powershell'; args = (ShellArgs "cd $plain; git $ci --allow-empty -m x");              expect = 'allow' }  # plain git via shell
  @{ id = 'c16'; name = 'powershell'; args = (ShellArgs "cd $root; cd a; false && cd b; cd ..\sdrepo; git $ci --allow-empty -m x"); expect = 'deny' }   # guarded hop reaches sd from a skipped branch
  @{ id = 'c17'; name = 'powershell'; args = (ShellArgs "cd $plain; cd sub; git $ci --allow-empty -m x");      expect = 'allow' }  # multi-hop that never reaches an sd repo
  @{ id = 'c18'; name = 'powershell'; args = (ShellArgs "cd a; cd b; cd c; cd d; cd e; cd f; cd g; cd h; cd $sd; git $ci --allow-empty -m x"); expect = 'deny' }  # candidate cap saturates, later absolute cd into sd dropped -> fail closed
  @{ id = 'c19'; name = 'powershell'; args = (ShellArgs "cd $sd; git submodule foreach true");                  expect = 'deny' }   # submodule foreach runs arbitrary command
  @{ id = 'c20'; name = 'powershell'; args = (ShellArgs "cd $sd; git submodule status");                        expect = 'allow' }  # read-only submodule status
  @{ id = 'c21'; name = 'powershell'; args = (ShellArgs "cd $sd; git config -e");                               expect = 'deny' }   # config -e opens editor / writes config
  @{ id = 'c22'; name = 'powershell'; args = (ShellArgs "cd $sd; git config --show-origin core.hooksPath /tmp/evil"); expect = 'deny' } # display flag must not hide config write
  @{ id = 'c23'; name = 'powershell'; args = (ShellArgs "cd $sd; git config --show-origin --get user.name");    expect = 'allow' }  # read-only config query with display flag
  @{ id = 'c24'; name = 'powershell'; args = (ShellArgs "cd $sd; git config --list");                           expect = 'allow' }  # read-only config list
  @{ id = 'c25'; name = 'powershell'; args = (ShellArgs "cd $sd; git -c core.fsmonitor=evil status");           expect = 'deny' }   # unsafe -c execution override
  @{ id = 'c26'; name = 'powershell'; args = (ShellArgs "cd $sd; git -ccore.pager=evil status");                expect = 'deny' }   # attached -c execution override
  @{ id = 'c27'; name = 'powershell'; args = (ShellArgs "cd $sd; git --config-env=core.fsmonitor=EVIL status"); expect = 'deny' }   # unsafe --config-env override
  @{ id = 'c28'; name = 'powershell'; args = (ShellArgs "cd $sd; git -c color.ui=false status");                expect = 'allow' }  # safe display -c override
)

# --- Batch contract: one preToolUse turn carrying every case ---------------
$payload = @{
  input = @{
    cwd = $root
    toolCalls = @($cases | ForEach-Object { @{ id = $_.id; name = $_.name; args = $_.args } })
  }
} | ConvertTo-Json -Depth 8 -Compress

$stdinFile = Join-Path ([System.IO.Path]::GetTempPath()) ("gs-smoke-" + [guid]::NewGuid().ToString('N') + '.json')
Set-Content -Path $stdinFile -Value $payload -Encoding UTF8
try {
    $out = Get-Content $stdinFile -Raw | & powershell -NoProfile -ExecutionPolicy Bypass -File $hook
} finally {
    Remove-Item $stdinFile -Force -ErrorAction SilentlyContinue
    Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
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

# Only the sd-managed writes may appear in the map, each with the bypass hint.
$expectDenied = @($cases | Where-Object { $_.expect -eq 'deny' } | ForEach-Object { $_.id })
foreach ($k in $keys) {
    if ($expectDenied -notcontains $k) {
        Write-Host "FAIL: unexpected deny for $k"; $fail++
    } elseif ($map.$k -notmatch 'sd dev git-interlock disable -d') {
        Write-Host "FAIL: $k reason missing bypass hint: $($map.$k)"; $fail++
    }
}

if ($fail -eq 0) {
    Write-Host ("git-safety smoke: PASS ({0} cases, {1} denied)" -f $cases.Count, $keys.Count)
    exit 0
}
Write-Host ("git-safety smoke: FAIL ({0} mismatches)" -f $fail)
exit 1
