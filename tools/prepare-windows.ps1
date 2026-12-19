#requires -Version 7.2
# 在当前 PowerShell 会话运行。只修改进程环境，供 cargo、bindgen 和 Windows SDK 使用。
[CmdletBinding()]
param(
    [string] $Sdk = "$PSScriptRoot/../target/ffmpeg-windows/sdk"
)

$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw '需要 Windows x64 的 PowerShell 7.2+' }
$Sdk = (Resolve-Path -LiteralPath $Sdk).Path
foreach ($lib in 'avcodec', 'avformat', 'avutil', 'swresample') {
    if (!(Test-Path -LiteralPath "$Sdk/lib/$lib.lib") -or
        !(Test-Path -LiteralPath "$Sdk/include/lib$lib/$lib.h") -or
        !(Get-ChildItem -LiteralPath "$Sdk/bin" -Filter "$lib-*.dll" -File)) {
        throw "FFmpeg SDK 不完整，缺少 $lib，请先运行 tools/build-ffmpeg-minimal.ps1"
    }
}

$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw '需要 Visual Studio 的 MSVC x64 工具和 Windows SDK' }
& "$vs/Common7/Tools/Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation

$llvm = @($env:LIBCLANG_PATH, "$vs/VC/Tools/Llvm/x64/bin", "$env:ProgramFiles/LLVM/bin") |
    Where-Object { $_ -and (Test-Path -LiteralPath "$_/libclang.dll") -and (Test-Path -LiteralPath "$_/clang.exe") } |
    Select-Object -First 1
if (!$llvm) { throw '请安装 Visual Studio 的 C++ Clang 工具或设置 LIBCLANG_PATH' }
$env:FFMPEG_DIR = $Sdk
$env:LIBCLANG_PATH = (Resolve-Path -LiteralPath $llvm).Path
$env:CLANG_PATH = Join-Path $env:LIBCLANG_PATH 'clang.exe'
$env:Path = "$Sdk\bin;$env:LIBCLANG_PATH;$env:Path"
Get-Command link.exe, fxc.exe, rc.exe -ErrorAction Stop | Select-Object Name, Source
