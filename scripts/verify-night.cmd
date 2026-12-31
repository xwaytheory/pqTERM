@echo off
REM verify-night.cmd - gate: version/lock sanity + cargo tests + Tauri build + npm unit
REM No dist, no model download. Clear OK/FAIL echoes for pre-dawn checks.
setlocal EnableExtensions EnableDelayedExpansion
cd /d "%~dp0.."

set FAIL=0

echo === verify-night: npm run check:version ===
call npm run check:version
if errorlevel 1 (
  echo FAIL: npm run check:version
  set FAIL=1
) else (
  echo OK: npm run check:version
)

echo.
echo === verify-night: cargo test --workspace ===
if not exist "crates\Cargo.toml" (
  echo FAIL: expected crates\Cargo.toml relative to repo root
  exit /b 1
)
pushd crates
cargo test --workspace
if errorlevel 1 (
  popd
  echo FAIL: cargo test --workspace
  set FAIL=1
) else (
  popd
  echo OK: cargo test --workspace
)

echo.
echo === verify-night: cargo test ^(src-tauri^) ===
if not exist "src-tauri\Cargo.toml" (
  echo FAIL: src-tauri\Cargo.toml not found
  exit /b 1
)
pushd src-tauri
cargo test
if errorlevel 1 (
  popd
  echo FAIL: cargo test ^(src-tauri^)
  set FAIL=1
) else (
  popd
  echo OK: cargo test ^(src-tauri^)
)

echo.
echo === verify-night: cargo build ^(src-tauri, tauri/custom-protocol^) ===
pushd src-tauri
cargo build --bins --features tauri/custom-protocol
if errorlevel 1 (
  popd
  echo FAIL: cargo build --bins --features tauri/custom-protocol
  set FAIL=1
) else (
  popd
  echo OK: cargo build --bins --features tauri/custom-protocol
)

echo.
echo === verify-night: npm run test:unit ===
findstr /I /C:"\"test:unit\"" package.json >nul 2>&1
if errorlevel 1 (
  echo SKIP: npm run test:unit ^(script not defined in package.json^)
) else (
  call npm run test:unit
  if errorlevel 1 (
    echo FAIL: npm run test:unit
    set FAIL=1
  ) else (
    echo OK: npm run test:unit
  )
)

echo.
if "!FAIL!"=="1" (
  echo === verify-night FAIL ===
  exit /b 1
)
echo === verify-night ALL OK ===
exit /b 0
