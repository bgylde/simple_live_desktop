#requires -Version 7.2
<#
在独立目录生成精简的 FFmpeg 8.1.4 Windows x64 SDK。
需要 MSYS2 的 mingw64 GCC、binutils 和基本 Unix 工具。不会调用 pacman 或设置全局环境变量。
-ReuseBuild 只适用于本机已完成 make install 的同一构建，用于重新检查、生成交付资料。
#>
[CmdletBinding()]
param(
    [string] $WorkDir = "$PSScriptRoot/../target/ffmpeg-windows",
    [string] $MsysRoot = 'C:\msys64',
    [ValidateRange(1, 6)] [int] $Jobs = 6,
    [switch] $ReuseBuild
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw '需要 64 位 Windows PowerShell 7.2 或更高版本。' }
$work = [IO.Path]::GetFullPath($WorkDir, $PWD.Path)
$msys = (Resolve-Path -LiteralPath $MsysRoot).Path
$bin = "$msys/mingw64/bin"
$sdk = "$work/sdk"
$commit = '989534991c8d2367cceb9754ac572b8dfb6723a6'
$source = "https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/$commit"
$hash = 'A6BEE51A50591E82561EFD448282D839AE0CC6206CEDE770AB1B1EBD79F0682E'
# 三个辅助包的散列来自 MSYS2 仓库数据库。只解出工具目录内的可执行文件。
$packages = [ordered]@{
    'msys/x86_64/make-4.4.1-2-x86_64.pkg.tar.zst' = '2408AF61717DAE87B00C855B132769A125C708907FC94A46BB16DAE076113E5C'
    'msys/x86_64/diffutils-3.12-1-x86_64.pkg.tar.zst' = '7902C8CE3D4DD69A0F5E98DC9D5C83C17B23314BA486169DB57EF6E2835CE3B6'
    'mingw/mingw64/mingw-w64-x86_64-nasm-2.16.03-1-any.pkg.tar.zst' = '38E54CCF9E26AAAFFECFEE3B3376B22C08FB013FBD8FAF5062B985A4FB215C81'
}
$versions = [ordered]@{
    'avcodec-62.dll' = '62.28.104'
    'avformat-62.dll' = '62.12.104'
    'avutil-60.dll' = '60.26.104'
    'swresample-6.dll' = '6.3.104'
}

function Get-CheckedArchive([string] $Url, [string] $Name, [string] $Sha256) {
    $file = Join-Path $work $Name
    if (!(Test-Path -LiteralPath $file)) {
        $partial = Join-Path $work ([IO.Path]::GetRandomFileName())
        try {
            Invoke-WebRequest -Uri $Url -OutFile $partial -MaximumRetryCount 2
            if ((Get-FileHash -LiteralPath $partial).Hash -ne $Sha256) { throw "下载校验失败 $Name" }
            Move-Item -LiteralPath $partial -Destination $file
        } finally {
            if (Test-Path -LiteralPath $partial) { Remove-Item -LiteralPath $partial }
        }
    }
    if ((Get-FileHash -LiteralPath $file).Hash -ne $Sha256) { throw "缓存校验失败 $Name" }
}

function Invoke-MinimalBuild {
    foreach ($name in 'src', 'build', 'sdk', 'tools') {
        if (Test-Path -LiteralPath "$work/$name") {
            throw "已有构建目录 $work/$name，请指定新的空白 -WorkDir，或用 -ReuseBuild 复核既有产物。"
        }
    }
    foreach ($package in $packages.GetEnumerator()) {
        Get-CheckedArchive "https://repo.msys2.org/$($package.Key)" (Split-Path $package.Key -Leaf) $package.Value
    }
    [void][IO.Directory]::CreateDirectory("$work/src")
    [void][IO.Directory]::CreateDirectory("$work/tools")
    & "$msys/usr/bin/bsdtar.exe" -xzf ffmpeg.tar.gz --strip-components 1 -C src
    if ($LASTEXITCODE -ne 0) { throw 'FFmpeg 源码解压失败' }
    foreach ($package in $packages.Keys) {
        & "$msys/usr/bin/bsdtar.exe" -xf (Split-Path $package -Leaf) -C tools --include '*/bin/*.exe'
        if ($LASTEXITCODE -ne 0) { throw "辅助工具解压失败 $package" }
    }
    # Windows 检出时脚本可能为 CRLF，Bash 需要 LF。
    $shellScript = [IO.File]::ReadAllText("$PSScriptRoot/build-ffmpeg-minimal.sh")
    [IO.File]::WriteAllText("$work/build.sh", $shellScript.ReplaceLineEndings([string][char]10))
    & "$msys/usr/bin/bash.exe" --noprofile --norc ./build.sh $Jobs
    if ($LASTEXITCODE -ne 0) { throw "FFmpeg 编译失败，请检查 $work 下的 *.log 及 build/ffbuild/config.log" }
}

