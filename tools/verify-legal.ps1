param(
    [string[]]$ExtraPaths = @(),
    [long]$MaxFileSizeBytes = 10485760
)

$ErrorActionPreference = 'Stop'

$repoRoot = (git rev-parse --show-toplevel 2>$null)
if (-not $repoRoot) {
    Write-Error "Not inside a Git repository."
    exit 1
}

$tracked = @(git -C $repoRoot -c core.quotepath=false ls-files)
$staged = @(git -C $repoRoot -c core.quotepath=false diff --cached --name-only)
$allPaths = @($tracked + $staged + $ExtraPaths) | Where-Object { $_ -and $_.Trim().Length -gt 0 } | Sort-Object -Unique

$bannedPatterns = @(
    '\.(esm|esp|bsa|bik|nif|dds|lip|egm|tri|ogg|mp3|wav)$',
    '(^|[\\/])FalloutNV\.exe$',
    '(^|[\\/])FalloutNVLauncher\.exe$'
)

$violations = New-Object System.Collections.Generic.List[string]

foreach ($relPath in $allPaths) {
    foreach ($pattern in $bannedPatterns) {
        if ($relPath -imatch $pattern) {
            $violations.Add("BANNED_GAME_FILE: $relPath")
            break
        }
    }

    $fullPath = Join-Path $repoRoot $relPath
    if (Test-Path -LiteralPath $fullPath -PathType Leaf) {
        $size = (Get-Item -LiteralPath $fullPath).Length
        if ($size -gt $MaxFileSizeBytes) {
            $violations.Add("OVERSIZED_FILE ($size bytes > $MaxFileSizeBytes): $relPath")
        }
    }
}

if ($violations.Count -gt 0) {
    Write-Error ("LEGAL CHECK FAILED:`n" + ($violations -join "`n"))
    exit 1
}

Write-Output "LEGAL CHECK PASSED ($($allPaths.Count) paths scanned)"
exit 0
