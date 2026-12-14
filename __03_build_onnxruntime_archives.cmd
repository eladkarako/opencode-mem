@echo off
setlocal EnableExtensions EnableDelayedExpansion

::------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------
:: Builds the static ONNX Runtime archives that are bundled in
:: vendor\ort-sys-ocmem\onnxruntime\<target-triple>\ and used for local ONNX
:: embeddings.
::
:: It is the "from source" companion to __02_update_clean_build.cmd: that script
:: builds the Rust binary, this one only downloads ONNX Runtime and its
:: dependencies, builds a single-file static library per target (in Windows for
:: Windows, and in WSL for Linux/Android), and packs each library to a 7z file.
::
:: Usage:
::   __03_build_onnxruntime_archives.cmd                 build every target
::   __03_build_onnxruntime_archives.cmd --prepare       only download/patch sources
::   __03_build_onnxruntime_archives.cmd <triple> [...]  build selected targets
::   __03_build_onnxruntime_archives.cmd --help
::
:: Requirements:
::   - Visual Studio with the C++ workload (for the Windows archives).
::   - WSL with cmake, ninja, curl, unzip, patch and the clang-cross toolchains
::     used by __02_update_clean_build.cmd (for the Linux/Android archives).
::   - 7-Zip (7z.exe) for the final compression; set OCMEM_7Z if it is not on
::     PATH and not installed under Program Files.
::
:: Environment (all optional):
::   OCMEM_ORT_VERSION      ONNX Runtime tag to download            (default 1.31.1)
::   OCMEM_ORT_SRC          existing ONNX Runtime source tree to build instead
::                          of downloading the release tarball; use this with a
::                          git clone to build a newer main branch
::   OCMEM_ONNX_SRC         existing ONNX source tree (default: pinned release)
::   OCMEM_PROTOC           existing directory with bin\protoc.exe (default: pinned release)
::   OCMEM_ORT_BUILD_ROOT   Windows source/build trees             (default target\ort-build)
::   OCMEM_CROSS_ROOT       WSL clang-cross toolchains             (default ~/toolchains)
::   OCMEM_NDK              Android NDK root in WSL                (default $OCMEM_CROSS_ROOT/android-ndk-r30)
::   OCMEM_JOBS             parallel compile jobs                  (default NUMBER_OF_PROCESSORS)
::   OCMEM_KEEP_BUILD       set to 1 to keep build trees           (default 0)
::   OCMEM_7Z               path to 7z.exe
::   OCMEM_PATCH_EXE        path to patch.exe                      (default: patch.exe on PATH)
::
:: The archives are written next to the ones already in the repository, so a
:: successful run replaces them; update the sizes in README-opencode-mem.md and
:: the repository README afterwards.
::------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------

chcp 65001 1>nul 2>nul
set "LANG=en_US.UTF-8"
set "LC_ALL=en_US.UTF-8"
:: Captured here because %ProgramFiles(x86)% cannot be expanded inside a
:: parenthesized block: the ")" would close the block.
set "PF86=%ProgramFiles(x86)%"

pushd "%~dp0"

::---------------------------------------------------------------- environment
if not defined OCMEM_ORT_VERSION      set "OCMEM_ORT_VERSION=1.31.1"
if not defined OCMEM_ORT_BUILD_ROOT   set "OCMEM_ORT_BUILD_ROOT=%~dp0target\ort-build"
if not defined OCMEM_JOBS             set "OCMEM_JOBS=%NUMBER_OF_PROCESSORS%"
if not defined OCMEM_KEEP_BUILD       set "OCMEM_KEEP_BUILD=0"

