@echo off
chcp 65001 >nul
cd /d "%~dp0"
python --version >nul 2>nul
if errorlevel 1 (
  echo [!] 没有找到 Python。请先安装 Python 3.10 或更新版本：https://www.python.org/downloads/
  echo     安装时一定要勾选 "Add Python to PATH"。
  pause
  exit /b 1
)
if not exist ".venv\Scripts\python.exe" python -m venv .venv
echo 正在安装依赖和打包工具...
".venv\Scripts\python.exe" -m pip install -r requirements.txt pyinstaller -i https://pypi.tuna.tsinghua.edu.cn/simple || ".venv\Scripts\python.exe" -m pip install -r requirements.txt pyinstaller
echo 正在打包，需要几分钟...
".venv\Scripts\python.exe" -m PyInstaller --noconfirm --windowed --name ValMoments run.py
if errorlevel 1 (
  echo [!] 打包失败，把上面的报错截图发给 Hark。
  pause
  exit /b 1
)
echo.
echo 打包完成！程序在 dist\ValMoments\ValMoments.exe
echo 整个 dist\ValMoments 文件夹可以拷到任何地方用，以后双击 ValMoments.exe 就行。
explorer "dist\ValMoments"
pause
