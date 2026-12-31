@echo off
title pqTERM-pr
cd /d "%~dp0"
if not exist node_modules (
  echo [pqTERM] npm install...
  call npm install
)
set PQ_MODE=prod
set PQ_EDITION=
set ELECTRON_RENDERER_URL=
if exist "%~dp0src-tauri\target\release\pq.exe" (
  set "PQ_EXE=%~dp0src-tauri\target\release\pq.exe"
) else if exist "%~dp0src-tauri\target\debug\pq.exe" (
  set "PQ_EXE=%~dp0src-tauri\target\debug\pq.exe"
) else (
  echo [pqTERM] build release...
  call node "%~dp0scripts\build-tauri.cjs" --release
  if errorlevel 1 exit /b 1
  set "PQ_EXE=%~dp0src-tauri\target\release\pq.exe"
)
start "" "%PQ_EXE%"
exit /b 0
