#requires -Version 7.2
<#
从 x64 Release 构建制作 Windows 安装包、便携 ZIP、FFmpeg 源码及 SHA-256。
需要 MSVC、Windows SDK、Python 3.11+、rust-docs 和 Inno Setup 6.3+。
默认从 FFMPEG_DIR 或 target/ffmpeg-windows/sdk 读取已验证的精简 SDK。
#>
param(
    [string] $OutputDir,
    [string] $FFmpegDir = $env:FFMPEG_DIR,
    [string] $IsccPath,
    [switch] $SkipInstaller
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw '打包需要 x64 Windows PowerShell 7.2+' }
$root = [IO.Path]::GetFullPath("$PSScriptRoot/..")
$package = 'simple_live_desktop'
$displayName = 'Simple Live'
$binary = "$displayName CLI.exe"
$launcher = "$displayName.exe"
$appRoot = "$root/apps/$package"
$meta = & cargo metadata --locked --offline --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" |
    ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw '无法读取 Cargo 工作区' }
$version = ($meta.packages | Where-Object name -eq $package).version
if ($version -cnotmatch '^([0-9]+\.[0-9]+\.[0-9]+)(?:-[0-9A-Za-z.-]+)?$') { throw "无法识别版本 $version" }
$numericVersion = $Matches[1]
$releaseVersion = if ($env:SIMPLE_LIVE_RELEASE_VERSION) { $env:SIMPLE_LIVE_RELEASE_VERSION.Trim() } else { $version }
if ($releaseVersion -cnotmatch '^([0-9]+\.[0-9]+\.[0-9]+)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$' -or $Matches[1] -cne $numericVersion) {
    throw "发布版本 $releaseVersion 与工作区版本 $version 不一致"
}
$namePrefix = "$package-$releaseVersion-windows-x64"
if (!$FFmpegDir) { $FFmpegDir = "$root/target/ffmpeg-windows/sdk" }
$sdk = (Resolve-Path -LiteralPath $FFmpegDir).Path
$exe = (Get-Item -LiteralPath "$($meta.target_directory)/release/$package.exe").FullName
if (!$SkipInstaller) {
    if (!$IsccPath) {
        $compiler = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        $IsccPath = if ($compiler) { $compiler.Source } else { "${env:ProgramFiles(x86)}/Inno Setup 6/ISCC.exe" }
    }
    if (!(Test-Path -LiteralPath $IsccPath -PathType Leaf)) { throw '未找到 Inno Setup，请通过 -IsccPath 指定 ISCC.exe' }
}
if (!$OutputDir) { $OutputDir = "$root/target/packages/windows-$(Get-Date -Format yyyyMMdd-HHmmss-fff)" }
if (Test-Path -LiteralPath $OutputDir) { throw "输出目录已存在，拒绝覆盖 $OutputDir" }
$out = (New-Item -ItemType Directory -Path $OutputDir).FullName
$dist = [IO.Directory]::CreateDirectory("$out/dist").FullName
$stage = [IO.Directory]::CreateDirectory("$out/files").FullName
$work = [IO.Directory]::CreateDirectory("$out/build").FullName
$notices = [IO.Directory]::CreateDirectory("$stage/licenses/ffmpeg").FullName
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw '缺少 Visual Studio MSVC x64 工具' }
$vcVersion = (Get-Content -LiteralPath "$vs/VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt" -Raw).Trim()
$crtVersion = (Get-Content -LiteralPath "$vs/VC/Auxiliary/Build/Microsoft.VCRedistVersion.default.txt" -Raw).Trim()
$vc = "$vs/VC/Tools/MSVC/$vcVersion"
$tools = "$vc/bin/Hostx64/x64"
$redist = Get-Item -Path "$vs/VC/Redist/MSVC/$crtVersion/x64/Microsoft.VC*.CRT"
$kits = Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' -Name KitsRoot10
$kitVersion = Get-ChildItem -LiteralPath "$kits/Include" -Directory |
    Where-Object { (Test-Path -LiteralPath "$_/um/windows.h") -and (Test-Path -LiteralPath "$kits/Lib/$($_.Name)/ucrt/x64") } |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1 -ExpandProperty Name
if (!$kitVersion) { throw '缺少 Windows SDK x64 头文件或库' }

function Get-Digest([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

function Get-Imports([string] $Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) { throw "非 x64 PE $Path" }
    } finally { $reader.Dispose() }
    $lines = & "$tools/dumpbin.exe" /nologo /dependents $Path
    if ($LASTEXITCODE -ne 0) { throw "无法检查导入表 $Path" }
    $imports = $lines | ForEach-Object {
        if ($_ -match '^\s+([\w.-]+\.dll)\s*$') { $Matches[1].ToLowerInvariant() }
    } | Sort-Object -Unique
    if (!$imports) { throw "未取到导入表 $Path" }
    $imports
}

