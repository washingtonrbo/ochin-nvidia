@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "runner=%~dp0target\release\ochin-nvidia.exe"
if not exist "%runner%" set "runner=%~dp0ochin-nvidia.exe"
if not exist "%runner%" (
  echo Build Ochin-NVIDIA first: cargo build --release -p ochin-nvidia 1>&2
  pause
  exit /b 2
)
if not "%~1"=="" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-6gb.ps1" -Game "%~1" -Exe "%runner%" %2 %3 %4 %5 %6 %7 %8 %9
  exit /b %ERRORLEVEL%
)
if defined OCHIN_GAME_DIR (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-6gb.ps1" -Game "%OCHIN_GAME_DIR%\game_scarlett_master.exe" -Exe "%runner%"
  exit /b %ERRORLEVEL%
)
"%runner%" play
