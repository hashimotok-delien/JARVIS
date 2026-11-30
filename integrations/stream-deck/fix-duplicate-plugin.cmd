@echo off
REM Remove the duplicate J.A.R.V.I.S. Stream Deck plugin folder.
REM Double-click to run. A UAC (administrator) prompt appears.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0fix-duplicate-plugin.ps1"
pause
