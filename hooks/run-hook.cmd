: << 'CMDBLOCK'
@echo off
setlocal
if "%~1"=="" exit /b 1

set "HOOK_NAME=%~1"
set "HOOK_DIR=%~dp0"
if /I "%HOOK_NAME%"=="session-start" goto run_bash

set "UNI_EDIT_HOOK_BIN="
if defined UNI_EDIT_NATIVE_BIN if exist "%UNI_EDIT_NATIVE_BIN%" set "UNI_EDIT_HOOK_BIN=%UNI_EDIT_NATIVE_BIN%"
if not defined UNI_EDIT_HOOK_BIN if defined CLAUDE_PLUGIN_ROOT if exist "%CLAUDE_PLUGIN_ROOT%\bin\uni-edit.exe" set "UNI_EDIT_HOOK_BIN=%CLAUDE_PLUGIN_ROOT%\bin\uni-edit.exe"
if not defined UNI_EDIT_HOOK_BIN if defined CLAUDE_PLUGIN_ROOT if exist "%CLAUDE_PLUGIN_ROOT%\..\..\bin\uni-edit.exe" set "UNI_EDIT_HOOK_BIN=%CLAUDE_PLUGIN_ROOT%\..\..\bin\uni-edit.exe"
if not defined UNI_EDIT_HOOK_BIN if defined CLAUDE_PLUGIN_ROOT if exist "%CLAUDE_PLUGIN_ROOT%\uni-edit.exe" set "UNI_EDIT_HOOK_BIN=%CLAUDE_PLUGIN_ROOT%\uni-edit.exe"
if not defined UNI_EDIT_HOOK_BIN if defined CURSOR_PLUGIN_ROOT if exist "%CURSOR_PLUGIN_ROOT%\bin\uni-edit.exe" set "UNI_EDIT_HOOK_BIN=%CURSOR_PLUGIN_ROOT%\bin\uni-edit.exe"
if not defined UNI_EDIT_HOOK_BIN if defined CURSOR_PLUGIN_ROOT if exist "%CURSOR_PLUGIN_ROOT%\..\..\bin\uni-edit.exe" set "UNI_EDIT_HOOK_BIN=%CURSOR_PLUGIN_ROOT%\..\..\bin\uni-edit.exe"
if not defined UNI_EDIT_HOOK_BIN if exist "%HOOK_DIR%..\..\..\bin\uni-edit.exe" set "UNI_EDIT_HOOK_BIN=%HOOK_DIR%..\..\..\bin\uni-edit.exe"
if not defined UNI_EDIT_HOOK_BIN if exist "%HOOK_DIR%..\rust-core\target\release\uni-edit-rs.exe" set "UNI_EDIT_HOOK_BIN=%HOOK_DIR%..\rust-core\target\release\uni-edit-rs.exe"
if not defined UNI_EDIT_HOOK_BIN if exist "%HOOK_DIR%..\rust-core\target\debug\uni-edit-rs.exe" set "UNI_EDIT_HOOK_BIN=%HOOK_DIR%..\rust-core\target\debug\uni-edit-rs.exe"
if not defined UNI_EDIT_HOOK_BIN (
    for /f "delims=" %%P in ('where uni-edit.exe 2^>nul') do (
        if not defined UNI_EDIT_HOOK_BIN set "UNI_EDIT_HOOK_BIN=%%P"
    )
)
if not defined UNI_EDIT_HOOK_BIN (
    for /f "delims=" %%P in ('where uni-edit 2^>nul') do (
        if not defined UNI_EDIT_HOOK_BIN set "UNI_EDIT_HOOK_BIN=%%P"
    )
)

if not defined UNI_EDIT_HOOK_BIN (
    >&2 echo uni-edit native hook unavailable: install the native CLI or set UNI_EDIT_NATIVE_BIN.
    exit /b 127
)

"%UNI_EDIT_HOOK_BIN%" __hook "%HOOK_NAME%"
exit /b %ERRORLEVEL%

:run_bash
if exist "C:\Program Files\Git\bin\bash.exe" (
    "C:\Program Files\Git\bin\bash.exe" "%HOOK_DIR%session-start"
    exit /b %ERRORLEVEL%
)
if exist "C:\Program Files (x86)\Git\bin\bash.exe" (
    "C:\Program Files (x86)\Git\bin\bash.exe" "%HOOK_DIR%session-start"
    exit /b %ERRORLEVEL%
)
where bash >nul 2>nul
if %ERRORLEVEL% equ 0 (
    bash "%HOOK_DIR%session-start"
    exit /b %ERRORLEVEL%
)

>&2 echo uni-edit SessionStart unavailable: Git Bash was not found.
exit /b 1
CMDBLOCK

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SCRIPT_NAME="${1:-}"
if [ -z "${SCRIPT_NAME}" ]; then
  exit 1
fi
shift
if [ "${SCRIPT_NAME}" = "session-start" ]; then
  exec bash "${SCRIPT_DIR}/session-start" "$@"
fi
# shellcheck source=lib.sh
source "${SCRIPT_DIR}/lib.sh"
run_native_hook "${SCRIPT_NAME}"
