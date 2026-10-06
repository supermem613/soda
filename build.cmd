@echo off
setlocal

pushd "%~dp0" >nul
if errorlevel 1 (
  echo ERROR: Could not enter the repository directory. 1>&2
  exit /b 1
)

cargo build --manifest-path rust/Cargo.toml --release
set "build_exit_code=%ERRORLEVEL%"
popd >nul

if not "%build_exit_code%"=="0" (
  echo ERROR: cargo build failed with exit code %build_exit_code%. 1>&2
  exit /b %build_exit_code%
)

exit /b 0
