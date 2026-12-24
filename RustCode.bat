@echo off
rem Start RustCode. Drop a folder or file onto this .bat to open it.
if not exist "%~dp0dist\rustcode.exe" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" || (pause & exit /b 1)
)
rem A source checkout can explicitly supply its own developer toolchain.
rem The editor itself does not search parent directories for executable tools.
setlocal
if exist "%~dp0rustup\toolchains\stable-x86_64-pc-windows-msvc\bin\rust-analyzer.exe" (
    set "RUSTUP_HOME=%~dp0rustup"
    set "CARGO_HOME=%~dp0cargo"
    set "PATH=%~dp0rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;%PATH%"
)
start "" "%~dp0dist\rustcode.exe" %*