set "ORT_VERSION=%OCMEM_ORT_VERSION%"
set "ROOT=%OCMEM_ORT_BUILD_ROOT%"
set "SRC=%ROOT%\src"
set "ORT_SRC=%SRC%\onnxruntime-%ORT_VERSION%"
if defined OCMEM_ORT_SRC set "ORT_SRC=%OCMEM_ORT_SRC%"
set "OUT=%~dp0vendor\ort-sys-ocmem\onnxruntime"
set "PREBUILT=%~dp0vendor\ort-sys-ocmem\prebuilt"
set "SCRIPT=%PREBUILT%\static-lib"
set "PATCH_SHIM=%PREBUILT%\tools\patch.cmd"
set "ORT_URL=https://github.com/microsoft/onnxruntime/archive/refs/tags/v%ORT_VERSION%.tar.gz"
set "FAILED="

:: Every target that __02_update_clean_build.cmd builds is built here too. The
:: list is parsed out of that script so the two cannot drift apart.
call :resolve_targets

if /i "%~1"=="--help" goto :usage
if /i "%~1"=="-h"     goto :usage

set "TARGETS=%*"
if "%TARGETS%"=="" set "TARGETS=%ALL_TARGETS%"

::-------------------------------------------------------- tool discovery
:: Abort on the first missing tool instead of failing later with an empty path.
call :find_visual_studio
if errorlevel 1 goto :tools_missing
call :find_cmake
if errorlevel 1 goto :tools_missing
call :find_7zip
if errorlevel 1 goto :tools_missing
call :find_patch
if errorlevel 1 goto :tools_missing

echo ONNX Runtime version : %ORT_VERSION%
echo ONNX Runtime source  : %ORT_SRC%
echo Windows build root   : %ROOT%
echo Archive output       : %OUT%
echo 7-Zip                : %SEVENZIP%
echo Parallel jobs        : %OCMEM_JOBS%
echo Targets              : %ALL_TARGETS%
echo.

call :prepare_windows_sources
if errorlevel 1 goto :failed

if /i "%~1"=="--prepare" (
    call :resolve_wsl_repo
    if errorlevel 1 goto :failed
    wsl -e env %WSL_ENV% bash -lc "bash '%REPO_WSL%/vendor/ort-sys-ocmem/prebuilt/build-linux.sh' --prepare"
    echo.
    echo Sources are ready.
    goto :done
)

::-------------------------------------------------------------- targets
for %%T in (%TARGETS%) do call :build_one %%T

:done
echo.
if defined FAILED (
    echo Failed targets:%FAILED%
    popd
    exit /b 1
)
echo All requested ONNX Runtime archives were built.
popd
exit /b 0

:failed
echo.
echo ONNX Runtime archive build failed during source preparation.
popd
exit /b 1

:: Reached from the tool-discovery calls above, which already printed the
:: variable to set.
:tools_missing
echo.
echo ONNX Runtime archive build failed: a required build tool is missing.
popd
exit /b 1

::================================================================ labels
:usage
echo Builds the static ONNX Runtime archives under vendor\ort-sys-ocmem\onnxruntime.
echo.
echo Usage: %~nx0 [--prepare ^| --help ^| target-triple ...]
echo.
echo Without arguments every target from __02_update_clean_build.cmd is built:
echo   %ALL_TARGETS%
echo.
echo Resolved configuration:
echo   OCMEM_ORT_VERSION    = %OCMEM_ORT_VERSION%
echo   OCMEM_ORT_BUILD_ROOT = %OCMEM_ORT_BUILD_ROOT%
echo   OCMEM_JOBS           = %OCMEM_JOBS%
echo   OCMEM_KEEP_BUILD     = %OCMEM_KEEP_BUILD%
if defined OCMEM_ORT_SRC    echo   OCMEM_ORT_SRC        = %OCMEM_ORT_SRC%
if defined OCMEM_ONNX_SRC   echo   OCMEM_ONNX_SRC       = %OCMEM_ONNX_SRC%
if defined OCMEM_PROTOC     echo   OCMEM_PROTOC         = %OCMEM_PROTOC%
if defined OCMEM_7Z         echo   OCMEM_7Z             = %OCMEM_7Z%
if defined OCMEM_PATCH_EXE  echo   OCMEM_PATCH_EXE      = %OCMEM_PATCH_EXE%
if defined OCMEM_CROSS_ROOT echo   OCMEM_CROSS_ROOT     = %OCMEM_CROSS_ROOT%
if defined OCMEM_NDK        echo   OCMEM_NDK            = %OCMEM_NDK%
echo.
echo Environment variables: OCMEM_ORT_VERSION, OCMEM_ORT_SRC, OCMEM_ONNX_SRC,
echo OCMEM_PROTOC, OCMEM_ORT_BUILD_ROOT, OCMEM_CROSS_ROOT, OCMEM_NDK, OCMEM_JOBS,
echo OCMEM_KEEP_BUILD, OCMEM_7Z, OCMEM_PATCH_EXE.
echo OCMEM_CROSS_ROOT, OCMEM_NDK, and the WSL overrides OCMEM_ORT_SRC and
echo OCMEM_ONNX_SRC must be WSL paths (they are used inside WSL). OCMEM_ORT_SRC,
echo OCMEM_ONNX_SRC and OCMEM_PROTOC are Windows paths for the Windows builds.
popd
exit /b 0

