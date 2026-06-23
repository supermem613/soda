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

function Get-SdPromptGitDir {
    param(
        [Parameter(Mandatory)]
        [string]$RepoRoot
    )

    $dotGit = Join-Path $RepoRoot '.git'
    $item = Get-Item -LiteralPath $dotGit -Force -ErrorAction Stop
    if ($item.PSIsContainer) {
        return $item.FullName
    }

    $line = Get-Content -LiteralPath $item.FullName -TotalCount 1
    if (-not $line.StartsWith('gitdir: ')) {
        return $null
    }

    $gitDir = $line.Substring('gitdir: '.Length).Trim()
    if ([System.IO.Path]::IsPathRooted($gitDir)) {
        return $gitDir
    }

    return [System.IO.Path]::GetFullPath((Join-Path $RepoRoot $gitDir))
}

function Get-SdPromptCachePath {
    param(
        [Parameter(Mandatory)]
        [string]$RepoRoot
    )

    $gitDir = Get-SdPromptGitDir -RepoRoot $RepoRoot
    if ([string]::IsNullOrWhiteSpace($gitDir)) {
        return $null
    }

    $worktreeName = 'main'
    $commonGitDir = $gitDir
    $commonDirPath = Join-Path $gitDir 'commondir'
    if (Test-Path -LiteralPath $commonDirPath) {
        $worktreeName = Split-Path -Path $gitDir -Leaf
        $commonDir = (Get-Content -LiteralPath $commonDirPath -TotalCount 1).Trim()
        if ([System.IO.Path]::IsPathRooted($commonDir)) {
            $commonGitDir = $commonDir
        } else {
            $commonGitDir = [System.IO.Path]::GetFullPath((Join-Path $gitDir $commonDir))
        }
    }

    $sidecarDir = Join-Path (Split-Path -Path $commonGitDir -Parent) '.sd'
    return Join-Path (Join-Path (Join-Path $sidecarDir 'worktrees') $worktreeName) 'prompt-cache.json'
}

function Format-SdPromptText {
    param(
        [Parameter(Mandatory)]
        $View
    )

    $name = if ($View.stream -and $View.stream -ne 'default') { $View.stream } else { $View.branch }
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
    if ($View.shelves -gt 0) {
        $parts += "shelf:$($View.shelves)"
    }
    if ($View.ahead -gt 0) {
        $parts += "↑$($View.ahead)"
    }
    if ($View.behind -gt 0) {
        $parts += "↓$($View.behind)"
    }

    return $parts -join ' '
}

function Set-EnvVar {
    param(
        [bool]$originalStatus
    )

    $env:SD_PROMPT_TEXT = ''
    $repoRoot = Get-SdPromptRepoRoot
    if ([string]::IsNullOrWhiteSpace($repoRoot)) {
        return
    }

    $cachePath = Get-SdPromptCachePath -RepoRoot $repoRoot
    $shouldRefresh = $true
    if (-not [string]::IsNullOrWhiteSpace($cachePath) -and (Test-Path -LiteralPath $cachePath)) {
        $cache = Get-Content -LiteralPath $cachePath -Raw | ConvertFrom-Json
        if ($null -ne $cache.view) {
            $env:SD_PROMPT_TEXT = Format-SdPromptText -View $cache.view
        }
        if ($null -ne $cache.capturedAt) {
            $capturedAt = [datetimeoffset]::Parse([string]$cache.capturedAt, [System.Globalization.CultureInfo]::InvariantCulture)
            $shouldRefresh = ([datetimeoffset]::UtcNow - $capturedAt).TotalSeconds -gt 2
        }
    }

    if (-not $shouldRefresh) {
        return
    }

    $sdCommand = Get-Command sd -ErrorAction SilentlyContinue
    if ($null -eq $sdCommand) {
        return
    }

    Start-Process -FilePath $sdCommand.Source -ArgumentList @('prompt', '--refresh') -WorkingDirectory $repoRoot -WindowStyle Hidden
}

New-Alias -Name 'Set-PoshContext' -Value 'Set-EnvVar' -Scope Global -Force
