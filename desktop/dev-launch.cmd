@echo off
cd /d "%~dp0..\frame"
powershell -NoProfile -Command "if (Get-Process -Name aether-dev -ErrorAction SilentlyContinue | Where-Object Path -eq ([IO.Path]::GetFullPath((Join-Path (Get-Location) '../target/debug/aether-dev.exe')))) { exit 1 }"
if errorlevel 1 exit /b 0
node scripts/launch-dev.mjs
if errorlevel 1 pause
