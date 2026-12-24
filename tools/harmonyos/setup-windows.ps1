#requires -Version 7.2
# 仅设置当前进程的交叉编译环境，宿主机编译继续使用 MSVC。
param([Parameter(Mandatory)][string] $CommandLineTools)

$ErrorActionPreference = 'Stop'
$cli = (Resolve-Path -LiteralPath $CommandLineTools).Path
$env:DEVECO_SDK_HOME = Join-Path $cli 'sdk'
$env:OHOS_NDK_HOME = Join-Path $env:DEVECO_SDK_HOME 'default/openharmony/native'
$llvm = Join-Path $env:OHOS_NDK_HOME 'llvm/bin'
foreach ($tool in 'clang.exe', 'clang++.exe', 'llvm-ar.exe', 'llvm-ranlib.exe') {
    if (!(Test-Path -LiteralPath "$llvm/$tool" -PathType Leaf)) {
        throw "缺少 HarmonyOS NDK 工具 $llvm/$tool"
    }
}
$env:PATH = "$cli\bin;$env:PATH"

# Windows 版 NDK 中自带的按架构区分的 clang 启动脚本只支持 sh。
$wrappers = (New-Item -ItemType Directory -Force -Path "$PSScriptRoot/../../target/harmonyos/ohos-bin").FullName
foreach ($arch in 'aarch64', 'x86_64') {
    $target = "${arch}_unknown_linux_ohos"
    foreach ($compiler in 'clang', 'clang++') {
        $wrapper = Join-Path $wrappers "$arch-$compiler.cmd"
        $command = '@"%OHOS_NDK_HOME%\llvm\bin\{0}.exe" -target {1}-linux-ohos "--sysroot=%OHOS_NDK_HOME%\sysroot" -D__MUSL__ %*' -f $compiler, $arch
        Set-Content -LiteralPath $wrapper -Value $command -Encoding ascii
        if ($compiler -eq 'clang') {
            [Environment]::SetEnvironmentVariable("CC_$target", $wrapper)
            [Environment]::SetEnvironmentVariable("CARGO_TARGET_$($target.ToUpperInvariant())_LINKER", $wrapper)
        } else {
            [Environment]::SetEnvironmentVariable("CXX_$target", $wrapper)
        }
    }
    [Environment]::SetEnvironmentVariable("AR_$target", "$llvm\llvm-ar.exe")
    [Environment]::SetEnvironmentVariable("RANLIB_$target", "$llvm\llvm-ranlib.exe")
}
