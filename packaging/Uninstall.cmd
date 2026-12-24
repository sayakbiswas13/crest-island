@echo off
rem Removes Crest Island: the program, its start-at-sign-in entry and its identity.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -Remove
echo.
pause
