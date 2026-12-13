@echo off
rem Patch shim used by the ONNX Runtime source builds on Windows.
rem
rem ONNX Runtime 1.31.1 pins dependency versions (abseil, protobuf, flatbuffers,
rem gsl, ...) that already contain some of the fixes its cmake/patches directory
rem applies. GNU patch then exits with status 1 after printing "Reversed (or
rem previously applied) patch detected". Treat that single case as success;
rem real failures still return the original exit code.
rem
rem Strawberry Perl's patch.exe also needs --binary, otherwise CRLF patches make
rem it assert, --ignore-whitespace because ONNX Runtime's patch was generated
rem from differently indented sources, and --forward, so an already-applied hunk
rem is skipped instead of being offered for reverse application on a
rem non-interactive stdin.
rem
rem Set OCMEM_PATCH_EXE if patch.exe is not on PATH.
setlocal
if defined OCMEM_PATCH_EXE (set "PATCH_EXE=%OCMEM_PATCH_EXE%") else (set "PATCH_EXE=patch")
set "TMPF=%TEMP%\ocmem-patch-%RANDOM%-%RANDOM%.log"
"%PATCH_EXE%" --binary --ignore-whitespace --forward %* > "%TMPF%" 2>&1
set "RC=%ERRORLEVEL%"
type "%TMPF%"
if "%RC%"=="0" (
    del "%TMPF%" >nul 2>&1
    exit /b 0
)
findstr /C:"FAILED" "%TMPF%" >nul
if not errorlevel 1 (
    del "%TMPF%" >nul 2>&1
    exit /b %RC%
)
findstr /C:"Reversed (or previously applied)" "%TMPF%" >nul
if errorlevel 1 (
    del "%TMPF%" >nul 2>&1
    exit /b %RC%
)
del "%TMPF%" >nul 2>&1
exit /b 0