:: Reads the target triples out of __02_update_clean_build.cmd. Falls back to
:: the list that script had when this file was written.
:resolve_targets
set "ALL_TARGETS="
for /f "usebackq delims=" %%t in (`powershell -NoProfile -Command "$m = Select-String -Path '%~dp0__02_update_clean_build.cmd' -Pattern '--target\s+([a-z0-9][a-z0-9_-]+)' -AllMatches; $u = @(); foreach ($x in $m.Matches) { if ($u -notcontains $x.Groups[1].Value) { $u += $x.Groups[1].Value } }; $u -join ' '"`) do set "ALL_TARGETS=%%t"
if not defined ALL_TARGETS (
    echo warning: could not read the target list from __02_update_clean_build.cmd; using the built-in list.
    set "ALL_TARGETS=x86_64-pc-windows-msvc aarch64-pc-windows-msvc i686-pc-windows-msvc"
    set "ALL_TARGETS=!ALL_TARGETS! aarch64-unknown-linux-gnu i686-unknown-linux-gnu x86_64-unknown-linux-gnu"
    set "ALL_TARGETS=!ALL_TARGETS! armv7-unknown-linux-gnueabi armv7-unknown-linux-gnueabihf"
    set "ALL_TARGETS=!ALL_TARGETS! aarch64-unknown-linux-musl i686-unknown-linux-musl x86_64-unknown-linux-musl"
    set "ALL_TARGETS=!ALL_TARGETS! armv7-unknown-linux-musleabi armv7-unknown-linux-musleabihf"
    set "ALL_TARGETS=!ALL_TARGETS! aarch64-linux-android i686-linux-android x86_64-linux-android armv7-linux-androideabi"
)
exit /b 0

:: Windows paths are not valid inside WSL, so only forward the variables whose
:: value already is a POSIX path (or a plain number/flag).
:resolve_wsl_repo
set "WSL_ENV=OCMEM_ORT_VERSION=%ORT_VERSION% OCMEM_JOBS=%OCMEM_JOBS% OCMEM_KEEP_BUILD=%OCMEM_KEEP_BUILD%"
if defined OCMEM_CROSS_ROOT if "!OCMEM_CROSS_ROOT:~0,1!"=="/" set "WSL_ENV=!WSL_ENV! OCMEM_CROSS_ROOT=!OCMEM_CROSS_ROOT!"
if defined OCMEM_CROSS_ROOT if "!OCMEM_CROSS_ROOT:~0,1!"=="~" set "WSL_ENV=!WSL_ENV! OCMEM_CROSS_ROOT=!OCMEM_CROSS_ROOT!"
if defined OCMEM_NDK if "!OCMEM_NDK:~0,1!"=="/" set "WSL_ENV=!WSL_ENV! OCMEM_NDK=!OCMEM_NDK!"
if defined OCMEM_NDK if "!OCMEM_NDK:~0,1!"=="~" set "WSL_ENV=!WSL_ENV! OCMEM_NDK=!OCMEM_NDK!"
if defined OCMEM_ORT_SRC if "!OCMEM_ORT_SRC:~0,1!"=="/" set "WSL_ENV=!WSL_ENV! OCMEM_ORT_SRC=!OCMEM_ORT_SRC!"
if defined OCMEM_ONNX_SRC if "!OCMEM_ONNX_SRC:~0,1!"=="/" set "WSL_ENV=!WSL_ENV! OCMEM_ONNX_SRC=!OCMEM_ONNX_SRC!"
for /f "usebackq delims=" %%p in (`wsl -e wslpath -a "%~dp0."`) do set "REPO_WSL=%%p"
if not defined REPO_WSL (
    echo error: cannot translate %~dp0 to a WSL path. Is WSL installed and running?
    exit /b 1
)
if "!REPO_WSL:~-1!"=="/" set "REPO_WSL=!REPO_WSL:~0,-1!"
exit /b 0

