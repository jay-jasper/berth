# Windows 安装包：编译、收齐文件（含随包的 ConPTY、第三方许可声明），用 WiX v5 打成 MSI。
# 用法：scripts/package-windows.ps1 [-Out target/dist] [-Arch x64]
# 要：Rust（MSVC）、.NET SDK（装 wix 命令）、cargo-about。签名：设了 BERTH_SIGN_CMD 就对每个 exe 和 MSI 跑一遍
#（例如 `signtool sign /fd sha256 /tr http://timestamp.digicert.com /td sha256 /a`，文件路径接在最后）。
param(
    [string]$Out = "target/dist",
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64"
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $root

$triple = if ($Arch -eq "arm64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
$version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

cargo build --release --target $triple -p berth-app -p berth-cli -p berthd -p berth-pty
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$stage = Join-Path $root "target/msi-stage"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $stage, $Out | Out-Null
foreach ($exe in "berth-app.exe", "berth.exe", "berthd.exe", "berth-pty.exe") {
    Copy-Item "target/$triple/release/$exe" $stage
}
& "$PSScriptRoot/fetch-conpty.ps1" -Arch $Arch -Dest $stage
Copy-Item packaging/windows/berth.ico $stage
& sh scripts/third-party.sh (Join-Path $stage "THIRD_PARTY_LICENSES.html")
if ($LASTEXITCODE -ne 0) { throw "third-party notices failed" }

function Sign($path) {
    if ($env:BERTH_SIGN_CMD) {
        Invoke-Expression "$($env:BERTH_SIGN_CMD) `"$path`""
        if ($LASTEXITCODE -ne 0) { throw "signing $path failed" }
    }
}
Get-ChildItem $stage -Filter *.exe | Where-Object { $_.Name -ne "OpenConsole.exe" } | ForEach-Object { Sign $_.FullName }

if (-not (Get-Command wix -ErrorAction SilentlyContinue)) {
    dotnet tool install --global wix --version 5.0.2
    $env:PATH = "$env:PATH;$env:USERPROFILE\.dotnet\tools"
}
$msi = Join-Path (Resolve-Path $Out) "Berth-$version-$Arch.msi"
wix build packaging/windows/berth.wxs -arch $Arch -d "Version=$version" -bindpath $stage -o $msi
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
Sign $msi
Write-Output $msi
