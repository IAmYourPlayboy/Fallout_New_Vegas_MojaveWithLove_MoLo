$ErrorActionPreference = 'Stop'

$canonical = Join-Path $PSScriptRoot 'build.ps1'
& $canonical
exit $LASTEXITCODE
