@echo off
setlocal

pushd "%~dp0" >nul
if errorlevel 1 (
  echo ERROR: Could not enter the repository directory. 1>&2
  exit /b 1
)

cargo xtask ci %*
set "test_exit_code=%ERRORLEVEL%"
popd >nul

if not "%test_exit_code%"=="0" (
  echo ERROR: cargo xtask ci failed with exit code %test_exit_code%. 1>&2
  exit /b %test_exit_code%
)

exit /b 0