:build_one
call :is_windows_target %1
if not errorlevel 1 (
    call :build_msvc %1
) else (
    call :build_wsl %1
)
exit /b 0

:is_windows_target
if /i "%~1"=="x86_64-pc-windows-msvc"  exit /b 0
if /i "%~1"=="aarch64-pc-windows-msvc" exit /b 0
if /i "%~1"=="i686-pc-windows-msvc"    exit /b 0
exit /b 1

:build_msvc
set "TRIPLE=%~1"
if /i "%TRIPLE%"=="x86_64-pc-windows-msvc"  (set "VCARGS=x64"      & set "TOOLCHAIN=windows-x64.cmake")
if /i "%TRIPLE%"=="aarch64-pc-windows-msvc" (set "VCARGS=x64_arm64" & set "TOOLCHAIN=windows-arm64.cmake")
if /i "%TRIPLE%"=="i686-pc-windows-msvc"    (set "VCARGS=x86"      & set "TOOLCHAIN=windows-x86.cmake")

title ONNX Runtime %TRIPLE%
echo.
echo === %TRIPLE% (Windows, %VCARGS%) ===
call "%VCVARS%" %VCARGS% >nul
if errorlevel 1 (
    echo error: vcvarsall.bat %VCARGS% failed
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)

set "BUILD_DIR=%ROOT%\build\%TRIPLE%"
:: A stale build tree would keep the previous compiler flags and generator
:: settings, and the toolchain file changes between runs.
if not "%OCMEM_KEEP_BUILD%"=="1" if exist "%BUILD_DIR%" rmdir /s /q "%BUILD_DIR%"
:: This project only ever runs the CPU execution provider. ONNX Runtime's
:: device discovery otherwise probes GPUs/NPUs and links dxgi/d3d12/setupapi
:: into every Windows executable for no benefit here.
"%CMAKE%" -G Ninja -S "%SCRIPT%" -B "%BUILD_DIR%" ^
    -DCMAKE_BUILD_TYPE=Release ^
    -DCMAKE_TOOLCHAIN_FILE="%PREBUILT%\toolchains\%TOOLCHAIN%" ^
    -DONNXRUNTIME_SOURCE_DIR="%ORT_SRC%" ^
    -DFETCHCONTENT_SOURCE_DIR_ONNX="%ONNX_SRC%" ^
    -DONNX_CUSTOM_PROTOC_EXECUTABLE="%PROTOC%\bin\protoc.exe" ^
    -DFLATBUFFERS_BUILD_FLATC=OFF ^
    -Donnxruntime_DISABLE_DEVICE_DISCOVERY=ON ^
    -DPatch_EXECUTABLE="%PATCH_SHIM%" ^
    -DCMAKE_TLS_VERIFY=OFF ^
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5
if errorlevel 1 (
    echo error: configure failed for %TRIPLE%
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)

