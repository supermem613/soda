# Copilot CLI hook: hard-deny agent-issued git writes in sd-managed repos.
#
# One script serves TWO hook events (the CLI passes each event's payload on stdin):
#   preToolUse     shell tools (bash/shell/powershell/run/execute) carrying a
#                  command string. Raw `git ...` typed into a shell.
#   preMcpToolCall MCP tools. A parametrized atrium call `run tool=git` carries
#                  { serverName, toolName:"run", arguments:{ tool:"git", args, cwd } }.
#                  This is the path that previously bypassed enforcement because
#                  the config only registered preToolUse.
#
# Enforcement scope is only sd-managed repos, detected purely from the
# filesystem with zero git spawn so the hook adds no measurable latency. The
# sole bypass is the soda developer marker written by
# `sd dev git-interlock disable`. There is no approval cache, no experimental
# defer, and no allow-all path. Read-only git, non-git dirs, and non-sd repos
# all defer (allow).
#
# stdout is a single JSON object:
#   {}                          -> defer (allow)
#   { permissionDecision:"deny", permissionDecisionReason:"...", hookSpecificOutput:{...} }

$ErrorActionPreference = 'Stop'

function Write-Defer {
    Write-Output '{}'
    exit 0
}

function Write-Deny([string]$reason) {
    # Emit both the top-level (Copilot-native lowercase event) and the
    # hookSpecificOutput (VS Code-style) shapes so the decision is honored
    # regardless of how the CLI parses this hook entry.
    $payload = @{
        permissionDecision       = 'deny'
        permissionDecisionReason = $reason
        hookSpecificOutput       = @{
            hookEventName            = 'PreToolUse'
            permissionDecision       = 'deny'
            permissionDecisionReason = $reason
        }
    } | ConvertTo-Json -Compress -Depth 4
    Write-Output $payload
    exit 0
}

# ---- Parse hook input -------------------------------------------------------

try {
    $raw  = [Console]::In.ReadToEnd()
    $data = $raw | ConvertFrom-Json -ErrorAction Stop
} catch {
    Write-Defer
}

# preMcpToolCall (and some CLI builds of preToolUse) wrap the event fields under
# `input`. Flat preToolUse payloads have no `input` member, so this unwrap is a
# no-op for them and does not disturb the shell path.
if ($null -ne $data.input) { $data = $data.input }

# ---- Static git write classification (single source of truth) ---------------

$READ_ONLY = @(
    'status','log','diff','show','blame','grep','describe','rev-parse','rev-list',
    'for-each-ref','cat-file','ls-files','ls-tree','ls-remote','shortlog','whatchanged',
    'help','version','var','check-ignore','check-attr','merge-base','name-rev',
    'symbolic-ref','annotate','count-objects','fsck','verify-pack','verify-commit','verify-tag'
)
$ALWAYS_MUTATES = @(
    'add','am','apply','cherry-pick','clean','clone','commit','fetch','filter-branch',
    'filter-repo','gc','init','merge','mv','pull','push','rebase','repack','reset',
    'restore','revert','rm','switch','update-ref','prune','update-index'
)

# Suggested soda equivalent for the most common raw write verbs. Absent verbs
# fall back to a generic message.
$SD_REPLACEMENT = @{
    commit   = 'sd submit'
    add      = 'sd assign'
    push     = 'sd push'
    pull     = 'sd pull'
    fetch    = 'sd sync'
    reset    = 'sd rewind'
    switch   = 'sd change'
    checkout = 'sd change'
    stash    = 'sd shelf'
    merge    = 'sd merge'
    revert   = 'sd revert'
}

$SAFE_CONFIG_KEY = '^(color(\.[a-z0-9-]+)*|core\.(quotepath|abbrev)|log\.[a-z0-9-]+|diff\.(renames|algorithm|mnemonicprefix|noprefix|colormoved|colormovedws|wserrorhighlight)|status\.[a-z0-9-]+|advice\.[a-z0-9-]+)$'

function Test-SafeReadConfigOverride([string]$spec) {
    if (-not $spec) { return $false }
    $eq = $spec.IndexOf('=')
    $key = if ($eq -ge 0) { $spec.Substring(0, $eq) } else { $spec }
    return ($key.ToLower() -match $SAFE_CONFIG_KEY)
}

