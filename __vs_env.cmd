:: Sets up the Visual Studio build environment for one MSVC target.
::
::   call __vs_env.cmd x86_64-pc-windows-msvc
::   call __vs_env.cmd i686-pc-windows-msvc
::   call __vs_env.cmd aarch64-pc-windows-msvc
::
:: rustc can usually locate the MSVC tools by itself, but the C build scripts of
:: crates such as ring, mimalloc and libsqlite3-sys read INCLUDE/LIB/PATH from
:: the environment. Calling vcvarsall first makes those match the target, and on
:: ARM64 it also puts the cross tools (and Visual Studio's clang, which ring
:: needs) on PATH.
::
:: Returns 0 when the environment was set up, 1 when Visual Studio or the
:: requested toolset is unavailable. Callers should warn and keep going: rustc
:: may still find a usable toolchain on its own.
::
:: Echo is deliberately left alone: the callers echo their commands, so every
:: line here is prefixed with @ instead of turning echo off for them.

@set "VS_TRIPLE=%~1"
@if not defined VS_TRIPLE (
    @echo usage: call __vs_env.cmd ^<msvc-target-triple^>
    @exit /b 1
)

@set "VS_ARCH="
@if /i "%VS_TRIPLE%"=="x86_64-pc-windows-msvc"  set "VS_ARCH=x64"
@if /i "%VS_TRIPLE%"=="aarch64-pc-windows-msvc" set "VS_ARCH=x64_arm64"
@if /i "%VS_TRIPLE%"=="i686-pc-windows-msvc"    set "VS_ARCH=x86"
@if not defined VS_ARCH (
    @echo warning: %VS_TRIPLE% is not an MSVC target; no Visual Studio environment to set.
    @exit /b 1
)

@if not defined VCVARS call :find_visual_studio
@if not defined VCVARS (
    @echo warning: no Visual Studio C++ installation found; letting rustc find the toolchain.
    @exit /b 1
)

@call "%VCVARS%" %VS_ARCH% >nul
@if errorlevel 1 (
    @echo warning: "%VCVARS%" %VS_ARCH% failed; letting rustc find the toolchain.
    @exit /b 1
)

:: ring (via rustls) needs clang to assemble ARM64 code; cl.exe cannot.
@if /i "%VS_TRIPLE%"=="aarch64-pc-windows-msvc" if defined VS if exist "%VS%\VC\Tools\Llvm\x64\bin\clang.exe" (
    @set "PATH=%VS%\VC\Tools\Llvm\x64\bin;%PATH%"
    @set "CC_aarch64-pc-windows-msvc=clang"
    @set "CC_aarch64_pc_windows_msvc=clang"
)

@exit /b 0

:find_visual_studio
@if defined VCVARS if exist "%VCVARS%" exit /b 0
@set "VS="
@if not defined PF86 set "PF86=%ProgramFiles(x86)%"
@set "VSWHERE=%PF86%\Microsoft Visual Studio\Installer\vswhere.exe"
@if not exist "%VSWHERE%" set "VSWHERE=%ProgramFiles%\Microsoft Visual Studio\Installer\vswhere.exe"
:: -all is required for Visual Studio 2026, which reports isComplete=false and
:: is otherwise invisible to vswhere.
@if exist "%VSWHERE%" (
    @for /f "usebackq delims=" %%i in (`"%VSWHERE%" -all -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do @if not defined VS set "VS=%%i"
)
:: Last resort for installs vswhere cannot see.
@if not defined VS (
    @for /d %%r in ("%ProgramFiles%\Microsoft Visual Studio" "%PF86%\Microsoft Visual Studio") do (
        @for /d %%v in ("%%~r\*") do (
            @for /d %%e in ("%%v\*") do (
                @if exist "%%e\VC\Auxiliary\Build\vcvarsall.bat" set "VS=%%e"
            )
        )
    )
)
@if not defined VS exit /b 1
@set "VCVARS=%VS%\VC\Auxiliary\Build\vcvarsall.bat"
@exit /b 0