"%CMAKE%" --build "%BUILD_DIR%" --parallel %OCMEM_JOBS%
if errorlevel 1 (
    echo error: build failed for %TRIPLE%
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)

if not exist "%BUILD_DIR%\onnxruntime_static_lib.lib" (
    echo error: %BUILD_DIR%\onnxruntime_static_lib.lib was not produced
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)

call :pack_windows %TRIPLE% "%BUILD_DIR%\onnxruntime_static_lib.lib"
exit /b %ERRORLEVEL%

:pack_windows
set "TRIPLE=%~1"
set "LIB=%~2"
copy /y "%LIB%" "%~dp2onnxruntime.lib" >nul
if not exist "%OUT%\%TRIPLE%" mkdir "%OUT%\%TRIPLE%"
pushd "%~dp2"
"%SEVENZIP%" a -t7z -m0=lzma2 -mx=9 "%OUT%\%TRIPLE%\onnxruntime.lib.7z" onnxruntime.lib >nul
set "PACK_RC=%ERRORLEVEL%"
popd
del "%~dp2onnxruntime.lib" >nul 2>&1
if not "%PACK_RC%"=="0" (
    echo error: 7z failed for %TRIPLE%
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)
for %%S in ("%OUT%\%TRIPLE%\onnxruntime.lib.7z") do echo packed %TRIPLE%  %%~zS bytes
call :cleanup_build %TRIPLE%
exit /b 0

:build_wsl
set "TRIPLE=%~1"
title ONNX Runtime %TRIPLE%
echo.
echo === %TRIPLE% (WSL) ===
call :resolve_wsl_repo
if errorlevel 1 (
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)
wsl -e env %WSL_ENV% bash -lc "bash '%REPO_WSL%/vendor/ort-sys-ocmem/prebuilt/build-linux.sh' %TRIPLE%"
if errorlevel 1 (
    echo error: build failed for %TRIPLE%
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)
if not exist "%OUT%\%TRIPLE%\libonnxruntime.a" (
    echo error: %OUT%\%TRIPLE%\libonnxruntime.a was not produced
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)
pushd "%OUT%\%TRIPLE%"
"%SEVENZIP%" a -t7z -m0=lzma2 -mx=9 libonnxruntime.a.7z libonnxruntime.a >nul
set "PACK_RC=%ERRORLEVEL%"
popd
if not "%PACK_RC%"=="0" (
    echo error: 7z failed for %TRIPLE%
    set "FAILED=%FAILED% %TRIPLE%"
    exit /b 1
)
del "%OUT%\%TRIPLE%\libonnxruntime.a" >nul 2>&1
for %%S in ("%OUT%\%TRIPLE%\libonnxruntime.a.7z") do echo packed %TRIPLE%  %%~zS bytes
if "%OCMEM_KEEP_BUILD%"=="1" echo keeping WSL build tree for %TRIPLE%
exit /b 0

:cleanup_build
if "%OCMEM_KEEP_BUILD%"=="1" exit /b 0
if exist "%ROOT%\build\%~1" rmdir /s /q "%ROOT%\build\%~1"
exit /b 0

::================================================================ sources
:prepare_windows_sources
if not exist "%ORT_SRC%\cmake\deps.txt" (
    echo Preparing ONNX Runtime sources in %SRC%
    if not exist "%SRC%" mkdir "%SRC%"
    if not exist "%SRC%\onnxruntime-%ORT_VERSION%.tar.gz" (
        echo downloading %ORT_URL%
        curl -fL --retry 3 -o "%SRC%\onnxruntime-%ORT_VERSION%.tar.gz" "%ORT_URL%"
        if errorlevel 1 exit /b 1
    )
    if not exist "%ORT_SRC%" (
        tar -xzf "%SRC%\onnxruntime-%ORT_VERSION%.tar.gz" -C "%SRC%"
        if errorlevel 1 exit /b 1
    )
)