function Test-ReadOnlyConfigArgs([string[]]$subArgs) {
    if ($subArgs.Count -eq 0) { return $true }
    $SAFE_VALUE_FLAGS = '^(-f|--file|--blob|--type|--default)$'
    $SAFE_QUERY_FLAGS = '^(--get|--get-all|--get-regexp|--get-urlmatch|--get-color|--get-colorbool)$'
    $SAFE_LIST_FLAGS  = '^(--list|-l)$'
    $SAFE_MOD_FLAGS   = '^(--global|--system|--local|--worktree|--file=.+|--blob=.+|--type=.+|--default=.+|--bool|--int|--bool-or-int|--path|--expiry-date|--null|-z|--name-only|--show-origin|--show-scope|--includes|--no-includes|--fixed-value)$'
    $hasQuery = $false
    $hasList  = $false
    $positional = 0
    $i = 0
    while ($i -lt $subArgs.Count) {
        $a = [string]$subArgs[$i]
        if ($a -eq '--') {
            $positional += ($subArgs.Count - $i - 1)
            break
        }
        if ($a -match $SAFE_VALUE_FLAGS) {
            if ($i + 1 -ge $subArgs.Count) { return $false }
            $i += 2; continue
        }
        if ($a -match $SAFE_QUERY_FLAGS) { $hasQuery = $true; $i++; continue }
        if ($a -match $SAFE_LIST_FLAGS)  { $hasList  = $true; $i++; continue }
        if ($a -match $SAFE_MOD_FLAGS)   { $i++; continue }
        if ($a.StartsWith('-'))          { return $false }
        $positional++
        $i++
    }
    if ($hasList)  { return ($positional -eq 0 -and -not $hasQuery) }
    if ($hasQuery) { return ($positional -ge 1 -and $positional -le 2) }
    return ($positional -le 1)
}

function Test-MutatingSubcmd([string]$sub, [string[]]$subArgs) {
    if ($ALWAYS_MUTATES -contains $sub) { return $true }
    if ($READ_ONLY      -contains $sub) { return $false }
    switch ($sub) {
        'branch' {
            if ($subArgs.Count -eq 0) { return $false }
            foreach ($a in $subArgs) {
                if ($a -notmatch '^(-l|--list|-v|-vv|-a|--all|-r|--remotes|--show-current|--contains|--no-contains|--merged|--no-merged|--column|--sort=.*|--format=.*)$') { return $true }
            }
            return $false
        }
        'tag' {
            if ($subArgs.Count -eq 0) { return $false }
            foreach ($a in $subArgs) {
                if ($a -notmatch '^(-l|--list|-n\d*|--contains|--no-contains|--points-at|--merged|--no-merged|--column|--sort=.*|--format=.*)$') { return $true }
            }
            return $false
        }
        'checkout' { return $subArgs.Count -gt 0 }
        'stash'    {
            if ($subArgs.Count -eq 0) { return $true }
            return $subArgs[0].ToLower() -notin @('list','show')
        }
        'config'   {
            return -not (Test-ReadOnlyConfigArgs -subArgs $subArgs)
        }
        'remote'   {
            if ($subArgs.Count -eq 0) { return $false }
            return $subArgs[0].ToLower() -notin @('-v','--verbose','show','get-url')
        }
        'notes'    {
            if ($subArgs.Count -eq 0) { return $false }
            return $subArgs[0].ToLower() -notin @('list','show','get-ref')
        }
        'submodule'{
            if ($subArgs.Count -eq 0) { return $false }
            return $subArgs[0].ToLower() -notin @('status','summary')
        }
        'worktree' {
            if ($subArgs.Count -eq 0) { return $false }
            return $subArgs[0].ToLower() -ne 'list'
        }
        'replace'  {
            if ($subArgs.Count -eq 0) { return $false }
            foreach ($a in $subArgs) {
                if ($a -notmatch '^(-l|--list|--format=.*)$') { return $true }
            }
            return $false
        }
        'reflog'   {
            if ($subArgs.Count -eq 0) { return $false }
            return $subArgs[0].ToLower() -in @('expire','delete')
        }
        'bisect'   {
            if ($subArgs.Count -eq 0) { return $false }
            return $subArgs[0].ToLower() -notin @('log','view','visualize')
        }
        default    { return $true }   # unknown subcommand -> assume mutating
    }
}

