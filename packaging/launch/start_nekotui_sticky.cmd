@echo off
rem Start the bundle with the restore policy set: the daemon this session installs will bring the
rem previous runtime back after the machine restarts (ADR-0166).
rem
rem Everything else is start_nekotui.cmd, called rather than copied: one launcher, one place where the
rem bundle is found and the development overrides are cleared. The variable below is the whole
rem difference between the two scripts.
rem
rem What "sticky" means in practice, because the name promises more than a launch can: this run
rem restores nothing by itself. A packaged run owns its runtime embedded and an embedded runtime dies
rem with the process, so the restore is the daemon's. Press d in the session to record the policy;
rem the daemon the logon task starts - or the one b starts right now - is what brings the exits, the
rem resolver and the tunnels back.
rem
rem The value is set unconditionally so that the file means what it says. A launch that wants the
rem container half only runs start_nekotui.cmd with NEKOTUI_RESTORE=containers.
setlocal
set "NEKOTUI_RESTORE=full"
call "%~dp0start_nekotui.cmd" %*
exit /b %ERRORLEVEL%
