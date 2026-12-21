@echo off
setlocal
title Mothercore - Series S (Keyboard + Mouse)
set "MOTHERCORE_ROOT=%~dp0"
if "%MOTHERCORE_ROOT:~-1%"=="\" set "MOTHERCORE_ROOT=%MOTHERCORE_ROOT:~0,-1%"

if not exist "%MOTHERCORE_ROOT%\game-dir.txt" (
    echo ERROR: game-dir.txt not found!
    echo Please run 1-Select-Game-Folder.bat first to choose your game folder.
    pause
    exit /b 1
)

rem game-dir.txt is UTF-8 (written by 1-Select-Game-Folder.bat): read it with code page 65001, then restore.
set "MOTHERCORE_OLD_CP="
for /f "tokens=2 delims=:." %%c in ('chcp') do set /a "MOTHERCORE_OLD_CP=%%c"
chcp 65001 >nul
set /p "MOTHERCORE_GAME_DIR="<"%MOTHERCORE_ROOT%\game-dir.txt"
if defined MOTHERCORE_OLD_CP chcp %MOTHERCORE_OLD_CP% >nul
set "MOTHERCORE_GAME_DIR=%MOTHERCORE_GAME_DIR:"=%"
if "%MOTHERCORE_GAME_DIR:~-1%"=="\" set "MOTHERCORE_GAME_DIR=%MOTHERCORE_GAME_DIR:~0,-1%"
set "MOTHERCORE_GAME_EXE=%MOTHERCORE_GAME_DIR%\Game.exe"

if not exist "%MOTHERCORE_GAME_EXE%" (
    echo ERROR: Game.exe not found at:
    echo   %MOTHERCORE_GAME_EXE%
    echo Please re-run 1-Select-Game-Folder.bat and pick the correct folder.
    pause
    exit /b 1
)

if not exist "%MOTHERCORE_ROOT%\cache" mkdir "%MOTHERCORE_ROOT%\cache"
if not exist "%MOTHERCORE_ROOT%\data" mkdir "%MOTHERCORE_ROOT%\data"
if not exist "%MOTHERCORE_ROOT%\logs" mkdir "%MOTHERCORE_ROOT%\logs"
if not exist "%MOTHERCORE_ROOT%\mods" mkdir "%MOTHERCORE_ROOT%\mods"

set "MOTHERCORE_CACHE_DIR=%MOTHERCORE_ROOT%\cache"
set "MOTHERCORE_DATA_DIR=%MOTHERCORE_ROOT%\data"
set "MOTHERCORE_DLSS_PATH=%MOTHERCORE_ROOT%\bin\dlss"
set "MOTHERCORE_FSR_PATH=%MOTHERCORE_ROOT%\bin\fsr"
set "MOTHERCORE_SHADER_REPLACE=%MOTHERCORE_ROOT%\bin\shader-replace"
set "MOTHERCORE_CONTROLS=mnk"
set "MOTHERCORE_CONTROLS_INI=%MOTHERCORE_ROOT%\controls.ini"
set "MOTHERCORE_PROMPTS=keys"
set "MOTHERCORE_MOUSE_CAMERA=direct"
set "MOTHERCORE_KEYBOARD_DRIVING=1"
set "MOTHERCORE_VEHICLE_AUTO_CENTER=0"
set "MOTHERCORE_DISPLAY_MODE=borderless"
rem MOTHERCORE_PRELOAD_THREADS is left unset: Mothercore sizes its shader workers by processors and free memory. Set it before running this script to choose a count.

echo Starting Mothercore (Series S, Keyboard + Mouse)...
echo Game:     %MOTHERCORE_GAME_DIR%
echo Mode:     Keyboard + Mouse (PC key prompts, direct 1:1 mouse, keyboard driving)
echo Data:     %MOTHERCORE_DATA_DIR%
echo Cache:    %MOTHERCORE_CACHE_DIR%
echo In-game:  F10 = Settings, F9 = Overlay, F7 = 1st-Person, Alt+Enter = Fullscreen
echo.

pushd "%MOTHERCORE_ROOT%"
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$log = Join-Path (Join-Path $env:MOTHERCORE_ROOT 'logs') ('mothercore-seriess-kbm-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date)); Write-Host ('Log: ' + $log); & (Join-Path $env:MOTHERCORE_ROOT 'bin\mothercore.exe') run $env:MOTHERCORE_GAME_EXE --console series-s --execute 2>&1 | Tee-Object -LiteralPath $log; exit $LASTEXITCODE"
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" (
    echo.
    echo Mothercore ended with code %RC%. Bundling the logs for a bug report:
    "%MOTHERCORE_ROOT%\bin\mothercore.exe" zip-logs
    echo Attach the zip named above to your report. Review it for personal information first.
    pause
)
exit /b %RC%