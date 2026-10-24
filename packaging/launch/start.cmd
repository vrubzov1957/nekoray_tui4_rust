@echo off
rem Launch the bundle this script sits in - the portable counterpart of the installed launcher.
rem
rem A staged bundle carries nekotui.exe, nekotuid.exe, the three engines in bin\ and this pair of
rem scripts. The product already knows how to find all of them; what a person needs is one file to
rem run.
rem
rem No engine path is set here, on purpose: the product resolves bin\sing-box.exe, bin\xray.exe and
rem bin\usque.exe beside itself and prefers them over anything the environment says - the NEKOTUI_*
rem engine variables are only the fallback for a build with no bundle around it (ADR-0018) - so a
rem launcher that exported paths could only disagree with the directory it was shipped in. What is
rem cleared is the pair a development shell leaves behind - NEKOTUI_HOME and NEKOTUI_DAEMON_EXE -
rem because those point at a build tree.
rem
rem NEKOTUI_RESTORE is deliberately not touched: start_sticky.cmd sets it and calls this file, which
rem is why the two launchers cannot drift apart.
rem
rem cmd has a builtin named START, so this file is invoked as "start.cmd" or ".\start.cmd".
setlocal
set "NEKOTUI_HOME="
set "NEKOTUI_DAEMON_EXE="
if not exist "%~dp0nekotui.exe" (
    echo start: no nekotui.exe next to this script 1>&2
    echo start: run it from a staged dist folder or an unpacked release archive 1>&2
    exit /b 1
)
"%~dp0nekotui.exe" %*
exit /b %ERRORLEVEL%
