@echo off
chcp 65001 >nul
cd /d "%~dp0"
python --version >nul 2>nul
if errorlevel 1 (
  echo [!] 没有找到 Python。请先安装 Python 3.10 或更新版本：https://www.python.org/downloads/
  echo     安装时一定要勾选 "Add Python to PATH"，装完重新双击本文件。
  pause
  exit /b 1
)
if not exist ".venv\Scripts\python.exe" (
  echo 第一次运行，正在准备环境（约 1-3 分钟）...
  python -m venv .venv
)
".venv\Scripts\python.exe" -c "import PySide6, Crypto" >nul 2>nul
if errorlevel 1 (
  echo 正在安装依赖...
  ".venv\Scripts\python.exe" -m pip install -r requirements.txt -i https://pypi.tuna.tsinghua.edu.cn/simple || ".venv\Scripts\python.exe" -m pip install -r requirements.txt
)
start "" ".venv\Scripts\pythonw.exe" run.py
