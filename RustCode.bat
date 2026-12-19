@echo off
rem Start RustCode. Drop a folder or file onto this .bat to open it.
if not exist "%~dp0dist\rustcode.exe" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" || (pause & exit /b 1)
)
start "" "%~dp0dist\rustcode.exe" %*
