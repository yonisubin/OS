@echo off
rem rux32: start Rux32 on Windows with the bundled rux-emu emulator.
rem   rux32          boot Rux32 (disk in %LOCALAPPDATA%\rux32\disk.img)
rem   rux32 test     run the self-tests on a scratch disk
rem   rux32 reset    replace your disk with a fresh one
setlocal
set "HERE=%~dp0"
set "DATA=%LOCALAPPDATA%\rux32"
if not "%RUX32_DATA%"=="" set "DATA=%RUX32_DATA%"
set "CMD=%~1"
if "%CMD%"=="" set "CMD=run"

if /i "%CMD%"=="run" (
  if not exist "%DATA%" mkdir "%DATA%"
  if not exist "%DATA%\disk.img" copy /y "%HERE%share\disk.img" "%DATA%\disk.img" >nul
  echo Rux32: starting ^(type 'poweroff' to shut down; ssh -p 2222 user@localhost logs in^)
  "%HERE%bin\rux-emu.exe" --hostfwd tcp:127.0.0.1:2222-:22 --disk "%DATA%\disk.img" "%HERE%share\kernel.elf"
  exit /b %errorlevel%
)
if /i "%CMD%"=="test" (
  copy /y "%HERE%share\disk.img" "%TEMP%\rux32-test.img" >nul
  "%HERE%bin\rux-emu.exe" --timeout 900 --disk "%TEMP%\rux32-test.img" --append "init.test=1 quiet" "%HERE%share\kernel.elf" < nul > "%TEMP%\rux32-test.log" 2>&1
  findstr /c:"[init] all tests passed" "%TEMP%\rux32-test.log" >nul
  if errorlevel 1 (
    type "%TEMP%\rux32-test.log"
    echo rux32: self-test FAILED
    exit /b 1
  )
  echo rux32: self-test PASSED
  exit /b 0
)
if /i "%CMD%"=="reset" (
  if not exist "%DATA%" mkdir "%DATA%"
  copy /y "%HERE%share\disk.img" "%DATA%\disk.img" >nul
  echo rux32: fresh disk at %DATA%\disk.img
  exit /b 0
)
if /i "%CMD%"=="version" (
  type "%HERE%VERSION"
  exit /b 0
)
echo usage: rux32 [run^|test^|reset^|version]
exit /b 2