# Classify a git argv array (no leading `git` token). Skips git global options,
# finds the subcommand, and returns it when mutating, else $null.
function Get-MutatingFromArgv([string[]]$argv) {
    if ($null -eq $argv -or $argv.Count -eq 0) { return $null }
    $j = 0
    while ($j -lt $argv.Count) {
        $t = [string]$argv[$j]
        if ($t -ceq '-C') { $j += 2; continue }
        if ($t -ceq '-c') {
            if ($j + 1 -ge $argv.Count -or -not (Test-SafeReadConfigOverride ([string]$argv[$j + 1]))) {
                return '-c'
            }
            $j += 2; continue
        }
        if ($t.Length -gt 2 -and $t.StartsWith('-c')) {
            if (-not (Test-SafeReadConfigOverride $t.Substring(2))) {
                return '-c'
            }
            $j++; continue
        }
        if ($t -eq '--config-env') {
            if ($j + 1 -ge $argv.Count -or -not (Test-SafeReadConfigOverride ([string]$argv[$j + 1]))) {
                return '--config-env'
            }
            $j += 2; continue
        }
        if ($t.StartsWith('--config-env=')) {
            if (-not (Test-SafeReadConfigOverride $t.Substring(13))) {
                return '--config-env'
            }
            $j++; continue
        }
        if ($t.StartsWith('--git-dir') -or $t.StartsWith('--work-tree') -or
            $t.StartsWith('--namespace') -or $t -eq '--no-pager' -or
            $t -eq '--bare' -or $t -eq '--paginate' -or $t -eq '-p') { $j++; continue }
        if ($t.StartsWith('-')) { $j++; continue }   # unknown global flag; skip conservatively
        break
    }
    if ($j -ge $argv.Count) { return $null }
    $sub  = ([string]$argv[$j]).ToLower()
    $rest = if ($j + 1 -lt $argv.Count) { @($argv[($j + 1)..($argv.Count - 1)]) } else { @() }
    if (Test-MutatingSubcmd -sub $sub -subArgs $rest) { return $sub }
    return $null
}

# Tokenize one shell segment, honoring single and double quotes. Returned as a
# List so callers can use GetRange.
function Get-ShellTokens([string]$seg) {
    $tokens = New-Object System.Collections.Generic.List[string]
    $buf = ''
    $quote = $null
    foreach ($ch in $seg.ToCharArray()) {
        if ($quote) {
            if ($ch -eq $quote) { $quote = $null } else { $buf += $ch }
        } elseif ($ch -eq "'" -or $ch -eq '"') {
            $quote = $ch
        } elseif ($ch -match '\s') {
            if ($buf) { $tokens.Add($buf) | Out-Null; $buf = '' }
        } else {
            $buf += $ch
        }
    }
    if ($buf) { $tokens.Add($buf) | Out-Null }
    return ,$tokens
}

# Resolve a `cd <dir>` target against the running cwd, normalizing `..`.
function Resolve-CdTarget([string]$dir, [string]$current) {
    $dir = $dir.Trim()
    if (-not $dir -or $dir -eq '~') { return $current }
    if ([System.IO.Path]::IsPathRooted($dir)) { $p = $dir } else { $p = Join-Path $current $dir }
    try { return [System.IO.Path]::GetFullPath($p) } catch { return $p }
}

