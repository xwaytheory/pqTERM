@echo off
title pqTERM-test
cd /d "%~dp0"
if not exist node_modules (
  echo [pqTERM] npm install...
  call npm install
)
echo [pqTERM] build dev...
call node "%~dp0scripts\build-tauri.cjs"
if errorlevel 1 exit /b 1
echo [pqTERM] starting (edycja test)...
:: Test instance profile pqTERM-test (env profileDirName; PQ_EDITION wins over dev).
set PQ_MODE=dev
set PQ_EDITION=test
start "" "%~dp0src-tauri\target\debug\pq.exe"
exit /b 0
