@echo off
rem SkylineBiz Health Agent (SBHA): install from an unpacked folder.
rem The normal way is sbha-setup.exe; this does the same.
setlocal DisableDelayedExpansion
title SkylineBiz Health Agent - install
set "SYS=%SystemRoot%\System32"
"%SYS%\net.exe" session >nul 2>&1
if errorlevel 1 (
  echo Asking Windows for administrator permission...
  set "SELF=%~f0"
  "%SYS%\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command "Start-Process -FilePath $env:SELF -Verb RunAs"
  exit /b
)
set "SRC=%~dp0"
set "PF=%ProgramFiles%"
if defined ProgramW6432 set "PF=%ProgramW6432%"
set "DST=%PF%\SBHA"
if not exist "%SRC%sbha.exe" set "WHY=sbha.exe is missing. Unpack the complete zip file first." & goto fail
"%SYS%\net.exe" stop SBHA >nul 2>&1

if /i "%SRC%"=="%DST%\" goto configure
echo Copying files to %DST% ...
if not exist "%DST%\tools" mkdir "%DST%\tools"
copy /y "%SRC%*.*" "%DST%\" >nul || (set "WHY=Files could not be copied." & goto fail)
copy /y "%SRC%tools\*.*" "%DST%\tools\" >nul || (set "WHY=Files could not be copied." & goto fail)
set "ARCH=x86"
if /i "%PROCESSOR_ARCHITECTURE%"=="AMD64" set "ARCH=x64"
if /i "%PROCESSOR_ARCHITEW6432%"=="AMD64" set "ARCH=x64"
copy /y "%SRC%tools\%ARCH%\smartctl.exe" "%DST%\tools\" >nul || (set "WHY=smartctl could not be copied." & goto fail)

:configure
"%DST%\sbha.exe" system-path add "%DST%" || (set "WHY=The system PATH could not be changed." & goto fail)
if exist "%ProgramData%\SBHA\config.toml" (
  echo Existing settings are kept.
) else (
  "%DST%\sbha.exe" configure || (set "WHY=Configuration was not completed." & goto fail)
)
"%DST%\sbha.exe" web-port --if-missing || (set "WHY=The web page port could not be saved." & goto fail)
"%DST%\sbha.exe" set-password --if-missing || (set "WHY=The web page password could not be saved." & goto fail)
"%DST%\sbha.exe" install-service || (set "WHY=The background service could not be started." & goto fail)
"%DST%\sbha.exe" app-entry add || (set "WHY=SBHA could not be added to the installed apps." & goto fail)
"%SYS%\ping.exe" -n 15 127.0.0.1 >nul
"%DST%\sbha.exe" status
echo SBHA is installed.
pause
exit /b 0

:fail
echo.
echo SBHA WAS NOT INSTALLED COMPLETELY: %WHY%
echo Please take a photo or screenshot of this window.
pause
exit /b 1
