$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
    Write-Output "=== [1/5] Legal Guardrail Check ==="
    powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [2/5] Build & Test C++20 x86 Core ==="
    $cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
    $ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
    if (-not (Test-Path $cmake)) {
        Write-Error "Visual Studio 18 CMake not found at $cmake"
        exit 1
    }
    & $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $cmake --build core/build --config Release -- /m
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $ctest --test-dir core/build -C Release --output-on-failure
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [3/5] Stage x86 Runtime Binaries ==="
    $runtimeStage = Join-Path $repoRoot 'apps\launcher\src-tauri\resources\runtime'
    New-Item -ItemType Directory -Force -Path $runtimeStage | Out-Null
    Copy-Item -Force 'core\build\Release\MoLo.Core.dll' (Join-Path $runtimeStage 'MoLo.Core.dll')
    Copy-Item -Force 'core\build\Release\molo-bootstrap-x86.exe' (Join-Path $runtimeStage 'molo-bootstrap-x86.exe')

    Write-Output "=== [4/5] Typecheck, Test & Build React/TS Frontend ==="
    npm --prefix apps/launcher run typecheck
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm --prefix apps/launcher test
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm --prefix apps/launcher run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [5/5] Test, Clippy, Format & Release Build Rust Launcher ==="
    $manifest = 'apps/launcher/src-tauri/Cargo.toml'
    cargo test --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --manifest-path $manifest --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo fmt --manifest-path $manifest -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo build --release --manifest-path $manifest --features tauri/custom-protocol
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== MoLo v0.1 BUILD SUCCEEDED ==="
    Get-Item 'core/build/Release/MoLo.Core.dll', 'core/build/Release/molo-bootstrap-x86.exe', 'apps/launcher/src-tauri/target/release/molo-launcher.exe' | Select-Object FullName, Length | Format-Table -AutoSize
} finally {
    Pop-Location
}