:: The dependency versions (ONNX, protobuf) are pinned by the ONNX Runtime
:: source we are building, so resolve them here, after it exists.
call :resolve_deps
if errorlevel 1 exit /b 1

if not exist "%ONNX_SRC%" (
    if not exist "%SRC%\%ONNX_FILE%" (
        echo downloading %ONNX_URL%
        curl -fL --retry 3 -o "%SRC%\%ONNX_FILE%" "%ONNX_URL%"
        if errorlevel 1 exit /b 1
    )
    tar -xf "%SRC%\%ONNX_FILE%" -C "%SRC%"
    if errorlevel 1 exit /b 1
)
if not exist "%ONNX_SRC%\.ocmem-patched" (
    echo applying ONNX Runtime's ONNX patch
    pushd "%ONNX_SRC%"
    :: Some hunks are already merged into the ONNX release and are skipped, so
    :: the exit code is not meaningful for this patch.
    type "%ORT_SRC%\cmake\patches\onnx\onnx.patch" | call "%PATCH_SHIM%" -p1 --forward
    popd
    :: The hunk for onnx/common/scoped_resource.h changes the API in a way the
    :: release header already solved differently. Restore the release version so
    :: a partially applied patch cannot break the build.
    copy /y "%PREBUILT%\patches\onnx-scoped-resource.h" "%ONNX_SRC%\onnx\common\scoped_resource.h" >nul
    if errorlevel 1 exit /b 1
    :: Rejected hunks are expected for this patch; do not leave the reject files
    :: in the source tree.
    del /q /s "%ONNX_SRC%\*.rej" >nul 2>&1
    del /q /s "%ONNX_SRC%\*.orig" >nul 2>&1
    type nul > "%ONNX_SRC%\.ocmem-patched"
)

if not exist "%PROTOC%\bin\protoc.exe" (
    if not exist "%SRC%\protoc-%PROTOBUF_VERSION%-win64.zip" (
        echo downloading protoc %PROTOBUF_VERSION%
        curl -fL --retry 3 -o "%SRC%\protoc-%PROTOBUF_VERSION%-win64.zip" ^
            "https://github.com/protocolbuffers/protobuf/releases/download/v%PROTOBUF_VERSION%/protoc-%PROTOBUF_VERSION%-win64.zip"
        if errorlevel 1 exit /b 1
    )
    if not exist "%PROTOC%" mkdir "%PROTOC%"
    tar -xf "%SRC%\protoc-%PROTOBUF_VERSION%-win64.zip" -C "%PROTOC%"
    if errorlevel 1 exit /b 1
)
if not exist "%PROTOC%\bin\protoc.exe" (
    echo error: %PROTOC%\bin\protoc.exe was not produced by the extraction
    exit /b 1
)
exit /b 0

:: Resolves ONNX_URL/ONNX_FILE/ONNX_SRC and PROTOBUF_VERSION/PROTOC from the
:: dependency pins in onnxruntime/cmake/deps.txt. OCMEM_ONNX_SRC and
:: OCMEM_PROTOC skip the resolution for that dependency when already set.
:resolve_deps
if not defined OCMEM_ONNX_SRC (
    for /f "usebackq delims=" %%u in (`powershell -NoProfile -Command "$l=(Select-String -Path '%ORT_SRC%\cmake\deps.txt' -Pattern '^onnx;').Line; ($l -split ';')[1]"`) do set "ONNX_URL=%%u"
    for %%f in ("!ONNX_URL!") do set "ONNX_FILE=%%~nxf"
    for %%f in ("!ONNX_URL!") do set "ONNX_V=%%~nf"
    set "ONNX_V=!ONNX_V:v=!"
    set "ONNX_SRC=%SRC%\onnx-!ONNX_V!"
) else (
    set "ONNX_SRC=%OCMEM_ONNX_SRC%"
    if not exist "%OCMEM_ONNX_SRC%\onnx" (
        echo error: OCMEM_ONNX_SRC=%OCMEM_ONNX_SRC% is not an ONNX source tree
        exit /b 1
    )
)
if not defined OCMEM_PROTOC (
    for /f "usebackq delims=" %%v in (`powershell -NoProfile -Command "$l=(Select-String -Path '%ORT_SRC%\cmake\deps.txt' -Pattern '^protobuf;').Line; [regex]::Match(($l -split ';')[1],'/v([0-9.]+)/').Groups[1].Value"`) do set "PROTOBUF_VERSION=%%v"
    set "PROTOC=%SRC%\protoc-%PROTOBUF_VERSION%"
) else (
    set "PROTOC=%OCMEM_PROTOC%"
)
exit /b 0