# Classify a shell command STRING, tracking the effective cwd across segments.
# A shell applies `cd repo` before a later `git commit`, so the classifier
# walks segments in order and threads the cwd through cd-family commands
# (cd, chdir, sl/Set-Location, pushd/Push-Location). Without this, a batched
# shell call whose process cwd is the home dir would classify git against home
# and defer, splitting shell enforcement from the parametrized path. Segments
# split on newlines and shell separators alike. Returns a hashtable
# { Sub; Argv; Cwds } for the first mutating git segment. Cwds is every
# reachable cwd (base plus each cd target, since a cd may fail or be guarded),
# and Argv is the tokens after `git` so callers can resolve `-C <dir>`. $null
# when no mutating git write is present.
function Get-MutatingGitSubcommand([string]$cmd, [string]$base) {
    if (-not $cmd) { return $null }
    if ($cmd -notmatch '\bgit(\.exe)?\b') { return $null }
    # Possible-set of reachable cwds. A cd may or may not take effect (it can
    # fail on a bad path, or be skipped by a && / || guard) and may run from any
    # currently-possible cwd, so each cd unions its target resolved from every
    # existing candidate while keeping the pre-cd cwds. The set only grows; the
    # caller denies if ANY member is sd-managed (fail closed). Case-insensitive
    # to collapse Windows path duplicates, capped to bound pathological chains.
    $candidates = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
    [void]$candidates.Add($base)
    $saturated = $false
    $segments = $cmd -split '(?:\r?\n|\|\|?|&&?|;|`|\$\(|\))'
    foreach ($seg in $segments) {
        $seg = $seg.Trim()
        if (-not $seg) { continue }
        $tokens = Get-ShellTokens $seg
        if ($tokens.Count -eq 0) { continue }

        $i = 0
        while ($i -lt $tokens.Count) {
            $t = $tokens[$i]
            if ($t -match '^[A-Za-z_][A-Za-z0-9_]*=') { $i++; continue }
            if ($t -eq 'sudo' -or $t -eq 'env')       { $i++; continue }
            break
        }
        if ($i -ge $tokens.Count) { continue }
        $cmdName = ($tokens[$i] -split '[\\/]')[-1].ToLower()

        if ($cmdName -in @('cd', 'chdir', 'sl', 'set-location', 'pushd', 'push-location')) {
            $j = $i + 1
            $target = $null
            while ($j -lt $tokens.Count) {
                $tok = $tokens[$j]
                if ($tok -eq '/d' -or $tok -eq '--' -or $tok -eq '-Path' -or $tok -eq '-LiteralPath') { $j++; continue }
                $target = $tok; break
            }
            if ($target) {
                $existing = @($candidates)
                foreach ($c in $existing) {
                    if ($candidates.Count -ge 256) { $saturated = $true; break }
                    [void]$candidates.Add((Resolve-CdTarget $target $c))
                }
            }
            continue
        }

        if ($cmdName -ne 'git' -and $cmdName -ne 'git.exe') { continue }
        $rest = if ($i + 1 -lt $tokens.Count) { @($tokens.GetRange($i + 1, $tokens.Count - $i - 1)) } else { @() }
        $sub = Get-MutatingFromArgv $rest
        if ($sub) { return @{ Sub = $sub; Argv = $rest; Cwds = @($candidates); Saturated = $saturated } }
    }
    return $null
}

# ---- sd-managed detection (pure fs, zero git spawn) -------------------------
# Mirrors soda src/workspace/paths.ts + src/git/head.ts.

function Find-RepoRoot([string]$start) {
    if (-not $start) { return $null }
    try { $dir = [System.IO.Path]::GetFullPath($start) } catch { return $null }
    while ($true) {
        if (Test-Path (Join-Path $dir '.git')) { return $dir }
        $parent = Split-Path $dir -Parent
        if (-not $parent -or $parent -eq $dir) { return $null }
        $dir = $parent
    }
}

function Get-WorkspaceDir([string]$repoRoot) {
    $dotGit = Join-Path $repoRoot '.git'
    $commonGitDir = $null
    if (Test-Path $dotGit -PathType Container) {
        $commonGitDir = $dotGit
    } elseif (Test-Path $dotGit -PathType Leaf) {
        $line = ((Get-Content $dotGit -Raw) -split "`r?`n") | Where-Object { $_ -like 'gitdir: *' } | Select-Object -First 1
        if (-not $line) { return $null }
        $gd = $line.Substring('gitdir: '.Length).Trim()
        $wtGitDir = if ([System.IO.Path]::IsPathRooted($gd)) { $gd } else { [System.IO.Path]::GetFullPath((Join-Path $repoRoot $gd)) }
        $commondir = Join-Path $wtGitDir 'commondir'
        if (Test-Path $commondir) {
            $rel = (Get-Content $commondir -Raw).Trim()
            $commonGitDir = if ([System.IO.Path]::IsPathRooted($rel)) { $rel } else { [System.IO.Path]::GetFullPath((Join-Path $wtGitDir $rel)) }
        } else {
            $commonGitDir = [System.IO.Path]::GetFullPath((Join-Path $wtGitDir '..' '..'))
        }
    } else {
        return $null
    }
    $parent = Split-Path $commonGitDir -Parent
    return (Join-Path $parent '.sd')
}

