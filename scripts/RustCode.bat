@echo off
rem Start RustCode. Drop a folder or file onto this .bat to open it.
setlocal
for %%I in ("%~dp0..") do set "ROOT=%%~fI"
if not exist "%ROOT%\dist\rustcode.exe" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" || (pause & exit /b 1)
)
rem A source checkout can explicitly supply its own developer toolchain.
rem The editor itself does not search parent directories for executable tools.
if exist "%ROOT%\rustup\toolchains\stable-x86_64-pc-windows-msvc\bin\rustc.exe" if exist "%ROOT%\rustup\toolchains\stable-x86_64-pc-windows-msvc\bin\cargo.exe" (
    set "RUSTUP_HOME=%ROOT%\rustup"
    set "CARGO_HOME=%ROOT%\cargo"
    set "PATH=%ROOT%\rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;%PATH%"
)
start "" "%ROOT%\dist\rustcode.exe" %*
