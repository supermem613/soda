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

function Format-SdPromptText {
    param(
        [Parameter(Mandatory)]
        $View
    )

    $branchGlyph = [char]0x2387
    $aheadGlyph = [char]0x2191
    $behindGlyph = [char]0x2193
    $name = if ($View.stream -and $View.stream -ne 'default') { $View.stream } else { "$branchGlyph $($View.branch)" }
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
        $parts += "$aheadGlyph$($View.ahead)"
    }
    if ($View.behind -gt 0) {
        $parts += "$behindGlyph$($View.behind)"
    }

    return $parts -join ' '
}

function Clear-SdPromptEnv {
    $env:SD_PROMPT_TEXT = ''
    $env:SD_PROMPT_HAS_CONFLICTS = ''
    $env:SD_PROMPT_HAS_LOCAL_CHANGES = ''
    $env:SD_PROMPT_COLOR_STATUS = ''
    $env:SD_PROMPT_SYNC_STATUS = ''
}

function Set-SdPromptViewEnv {
    param(
        [Parameter(Mandatory)]
        $View
    )

    Clear-SdPromptEnv
    $env:SD_PROMPT_TEXT = Format-SdPromptText -View $View
    $hasLocalChanges = $View.added -gt 0 -or $View.changed -gt 0 -or $View.deleted -gt 0
    $syncStatus = ''
    if ($View.ahead -gt 0 -and $View.behind -gt 0) {
        $syncStatus = 'diverged'
    } elseif ($View.ahead -gt 0) {
        $syncStatus = 'ahead'
    } elseif ($View.behind -gt 0) {
        $syncStatus = 'behind'
    }
    $env:SD_PROMPT_SYNC_STATUS = $syncStatus
    if ($View.conflicts -gt 0) {
        $env:SD_PROMPT_HAS_CONFLICTS = '1'
        $env:SD_PROMPT_COLOR_STATUS = 'conflicts'
    } elseif ($hasLocalChanges) {
        $env:SD_PROMPT_HAS_LOCAL_CHANGES = '1'
        $env:SD_PROMPT_COLOR_STATUS = 'changes'
    } elseif (-not [string]::IsNullOrEmpty($syncStatus)) {
        $env:SD_PROMPT_COLOR_STATUS = $syncStatus
    }
}

function Set-EnvVar {
    param(
        [bool]$originalStatus
    )

    Clear-SdPromptEnv
    $repoRoot = Get-SdPromptRepoRoot
    if ([string]::IsNullOrWhiteSpace($repoRoot)) {
        return
    }

    $sdCommand = $null
    foreach ($sdName in @('sd.cmd', 'sd')) {
        $sdCommand = Get-Command -Name $sdName -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($null -ne $sdCommand) {
            break
        }
    }
    if ($null -eq $sdCommand) {
        return
    }

    $raw = & $sdCommand.Source 'status'
    if ($LASTEXITCODE -ne 0 -or -not $raw) {
        return
    }

    $response = [string]::Join("`n", @($raw)) | ConvertFrom-Json
    $view = @($response.data | Where-Object { $_.kind -eq 'branch' } | Select-Object -First 1)
    if ($view.Count -eq 0) {
        return
    }

    Clear-SdPromptEnv
    Set-SdPromptViewEnv -View $view[0]
}

New-Alias -Name 'Set-PoshContext' -Value 'Set-EnvVar' -Scope Global -Force