# Cumulatively apply any `-C <dir>` from a git argv to the base cwd so
# `git -C other commit` is classified against `other`, not the process cwd.
function Resolve-EffectiveCwd([string[]]$argv, [string]$base) {
    $eff = $base
    if ($null -eq $argv) { return $eff }
    $k = 0
    while ($k -lt $argv.Count) {
        $t = [string]$argv[$k]
        if ($t -eq '-C' -and $k + 1 -lt $argv.Count) {
            $v = [string]$argv[$k + 1]
            $eff = if ([System.IO.Path]::IsPathRooted($v)) { $v } else { Join-Path $eff $v }
            $k += 2; continue
        }
        if ($t -eq '-c' -and $k + 1 -lt $argv.Count) { $k += 2; continue }
        if ($t.StartsWith('-')) { $k++; continue }
        break
    }
    return $eff
}

# Parse a value that may be a JSON string or an already-decoded object. Returns
# the decoded object, the original object, or the raw string when it is not JSON.
function ConvertFrom-MaybeJson($raw) {
    if ($null -eq $raw) { return $null }
    if ($raw -is [string]) {
        try { return ($raw | ConvertFrom-Json -ErrorAction Stop) } catch { return $raw }
    }
    return $raw
}

# ---- Classify one tool call -------------------------------------------------
# Returns a deny reason string when the call is a mutating git write in an
# sd-managed repo whose developer bypass is not set, else $null (allow).
#
# The CLI delivers tool calls in two observed stdin shapes:
#   batch   preToolUse fires once per turn with { toolCalls: [ { id, name,
#           args }, ... ] }, each `args` a JSON string. The hook answers with a
#           map of toolCallId -> deny reason; calls absent from the map run.
#   single  preMcpToolCall and older builds flatten to { toolName, toolArgs }
#           or { arguments:{...} }. The hook answers with one decision object.
# Raw `git` typed into a shell carries a `command` string; a parametrized
# `atrium run tool=git` carries { tool, args, cwd }. Both normalize below.
# Return $true when a mutating git write in $effCwd targets an sd-managed repo
# whose developer bypass is not set. Pure filesystem, no git or sd spawn.
function Test-SdManagedWrite([string]$effCwd) {
    if (-not $effCwd) { return $false }
    $repoRoot = Find-RepoRoot $effCwd
    if (-not $repoRoot) { return $false }                      # not a git repo
    $ws = Get-WorkspaceDir $repoRoot
    if (-not $ws) { return $false }
    if (-not (Test-Path (Join-Path $ws 'meta.json'))) { return $false }   # not sd-managed

    $repoIdFile = Join-Path $ws 'repo-id'
    $repoId = ''
    if (Test-Path $repoIdFile) {
        try { $repoId = (Get-Content $repoIdFile -Raw).Trim() } catch { $repoId = '' }
    }
    if (-not $repoId) { return $false }                        # bare .sd, not initialized

    $sdHooksDir = Join-Path $ws 'git-hooks'
    if ((Test-Path (Join-Path $sdHooksDir '.developer-disabled')) -or
        (Test-Path (Join-Path $sdHooksDir '.disabled'))) { return $false }   # sole bypass, mirrors soda core
    return $true
}

