@echo off
rem SkylineBiz Health Agent (SBHA): remove service, PATH entry and files.
setlocal DisableDelayedExpansion
title SkylineBiz Health Agent - uninstall
set "SYS=%SystemRoot%\System32"
"%SYS%\net.exe" session >nul 2>&1
if errorlevel 1 (
  echo Asking Windows for administrator permission...
  set "SELF=%~f0"
  "%SYS%\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command "Start-Process -FilePath $env:SELF -Verb RunAs"
  exit /b
)
cd /d "%SystemRoot%"
set "DIR=%~dp0"
set "DIR=%DIR:~0,-1%"
rem No brackets here: the folder name itself may contain them, as in "(x86)".
if not exist "%DIR%\sbha.exe" goto wrongdir
set "SURE="
set /p "SURE=Remove SkylineBiz Health Agent from this computer? [y/N]: "
if /i not "%SURE%"=="y" exit /b 0

"%DIR%\sbha.exe" uninstall-service || goto fail
"%DIR%\sbha.exe" system-path remove "%DIR%" || goto fail
"%DIR%\sbha.exe" app-entry remove || goto fail

set "WIPE="
echo.
echo Settings, log and history are in %ProgramData%\SBHA
set /p "WIPE=Delete them too? They are needed if you install SBHA again. [y/N]: "
if /i "%WIPE%"=="y" if exist "%ProgramData%\SBHA" rmdir /s /q "%ProgramData%\SBHA"

rem Only SBHA's own files are deleted, never a whole unknown folder.
for %%F in (smartctl.exe drivedb.h COPYING.txt AUTHORS.txt) do del /q "%DIR%\tools\%%F" 2>nul
rmdir "%DIR%\tools" 2>nul
for %%F in (sbha.exe README.md INSTALL.md RELEASE_NOTES.md THIRD_PARTY_NOTICES.md LICENSE config.example.toml Install-SBHA.bat) do del /q "%DIR%\%%F" 2>nul
if exist "%DIR%\sbha.exe" goto fail
echo.
echo SkylineBiz Health Agent is removed.
pause
rem This file deletes itself last. "(goto)" ends the script first, so Windows
rem does not complain that the file is gone.
(goto) 2>nul & del /q "%~f0" & rmdir "%DIR%" 2>nul

:fail
echo.
echo SBHA could not be removed completely. Restart the computer and try again.
pause
exit /b 1

:wrongdir
echo sbha.exe is not in "%DIR%". Start this file from the SBHA program folder.
pause
exit /b 1
