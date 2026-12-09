@echo off
setlocal
if exist "%~dp0dist\JShot\jshot.exe" (
    start "" "%~dp0dist\JShot\jshot.exe" --capture
) else (
    echo Build the portable app first: run tools\Package.ps1 (see README.md).
    pause
)