::================================================================ tools
:find_visual_studio
if defined VCVARS if exist "%VCVARS%" exit /b 0
set "VS="
set "VSWHERE=%PF86%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" set "VSWHERE=%ProgramFiles%\Microsoft Visual Studio\Installer\vswhere.exe"
:: -all matters: Visual Studio 2026 reports isComplete=false, and without -all
:: vswhere then finds no instance at all and prints nothing.
if exist "%VSWHERE%" (
    for /f "usebackq delims=" %%i in (`"%VSWHERE%" -all -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do if not defined VS set "VS=%%i"
)
:: Last resort, for installs vswhere cannot see: scan the usual roots for
:: <root>\<version>\<edition>\VC\Auxiliary\Build\vcvarsall.bat.
if not defined VS (
    for /d %%r in ("%ProgramFiles%\Microsoft Visual Studio" "%PF86%\Microsoft Visual Studio") do (
        for /d %%v in ("%%~r\*") do (
            for /d %%e in ("%%v\*") do (
                if exist "%%e\VC\Auxiliary\Build\vcvarsall.bat" set "VS=%%e"
            )
        )
    )
)
if not defined VS (
    echo error: no Visual Studio C++ installation found. Install Visual Studio
    echo        with the "Desktop development with C++" workload, or set VCVARS
    echo        to the vcvarsall.bat of an existing installation.
    exit /b 1
)
set "VCVARS=%VS%\VC\Auxiliary\Build\vcvarsall.bat"
set "CMAKE=%VS%\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe"
exit /b 0

:find_cmake
if defined CMAKE if exist "%CMAKE%" exit /b 0
for /f "delims=" %%c in ('where cmake.exe 2^>nul') do if not defined CMAKE set "CMAKE=%%c"
if not defined CMAKE (
    echo error: cmake.exe not found.
    popd
    exit /b 1
)
exit /b 0

:find_7zip
if defined SEVENZIP if exist "%SEVENZIP%" exit /b 0
if defined OCMEM_7Z if exist "%OCMEM_7Z%" set "SEVENZIP=%OCMEM_7Z%" & exit /b 0
for /f "delims=" %%z in ('where 7z.exe 2^>nul') do if not defined SEVENZIP set "SEVENZIP=%%z"
if not defined SEVENZIP for /f "delims=" %%z in ('where 7zz.exe 2^>nul') do if not defined SEVENZIP set "SEVENZIP=%%z"
if not defined SEVENZIP if exist "%ProgramFiles%\7-Zip\7z.exe" set "SEVENZIP=%ProgramFiles%\7-Zip\7z.exe"
if not defined SEVENZIP if exist "%PF86%\7-Zip\7z.exe" set "SEVENZIP=%PF86%\7-Zip\7z.exe"
if not defined SEVENZIP (
    echo error: 7z.exe not found; install 7-Zip or set OCMEM_7Z.
    popd
    exit /b 1
)
exit /b 0

:find_patch
where patch.exe >nul 2>&1
if errorlevel 1 if not defined OCMEM_PATCH_EXE (
    echo error: patch.exe not found on PATH; install Git for Windows or Strawberry Perl,
    echo        or set OCMEM_PATCH_EXE to a GNU patch executable.
    popd
    exit /b 1
)
exit /b 0
