function Get-SdPromptRepoRoot {
    $location = Get-Location
    if ($null -eq $location.ProviderPath) {
        return $null
    }

    $dir = Get-Item -LiteralPath $location.ProviderPath
    while ($null -ne $dir) {
        if (Test-Path -LiteralPath (Join-Path $dir.FullName '.git')) {
            return $dir.FullName
        }
        $dir = $dir.Parent
    }

    return $null
}

function Test-SdPromptSidequestPath {
    param([Parameter(Mandatory)][string]$Path)

    # A finished or abandoned sidequest leaves an orphaned husk: the checkout is
    # hollowed and its .git link removed, so the repo-root walk finds nothing.
    # The husk still lives under ~/.sd/sidequests/<name>, where `sd status`
    # returns a terminal snapshot. Recognize that location so the prompt keeps
    # rendering the dead sidequest instead of going blank.
    $homePath = [System.Environment]::GetFolderPath([System.Environment+SpecialFolder]::UserProfile)
    if ([string]::IsNullOrWhiteSpace($homePath)) {
        return $false
    }

    $homePath = $homePath.TrimEnd(
        [System.IO.Path]::DirectorySeparatorChar,
        [System.IO.Path]::AltDirectorySeparatorChar
    )

    foreach ($separator in @('\', '/')) {
        $prefix = "$homePath$separator.sd${separator}sidequests$separator"
        if ($Path.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
            return $true
        }
    }

    return $false
}

function Get-SdPromptIdentity {
    param(
        [Parameter(Mandatory)]
        $View
    )

    $stream = if ($null -ne $View.stream) { [string]$View.stream } else { '' }
    $branch = if ($null -ne $View.branch) { [string]$View.branch } else { '' }

    # A plain git repo has no stream registry. soda still reports the `default`
    # stream there, so keying off the stream name alone would render every plain
    # repo as the literal word "default". The branch is the whole identity.
    if ($View.initialized -eq $false) {
        if (-not [string]::IsNullOrWhiteSpace($branch) -and $branch -ne 'HEAD') {
            return $branch
        }
        return $stream
    }

    if ([string]::IsNullOrWhiteSpace($stream)) {
        return $branch
    }
    if ([string]::IsNullOrWhiteSpace($branch)) {
        return $stream
    }

    # Show the branch only when it is not the one the stream is expected to sit
    # on. A stream parked on its own branch or on the repo default adds no
    # information, but a stream pointing somewhere else is state the user must
    # see. soda captures defaultBranch the first time a worktree leaves the
    # default stream, so fall back to "main" the way reconcile does.
    $defaultBranch = if (-not [string]::IsNullOrWhiteSpace($View.defaultBranch)) { [string]$View.defaultBranch } else { 'main' }
    if ($branch -eq $stream -or $branch -eq $defaultBranch) {
        return $stream
    }

    # The branch glyph, not an arrow. statusline.ps1 already spends "->" on the
    # remote branch a stream publishes to, so reusing it here would read as a
    # push target rather than the local branch HEAD sits on.
    $gitBranchGlyph = [char]0x2387
    return "$stream $gitBranchGlyph $branch"
}

function Format-SdPromptText {
    param(
        [Parameter(Mandatory)]
        $View,
        $Sidequests
    )

    # A terminal orphaned sidequest husk exposes its identity through the
    # sidequest stream. Its live stream, branch, and count fields are absent, so
    # return the dead stream name before the count formatting below runs.
    if ($View.terminal -eq $true -or $View.sidequestState -eq 'orphaned') {
        if (-not [string]::IsNullOrWhiteSpace($View.sidequestStream)) {
            return $View.sidequestStream
        }
        if (-not [string]::IsNullOrWhiteSpace($View.sidequestName)) {
            return $View.sidequestName
        }
        return ''
    }

    $aheadGlyph = [char]0x2191
    $behindGlyph = [char]0x2193
    $name = Get-SdPromptIdentity -View $View
    $parts = @($name)
    if ($View.added -gt 0) {
        $parts += "+$($View.added)"
    }
    if ($View.changed -gt 0) {
        $parts += "~$($View.changed)"
    }
    if ($View.deleted -gt 0) {
        $parts += "-$($View.deleted)"
    }
    if ($View.changelists -gt 1) {
        $parts += "cl:$($View.changelists)"
    }
    if ($View.defaultOpened -gt 0 -and $View.changelists -gt 1) {
        $parts += "?$($View.defaultOpened)"
    }
    if ($View.conflicts -gt 0) {
        $parts += "!$($View.conflicts)"
    }
    $sqCount = 0
    $inSidequest = $false
    foreach ($sq in @($Sidequests)) {
        if ($null -eq $sq -or $sq.state -in @('finished', 'abandoned', 'orphaned')) { continue }
        $sqCount += 1
        if (-not [string]::IsNullOrWhiteSpace($sq.path) -and $sq.path -eq $View.repoRoot) {
            $inSidequest = $true
        }
    }
    if ((-not $inSidequest -and $sqCount -gt 0) -or ($inSidequest -and $sqCount -gt 1)) {
        $parts += "$([char]0x21AA) $sqCount"
    }
    if ($View.shelves -gt 0) {
        $parts += "$([char]0x2261)$($View.shelves)"
    }
    if ($View.ahead -gt 0) {
        $parts += "$aheadGlyph$($View.ahead)"
    }
    if ($View.behind -gt 0) {
        $parts += "$behindGlyph$($View.behind)"
    }

    return $parts -join ' '
}

function Clear-SdPromptEnv {
    $env:SD_PROMPT_TEXT = ''
    $env:SD_PROMPT_STREAM = ''
    $env:SD_PROMPT_BRANCH = ''
    $env:SD_PROMPT_HAS_CONFLICTS = ''
    $env:SD_PROMPT_HAS_LOCAL_CHANGES = ''
    $env:SD_PROMPT_COLOR_STATUS = ''
    $env:SD_PROMPT_SYNC_STATUS = ''
}

function Set-SdPromptViewEnv {
    param(
        [Parameter(Mandatory)]
        $View,
        $Sidequests
    )

    Clear-SdPromptEnv
    $env:SD_PROMPT_TEXT = Format-SdPromptText -View $View -Sidequests $Sidequests

    # Expose the identity parts separately so a theme can colour or glyph the
    # stream and the branch on its own terms without forking this extension.
    if ($null -ne $View.stream) {
        $env:SD_PROMPT_STREAM = [string]$View.stream
    }
    if ($null -ne $View.branch) {
        $env:SD_PROMPT_BRANCH = [string]$View.branch
    }

    # A terminal orphaned sidequest husk is a distinct dormant state that owns the
    # color ahead of the live conflict, change, and sync signals. Those are all
    # absent on the husk anyway, so branch before evaluating them.
    if ($View.terminal -eq $true -or $View.sidequestState -eq 'orphaned') {
        $env:SD_PROMPT_COLOR_STATUS = 'orphaned'
        return
    }

    $hasLocalChanges = $View.added -gt 0 -or $View.changed -gt 0 -or $View.deleted -gt 0
    $syncStatus = ''
    if ($View.ahead -gt 0 -and $View.behind -gt 0) {
        $syncStatus = 'diverged'
    } elseif ($View.ahead -gt 0) {
        $syncStatus = 'ahead'
    } elseif ($View.behind -gt 0) {
        $syncStatus = 'behind'
    }
    if ($View.conflicts -gt 0) {
        $env:SD_PROMPT_HAS_CONFLICTS = '1'
        $env:SD_PROMPT_COLOR_STATUS = 'conflicts'
    } elseif ($hasLocalChanges) {
        $env:SD_PROMPT_HAS_LOCAL_CHANGES = '1'
        $env:SD_PROMPT_COLOR_STATUS = 'changes'
    } elseif (-not [string]::IsNullOrEmpty($syncStatus)) {
        $env:SD_PROMPT_SYNC_STATUS = $syncStatus
        $env:SD_PROMPT_COLOR_STATUS = $syncStatus
    }
}

function Set-EnvVar {
    param(
        [bool]$originalStatus
    )

    Clear-SdPromptEnv
    $repoRoot = Get-SdPromptRepoRoot
    $location = Get-Location
    $currentPath = if ($null -ne $location.ProviderPath) { $location.ProviderPath } else { '' }
    # Gate `sd status` to places where it is meaningful: inside a git repo, or
    # inside an orphaned sidequest husk that no longer has a .git link.
    if ([string]::IsNullOrWhiteSpace($repoRoot) -and -not (Test-SdPromptSidequestPath -Path $currentPath)) {
        return
    }

    $sdCommand = Get-Command -Name 'sd' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $sdCommand) {
        return
    }

    $raw = & $sdCommand.Source 'status'
    if ($LASTEXITCODE -ne 0 -or -not $raw) {
        return
    }

    $response = [string]::Join("`n", @($raw)) | ConvertFrom-Json
    $view = $response.data.summary
    if ($null -eq $view) {
        return
    }

    Clear-SdPromptEnv
    Set-SdPromptViewEnv -View $view -Sidequests $response.data.sidequests
}

New-Alias -Name 'Set-PoshContext' -Value 'Set-EnvVar' -Scope Global -Force
