@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "expected="
if /i "%PROCESSOR_ARCHITECTURE%"=="AMD64" set "expected=x86_64"
if /i "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "expected=aarch64"
if defined PROCESSOR_ARCHITEW6432 set "expected="
if not defined expected (
    echo Use the native x64 or ARM64 command prompt. > runtime.log
    type runtime.log 1>&2
    popd
    exit /b 1
)
liucast.exe runtime-test > runtime.log 2>&1
if errorlevel 1 goto failed
findstr /b /l /c:"runtime-test: ok windows %expected% " runtime.log >nul
if errorlevel 1 (
    echo Runtime log does not confirm native Windows %expected%. >> runtime.log
    goto failed
)
liucast.exe ui --headless --mock --duration-ms 500 >> runtime.log 2>&1
if errorlevel 1 goto failed
liucast.exe ui --headless --blood-design --duration-ms 500 >> runtime.log 2>&1
if errorlevel 1 goto failed
type runtime.log
popd
exit /b 0

:failed
type runtime.log 1>&2
popd
exit /b 1