function Test-MinimalSdk {
    # 构建并运行一个无窗口、无网络的小探针，使用 SDK 自身的导入库和头文件。
    $probe = @'
#include <stdio.h>
#include <string.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libswresample/swresample.h>

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "Failed: %s\n", #expr); return 1; } } while (0)
#define LIB_CHECK(name, v) do { \
    CHECK(name##_version() == v); \
    CHECK(!strcmp(name##_license(), "LGPL version 2.1 or later")); \
    CHECK(!strcmp(name##_configuration(), avutil_configuration())); \
} while (0)

static int has_protocol(const char *name) {
    void *it = NULL;
    const char *next;
    while ((next = avio_enum_protocols(&it, 0))) if (!strcmp(next, name)) return 1;
    return 0;
}

int main(void) {
    CHECK(!strcmp(av_version_info(), "n8.1.4-42-g989534991c"));
    LIB_CHECK(avcodec, AV_VERSION_INT(62, 28, 104));
    LIB_CHECK(avformat, AV_VERSION_INT(62, 12, 104));
    LIB_CHECK(avutil, AV_VERSION_INT(60, 26, 104));
    LIB_CHECK(swresample, AV_VERSION_INT(6, 3, 104));
    CHECK(avcodec_version() == LIBAVCODEC_VERSION_INT);
    CHECK(avformat_version() == LIBAVFORMAT_VERSION_INT);
    CHECK(avutil_version() == LIBAVUTIL_VERSION_INT);
    CHECK(swresample_version() == LIBSWRESAMPLE_VERSION_INT);
    CHECK(avcodec_find_decoder(AV_CODEC_ID_AAC));
    const enum AVCodecID videos[] = { AV_CODEC_ID_H264, AV_CODEC_ID_HEVC };
    for (unsigned v = 0; v < sizeof(videos) / sizeof(*videos); ++v) {
        const AVCodec *decoder = avcodec_find_decoder(videos[v]);
        CHECK(decoder);
        int d3d = 0;
        const AVCodecHWConfig *hw;
        for (int i = 0; (hw = avcodec_get_hw_config(decoder, i)); i++) {
            if (hw->device_type == AV_HWDEVICE_TYPE_D3D11VA && hw->pix_fmt == AV_PIX_FMT_D3D11)
                d3d = 1;
        }
        CHECK(d3d);
        AVCodecParserContext *parser = av_parser_init(videos[v]);
        CHECK(parser);
        av_parser_close(parser);
    }
    CHECK(av_find_input_format("flv") && av_find_input_format("mov"));
    CHECK(av_find_input_format("matroska") && av_find_input_format("mpegts"));
    CHECK(has_protocol("file") && has_protocol("tcp") && has_protocol("tls"));
    CHECK(has_protocol("http") && has_protocol("https"));
    void *it = NULL;
    const AVCodec *codec;
    while ((codec = av_codec_iterate(&it))) CHECK(!av_codec_is_encoder(codec));
    it = NULL;
    CHECK(!av_muxer_iterate(&it));
    SwrContext *swr = swr_alloc();
    CHECK(swr);
    swr_free(&swr);
    puts(avutil_configuration());
    return 0;
}
'@
    [IO.File]::WriteAllText("$work/probe.c", $probe)
    $libs = foreach ($name in $versions.Keys) {
        $lib = $name.Split('-')[0] + '.lib'
        if (Test-Path -LiteralPath "$sdk/bin/$lib") {
            Copy-Item -LiteralPath "$sdk/bin/$lib" -Destination "$sdk/lib/$lib"
            Remove-Item -LiteralPath "$sdk/bin/$lib"
        }
        if (!(Test-Path -LiteralPath "$sdk/lib/$lib" -PathType Leaf)) { throw "缺少导入库 $lib" }
        "sdk/lib/$lib"
    }
    & "$bin/gcc.exe" -std=c17 -static-libgcc -I sdk/include probe.c @libs -o probe.exe
    if ($LASTEXITCODE -ne 0) { throw 'SDK 探针编译失败' }
    $env:Path = "$sdk/bin;$env:SystemRoot\System32"
    $configuration = & "$work/probe.exe"
    if ($LASTEXITCODE -ne 0 -or !$configuration) { throw "FFmpeg 能力检查失败 $LASTEXITCODE" }
    if ($configuration -match '--enable-(gpl|nonfree|version3)' -or $configuration -notmatch '--enable-schannel') {
        throw 'FFmpeg 许可证或 TLS 配置与预期不符'
    }
    $configuration
}

function Export-BuildDetails([string] $Configuration) {
    $output = [IO.Directory]::CreateDirectory("$sdk/share/licenses/ffmpeg").FullName
    $dlls = foreach ($name in $versions.Keys) {
        $file = Get-Item -LiteralPath "$sdk/bin/$name"
        $localPath = [IO.Path]::GetFullPath("$work/src").Replace('\','/')
        $contents = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($file.FullName))
        if ($contents.Contains($localPath, [StringComparison]::OrdinalIgnoreCase) -or
            !$contents.Contains('ffmpeg/lib')) { throw "未应用 FFmpeg 编译路径映射，请重新构建 $name" }
        $pe = & "$bin/objdump.exe" -p $file.FullName
        if ($LASTEXITCODE -ne 0 -or !($pe -match 'file format pei-x86-64')) { throw "架构异常 $name" }
        $deps = foreach ($line in $pe) {
            if ($line -match 'DLL Name:\s*(\S+)') {
                $dep = $Matches[1]
                if ($dep -notin $versions.Keys -and !(Test-Path -LiteralPath "$env:SystemRoot/System32/$dep")) {
                    throw "未随包提供的依赖 $dep"
                }
                $dep
            }
        }
        if (!$deps) { throw "无法确定导入项 $name" }
        [ordered]@{
            name = $name
            version = $versions[$name]
            bytes = $file.Length
            sha256 = (Get-FileHash -LiteralPath $file.FullName).Hash
            dependencies = @($deps)
        }
    }
    $compiler = & "$bin/gcc.exe" -dumpfullversion
    if ($LASTEXITCODE -ne 0) { throw '读取编译器版本失败' }
    $linker = & "$bin/ld.exe" --version
    if ($LASTEXITCODE -ne 0) { throw '读取链接器版本失败' }
    $details = [ordered]@{
        version = 'n8.1.4-42-g989534991c'
        commit = $commit
        source_sha256 = $hash
        source_url = $source
        source_changes = @()
        license = 'LGPL-2.1-or-later'
        target = 'x86_64-w64-mingw32'
        gcc = $compiler
        linker = $linker[0]
        make = @('ECFLAGS=-ffile-prefix-map=<absolute-source-directory>=ffmpeg', 'EXTRALIBS=-l:libwinpthread.a')
        tools = $packages
        configure = @(Get-Content -LiteralPath "$work/configure-options.txt")
        runtime_configuration = $Configuration
        dlls = $dlls
    }
    foreach ($name in 'COPYING.LGPLv2.1', 'LICENSE.md') {
        Copy-Item -LiteralPath "$work/src/$name" -Destination $output
    }
    $licenses = "$msys/mingw64/share/licenses"
    Copy-Item -LiteralPath "$licenses/winpthreads/COPYING" -Destination "$output/COPYING.winpthreads"
    # 不同版本的 MSYS2 分别由 gcc 和 gcc-libs 提供运行时许可。
    $gccLicenseDir = @("$licenses/gcc", "$licenses/gcc-libs") |
        Where-Object { (Test-Path -LiteralPath "$_/COPYING.RUNTIME") -and (Test-Path -LiteralPath "$_/COPYING3") } |
        Select-Object -First 1
    if (!$gccLicenseDir) { throw "缺少 GCC 运行时许可，请检查 $licenses" }
    foreach ($name in 'COPYING.RUNTIME', 'COPYING3') {
        Copy-Item -LiteralPath "$gccLicenseDir/$name" -Destination "$output/$name"
    }
    foreach ($name in 'build-ffmpeg-minimal.ps1', 'build-ffmpeg-minimal.sh') {
        Copy-Item -LiteralPath "$PSScriptRoot/$name" -Destination $output
    }
    $readme = "$PSScriptRoot/build-ffmpeg-minimal.md"
    if (!(Test-Path -LiteralPath $readme)) { $readme = "$PSScriptRoot/README.md" }
    Copy-Item -LiteralPath $readme -Destination "$output/README.md"
    $details | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath "$output/build.json" -Encoding utf8
    Write-Output "FFmpeg SDK 已核验 $sdk"
    foreach ($dll in $dlls) { Write-Output "$($dll.name) $($dll.bytes) $($dll.sha256)" }
}

foreach ($tool in "$msys/usr/bin/bash.exe", "$msys/usr/bin/bsdtar.exe", "$bin/gcc.exe", "$bin/objdump.exe") {
    if (!(Test-Path -LiteralPath $tool -PathType Leaf)) { throw "缺少构建工具 $tool" }
}
[void][IO.Directory]::CreateDirectory($work)
$oldPath = $env:Path
$oldSystem = $env:MSYSTEM
Push-Location -LiteralPath $work
try {
    Get-CheckedArchive $source 'ffmpeg.tar.gz' $hash
    $env:MSYSTEM = 'MINGW64'
    $env:Path = "$msys/usr/bin;$bin;$env:SystemRoot\System32"
    if (!$ReuseBuild) { Invoke-MinimalBuild }
    $configuration = Test-MinimalSdk
    $env:Path = "$msys/usr/bin;$bin;$env:SystemRoot\System32"
    Export-BuildDetails $configuration
} finally {
    Pop-Location
    $env:Path = $oldPath
    $env:MSYSTEM = $oldSystem
}
