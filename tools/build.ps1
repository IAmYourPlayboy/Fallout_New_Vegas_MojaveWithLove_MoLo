param(
    [switch]$WithNet,
    [switch]$All
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
    $cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
    $ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
    if (-not (Test-Path $cmake)) {
        Write-Error "Visual Studio 18 CMake not found at $cmake"
        exit 1
    }

    # Critical for aws-lc-sys on Windows 11 MSVC (never Strawberry Perl cmake on PATH)
    $env:CMAKE = $cmake
    $env:AWS_LC_SYS_PREBUILT_NASM = '1'
    $env:CARGO_HTTP_MULTIPLEXING = 'false'

    Write-Output "=== [1/7] Legal Guardrail Check ==="
    powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [2/7] Test, Clippy & Format shared/molo-net-proto ==="
    $protoManifest = 'shared/molo-net-proto/Cargo.toml'
    cargo test --manifest-path $protoManifest
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --manifest-path $protoManifest --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo fmt --manifest-path $protoManifest -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    if ($WithNet -or $All) {
        Write-Output "=== [2B/7] Test, Clippy, Format & Release Build services/ (MoLo Net) ==="
        $servicesManifest = 'services/Cargo.toml'
        cargo test --manifest-path $servicesManifest
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo clippy --manifest-path $servicesManifest --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo fmt --manifest-path $servicesManifest --all -- --check
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo build --release --manifest-path $servicesManifest
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Output "=== [3/7] Build & Test C++20 x86 Core ==="
    & $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $cmake --build core/build --config Release -- /m
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $ctest --test-dir core/build -C Release --output-on-failure
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [4/7] Stage x86 Runtime Binaries ==="
    $runtimeStage = Join-Path $repoRoot 'apps\launcher\src-tauri\resources\runtime'
    New-Item -ItemType Directory -Force -Path $runtimeStage | Out-Null
    Copy-Item -Force 'core\build\Release\MoLo.Core.dll' (Join-Path $runtimeStage 'MoLo.Core.dll')
    Copy-Item -Force 'core\build\Release\molo-bootstrap-x86.exe' (Join-Path $runtimeStage 'molo-bootstrap-x86.exe')
    if (Test-Path 'core\build\Release\molo_xnvse_shim.dll') {
        Copy-Item -Force 'core\build\Release\molo_xnvse_shim.dll' (Join-Path $runtimeStage 'molo_xnvse_shim.dll')
    }

    Write-Output "=== [5/7] Typecheck, Test & Build React/TS Frontend ==="
    npm --prefix apps/launcher run typecheck
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm --prefix apps/launcher test
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm --prefix apps/launcher run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [6/7] Test, Clippy, Format & Release Build Rust Launcher ==="
    $manifest = 'apps/launcher/src-tauri/Cargo.toml'
    cargo test --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --manifest-path $manifest --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo fmt --manifest-path $manifest -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo build --release --manifest-path $manifest --features tauri/custom-protocol
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Output "=== [7/7] Verify Release Binary Has NO rustc-cfg=dev ==="
    $buildOutputs = Get-ChildItem -Path 'apps\launcher\src-tauri\target\release\build\molo-launcher-*\output' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending
    $latestOutput = $buildOutputs | Select-Object -First 1
    if (-not $latestOutput) {
        Write-Error "Could not locate release build output for molo-launcher to verify NO_CFG_DEV"
        exit 1
    }
    $devHit = Select-String -Path $latestOutput.FullName -Pattern 'rustc-cfg=dev' -Quiet
    if ($devHit) {
        Write-Error "FATAL: Release build output $($latestOutput.FullName) contains rustc-cfg=dev! Pass --features tauri/custom-protocol."
        exit 1
    }
    Write-Output "VERIFIED_NO_CFG_DEV ($($latestOutput.FullName))"

    Write-Output "=== MoLo v0.4 BUILD SUCCEEDED ==="
    Get-Item 'core/build/Release/MoLo.Core.dll', 'core/build/Release/molo-bootstrap-x86.exe', 'core/build/Release/molo_xnvse_shim.dll', 'apps/launcher/src-tauri/target/release/molo-launcher.exe', 'apps/launcher/src-tauri/target/release/molo-sdk.exe' -ErrorAction SilentlyContinue |
        Select-Object FullName, Length |
        Format-Table -AutoSize
} finally {
    Pop-Location
}
