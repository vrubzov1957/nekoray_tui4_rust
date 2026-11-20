@echo off
rem Launch the bundle this script sits in - the portable counterpart of the installed launcher.
rem
rem A staged bundle carries nekotui.exe, nekotuid.exe, both engines in bin\ and this pair of
rem scripts. The product already knows how to find all of them; what a person needs is one file to
rem run.
rem
rem The name carries the product on purpose: START is a cmd builtin, so a bare "start.cmd" would
rem never run as typed - cmd would open a new window instead. A bundle may be copied anywhere,
rem including a directory on PATH, and this name can neither be shadowed by a shell nor shadow
rem somebody else's tool.
rem
rem No engine path is set here, on purpose: the product resolves bin\sing-box.exe,
rem bin\sing-box-lx.exe and bin\xray.exe beside itself and prefers them over anything the environment says - the NEKOTUI_*
rem engine variables are only the fallback for a build with no bundle around it (ADR-0018) - so a
rem launcher that exported paths could only disagree with the directory it was shipped in. What is
rem cleared is the pair a development shell leaves behind - NEKOTUI_HOME and NEKOTUI_DAEMON_EXE -
rem because those point at a build tree.
rem
rem NEKOTUI_RESTORE is deliberately not touched: start_nekotui_sticky.cmd sets it and calls this
rem file, which is why the two launchers cannot drift apart.
setlocal
set "NEKOTUI_HOME="
set "NEKOTUI_DAEMON_EXE="
if not exist "%~dp0nekotui.exe" (
    echo start_nekotui: no nekotui.exe next to this script 1>&2
    echo start_nekotui: run it from a staged dist folder or an unpacked release archive 1>&2
    exit /b 1
)
"%~dp0nekotui.exe" %*
exit /b %ERRORLEVEL%