function New-Launcher {
    # 编译进静态启动器，启动时无需解析本地 JSON 或运行 PowerShell。
    Get-ChildItem -LiteralPath $stage -File | Sort-Object Name | ForEach-Object {
        '    {L"' + $_.Name + '", L"' + (Get-Digest $_.FullName) + '"},'
    } | Set-Content -LiteralPath "$work/payload.inc" -Encoding ascii
    $include = "$kits/Include/$kitVersion"
    $lib = "$kits/Lib/$kitVersion"
    $options = @('/nologo', '/std:c++17', '/MT', '/EHsc', '/utf-8', '/O2', '/W4', '/WX',
        "/I$work", "/I$vc/include", "/I$include/ucrt", "/I$include/shared", "/I$include/um",
        "/Fo$work/launcher.obj", "/Fe$stage/$launcher", "$PSScriptRoot/package/launcher.cpp", "$work/desktop.res",
        '/link', "/LIBPATH:$vc/lib/x64", "/LIBPATH:$lib/ucrt/x64", "/LIBPATH:$lib/um/x64",
        'bcrypt.lib', 'user32.lib', '/SUBSYSTEM:WINDOWS', '/ENTRY:wmainCRTStartup')
    $originalPath = $env:PATH
    Push-Location -LiteralPath $work
    try {
        $env:PATH = "$tools;$originalPath"
        $resources = @('/nologo', "/dVERSION_NUM=$($numericVersion.Replace('.',',')),0", "/dVERSION_TEXT=$version",
            "/i$appRoot", "/fo$work/desktop.res", "$appRoot/desktop.rc")
        & "$kits/bin/$kitVersion/x64/rc.exe" @resources | Out-Host
        if ($LASTEXITCODE -ne 0) { throw '应用资源编译失败' }
        & "$tools/cl.exe" @options | Out-Host
        if ($LASTEXITCODE -ne 0) { throw '静态启动器编译失败' }
    } finally {
        $env:PATH = $originalPath
        Pop-Location
    }
}

$ffmpeg = 'avcodec-62.dll', 'avformat-62.dll', 'avutil-60.dll', 'swresample-6.dll'
$hashes = @{}
foreach ($name in 'COPYING.LGPLv2.1','COPYING.RUNTIME','COPYING.winpthreads','COPYING3','LICENSE.md','build.json') {
    Copy-Item -LiteralPath "$sdk/share/licenses/ffmpeg/$name" -Destination $notices
}
Copy-Item -LiteralPath "$PSScriptRoot/build-ffmpeg-minimal.ps1","$PSScriptRoot/build-ffmpeg-minimal.sh" -Destination $notices
Copy-Item -LiteralPath "$PSScriptRoot/build-ffmpeg-minimal.md" -Destination "$notices/README.md"
$build = Get-Content -LiteralPath "$notices/build.json" -Raw | ConvertFrom-Json
$required = @{
    decoder = @('h264','hevc','aac')
    parser = @('h264','hevc','aac')
    demuxer = @('flv','mpegts','mov','matroska')
    hwaccel = @('h264_d3d11va2','hevc_d3d11va2')
}
foreach ($kind in $required.Keys) {
    $prefix = "--enable-$kind="
    $enabled = @($build.configure | Where-Object { $_.StartsWith($prefix) } |
        ForEach-Object { $_.Substring($prefix.Length).Split(',') })
    foreach ($featureName in $required[$kind]) {
        if ($featureName -notin $enabled) { throw "精简 SDK 清单缺少 $kind $featureName，请按 build-ffmpeg-minimal.md 重建" }
    }
}
foreach ($dll in $build.dlls) { $hashes[$dll.name] = $dll.sha256 }
$source = "$dist/ffmpeg-windows-x64.tar.gz"
[IO.File]::Copy("$sdk/../ffmpeg.tar.gz", $source)
if ((Get-Digest $source) -ne $build.source_sha256) { throw 'FFmpeg 对应源码散列不符' }
if ($hashes.Count -ne $ffmpeg.Count) { throw 'FFmpeg SDK 清单数量不符' }
foreach ($name in $ffmpeg) {
    [IO.File]::Copy("$sdk/bin/$name", "$stage/$name")
    if ((Get-Digest "$stage/$name") -ne $hashes[$name]) { throw "FFmpeg 散列不符 $name" }
}
[IO.File]::Copy($exe, "$stage/$binary")