function Get-CallDenyReason($argsRaw, [string]$baseCwd) {
    $argObj = ConvertFrom-MaybeJson $argsRaw
    $mutatingSub = $null
    $cwdCandidates = @()
    $forceDeny = $false

    if ($null -ne $argObj -and $argObj -isnot [string] -and $null -ne $argObj.tool) {
        # Parametrized shape: { tool, args, cwd }. Only tool=git is in scope.
        $innerBase = ([string]$argObj.tool -split '[\\/]')[-1].ToLower()
        if ($innerBase -ne 'git' -and $innerBase -ne 'git.exe') { return $null }
        $argv = @()
        if ($null -ne $argObj.args) { $argv = @($argObj.args | ForEach-Object { [string]$_ }) }
        $cwd = if ($argObj.cwd) { [string]$argObj.cwd } else { $baseCwd }
        $mutatingSub = Get-MutatingFromArgv $argv
        # A parametrized call carries one explicit cwd, with -C applied to it.
        $cwdCandidates = @((Resolve-EffectiveCwd $argv $cwd))
    } else {
        # Shell command string shape.
        $command = ''
        if ($argObj -is [string]) {
            $command = $argObj
        } elseif ($null -ne $argObj) {
            if     ($argObj.command) { $command = [string]$argObj.command }
            elseif ($argObj.cmd)     { $command = [string]$argObj.cmd }
            elseif ($argObj.script)  { $command = [string]$argObj.script }
        }
        if (-not $command) { return $null }
        $shellMatch = Get-MutatingGitSubcommand $command $baseCwd
        if ($shellMatch) {
            $mutatingSub = $shellMatch.Sub
            # Every reachable cwd, each with -C applied.
            $cwdCandidates = @($shellMatch.Cwds | ForEach-Object { Resolve-EffectiveCwd $shellMatch.Argv $_ })
            # If the candidate set saturated its cap, later cd targets were
            # dropped and one of them could reach an sd repo. Fail closed.
            if ($shellMatch.Saturated) { $forceDeny = $true }
        }
    }

    if (-not $mutatingSub) { return $null }

    # ---- Deny if ANY reachable cwd is an sd-managed repo (fail closed) -------
    $hit = $forceDeny
    foreach ($c in $cwdCandidates) {
        if (Test-SdManagedWrite $c) { $hit = $true; break }
    }
    if (-not $hit) { return $null }

    $replacement = $SD_REPLACEMENT[$mutatingSub]
    if ($replacement) {
        return "Raw 'git $mutatingSub' is blocked in this sd-managed repo. Use '$replacement' instead, or run 'sd dev git-interlock disable -d <why>' to bypass."
    }
    return "Raw 'git $mutatingSub' mutates this sd-managed repo and is blocked. Use the equivalent 'sd' command, or run 'sd dev git-interlock disable -d <why>' to bypass."
}

# ---- Dispatch ---------------------------------------------------------------
# preToolUse is the event whose deny the CLI enforces, and it arrives batched.
# For the batch shape the CLI reads a map of toolCallId -> reason from stdout
# and blocks exactly those calls; the reason is shown prefixed with
# "Denied by preToolUse hook:". Emitting a single decision object here would
# not tell the CLI which calls to block, so a batch MUST answer with the map.

$baseCwd = if ($data.cwd) { [string]$data.cwd }
           elseif ($data.workingDirectory) { [string]$data.workingDirectory }
           else { (Get-Location).Path }

if ($null -ne $data.toolCalls -and @($data.toolCalls).Count -ge 1) {
    $denies = [ordered]@{}
    foreach ($call in @($data.toolCalls)) {
        $id = [string]$call.id
        if (-not $id) { continue }
        $reason = Get-CallDenyReason $call.args $baseCwd
        if ($reason) { $denies[$id] = $reason }
    }
    if ($denies.Count -eq 0) { Write-Output '{}'; exit 0 }
    Write-Output ($denies | ConvertTo-Json -Compress -Depth 4)
    exit 0
}

# Single-call shape (preMcpToolCall / flattened toolArgs / older builds).
$argsRaw = if ($null -ne $data.toolArgs)   { $data.toolArgs }
           elseif ($null -ne $data.arguments)  { $data.arguments }
           elseif ($null -ne $data.tool_input) { $data.tool_input }
           elseif ($null -ne $data.command)    { [string]$data.command }
           else { $null }

$reason = Get-CallDenyReason $argsRaw $baseCwd
if ($reason) { Write-Deny $reason }
Write-Defer
