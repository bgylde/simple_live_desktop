param(
    [ValidateSet("debug", "release")]
    [string]$Mode = "debug",
    [string]$Abis = "arm64-v8a,x86_64",
    [switch]$SkipRust
)
$ErrorActionPreference = "Stop"
$argsList = @("-X", "utf8", "tools/harmonyos/build.py", "--mode", $Mode, "--abis", $Abis)
if ($SkipRust) { $argsList += "--skip-rust" }
python @argsList
exit $LASTEXITCODE
