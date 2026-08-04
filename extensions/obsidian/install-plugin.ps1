[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateNotNullOrEmpty()]
    [string]$VaultPath
)

$ErrorActionPreference = 'Stop'

$pluginDirectory = $PSScriptRoot
$installer = Join-Path $pluginDirectory 'scripts\install-local.mjs'

Push-Location $pluginDirectory
try {
    & npm install --no-package-lock --no-audit --no-fund
    if ($LASTEXITCODE -ne 0) {
        throw "npm install failed with exit code $LASTEXITCODE."
    }

    & npm run build
    if ($LASTEXITCODE -ne 0) {
        throw "Plugin build failed with exit code $LASTEXITCODE."
    }

    & node $installer --vault $VaultPath
    if ($LASTEXITCODE -ne 0) {
        throw "Plugin install failed with exit code $LASTEXITCODE."
    }
}
finally {
    Pop-Location
}
