@echo off
chcp 65001 >nul
cd /d "%~dp0"
if "%~1"=="" (
  echo Перетащите видеофайлы прямо на этот .bat файл.
  pause
  exit /b 1
)
"%~dp0tiktok-master-cli.exe" %*
echo.
pause
