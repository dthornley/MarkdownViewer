@echo off
rem mdview: open Markdown files in Markdown Viewer.
rem Installed by Help - Install Command Line Tool; the app rewrites it on each install.
setlocal DisableDelayedExpansion
set "APP=__EXE__"

if "%~1"=="-h" goto usage
if "%~1"=="--help" goto usage
if "%~1"=="/?" goto usage

rem The arguments are passed on untouched at the end (shift does not change them). Copying
rem them into a variable first would take a quoted name with an ampersand out of its quotes.
set "MISSING="
:check
if "%~1"=="" goto run
if not exist "%~1" echo mdview: "%~1": no such file 1>&2
if not exist "%~1" set "MISSING=1"
shift
goto check

:run
if defined MISSING exit /b 1
if not exist "%APP%" echo mdview: Markdown Viewer has moved; choose Help - Install Command Line Tool in the app again. 1>&2
if not exist "%APP%" exit /b 1
start "" "%APP%" %*
exit /b 0

:usage
echo usage: mdview [file ...]
echo.
echo Opens each file in Markdown Viewer. With no file, brings the app to the front.
echo The app reloads a document whenever it changes on disk.
exit /b 0