# 不把「恰好在 System32 中」当作系统库的充分条件。VC 运行库只从 VS Redist 目录取。
$system = @(
    'advapi32','bcrypt','bcryptprimitives','cfgmgr32','combase','comctl32','crypt32','d2d1','d3d11',
    'd3dcompiler_47','dcomp','dnsapi','dwmapi','dwrite','dxgi','gdi32','icuuc','imm32','iphlpapi',
    'kernel32','msimg32','msvcrt','ncrypt','ntdll','ole32','oleaut32','rpcrt4','secur32','shell32',
    'shlwapi','uiautomationcore','user32','userenv','usp10','winmm','ws2_32','xinput1_4'
) | ForEach-Object { "$_.dll" }
$pending = [Collections.Generic.Queue[string]]::new()
$pending.Enqueue($binary)
$imports = [ordered]@{}
$vcFiles = [ordered]@{}
while ($pending.Count) {
    $module = $pending.Dequeue()
    if ($imports.Contains($module)) { continue }
    $imports[$module] = @(Get-Imports "$stage/$module")
    foreach ($dep in $imports[$module]) {
        if ($dep -match '^(api|ext)-ms-win-') { continue }
        if ($dep -in $system -and (Test-Path -LiteralPath "$([Environment]::SystemDirectory)/$dep" -PathType Leaf)) { continue }
        if ($dep -match '^(vcruntime|msvcp|concrt)140(_[12])?\.dll$' -and !$vcFiles.Contains($dep)) {
            $src = Get-Item -LiteralPath "$redist/$dep"
            [IO.File]::Copy($src.FullName, "$stage/$dep")
            $vcFiles[$dep] = [ordered]@{
                source = "VC/Redist/MSVC/$crtVersion/x64/$($redist.Name)/$dep"
                version = $src.VersionInfo.FileVersion
                copyright = $src.VersionInfo.LegalCopyright
            }
        }
        if ($dep -notin $ffmpeg -and !$vcFiles.Contains($dep)) { throw "未核实的运行库 $dep 来自 $module" }
        $pending.Enqueue($dep)
    }
}
foreach ($name in $ffmpeg) {
    if ($name -notin $imports[$binary]) { throw "播放器未动态导入 $name" }
}
New-Launcher
foreach ($name in $launcher, $binary) {
    $info = (Get-Item -LiteralPath "$stage/$name").VersionInfo
    if ($info.ProductName -cne $displayName -or $info.FileDescription -cne $displayName -or $info.ProductVersion -cne $version) {
        throw "应用名称或版本资源不符，请重新构建 $name"
    }
}
$imports[$launcher] = @(Get-Imports "$stage/$launcher")
foreach ($dep in $imports[$launcher]) {
    if ($dep -notin $system -and $dep -notmatch '^(api|ext)-ms-win-') { throw "启动器引入了非系统依赖 $dep" }
}
$vcFiles | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$stage/licenses/msvc.json"
Copy-Item -LiteralPath "$PSScriptRoot/package/README.md" -Destination $stage
& python.exe -I -B -X utf8 "$PSScriptRoot/package/notices.py" $stage | Out-Host
if ($LASTEXITCODE -ne 0) { throw '许可材料收集失败' }

$files = @(Get-ChildItem -LiteralPath $stage -File -Recurse | Sort-Object FullName | ForEach-Object {
    [ordered]@{ path = [IO.Path]::GetRelativePath($stage,$_.FullName).Replace('\','/')
        bytes = $_.Length; sha256 = Get-Digest $_.FullName }
})
[ordered]@{
    component = $package; version = $releaseVersion; arch = 'x86_64-pc-windows-msvc'; msvc = $vcVersion; sdk = $kitVersion
    imports = $imports; files = $files
} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath "$stage/manifest.json"
# 启动器重置 PATH，并由 Windows 加载随包 DLL。--help 不创建窗口或访问站点。
$help = & "$stage/$launcher" --help | Out-String
if ($LASTEXITCODE -ne 0 -or $help -notmatch '--offline' -or ($help -split '\r?\n')[0] -cne "$displayName $version") {
    throw "打包后的客户端启动失败或名称、版本不符，退出码 $LASTEXITCODE"
}

$zip = "$dist/$namePrefix.zip"
[IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [IO.Compression.CompressionLevel]::SmallestSize, $false)
if (!$SkipInstaller) {
    $compilerOptions = @(
        '/Qp', "/DDisplayName=$displayName", "/DAppVersion=$releaseVersion", "/DVersionInfo=$numericVersion", "/DStage=$stage",
        "/O$dist", "/F$namePrefix-setup", "$PSScriptRoot/package/windows.iss"
    )
    & $IsccPath @compilerOptions | Out-Host
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath "$dist/$namePrefix-setup.exe" -PathType Leaf)) {
        throw "Inno Setup 打包失败，退出码 $LASTEXITCODE"
    }
}
foreach ($file in (Get-ChildItem -LiteralPath $dist -File)) {
    # Linux 发布任务使用 sha256sum 校验，文件名后只写 LF。
    "$(Get-Digest $file.FullName)  $($file.Name)`n" |
        Set-Content -LiteralPath "$($file.FullName).sha256" -NoNewline -Encoding ascii
}
Write-Output $dist
