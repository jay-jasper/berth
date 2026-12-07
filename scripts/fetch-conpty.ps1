param(
    [string]$Version = "1.25.261109001",
    [string]$Sha256 = "3d77f535df848e44225c2a8912ac844fecb23f3057732b639f3034b587496f09",
    [ValidateSet("x64", "arm64")]
    [string]$Arch = $(if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }),
    [string]$Dest = "target/conpty"
)
$ErrorActionPreference = "Stop"
$id = "microsoft.windows.console.conpty"
$tmp = Join-Path ([IO.Path]::GetTempPath()) "berth-conpty-${Version}"
New-Item -ItemType Directory -Force -Path $tmp, $Dest | Out-Null
$Dest = (Resolve-Path -LiteralPath $Dest).Path
$nupkg = Join-Path $tmp "${id}.${Version}.nupkg"
$url = "https://api.nuget.org/v3-flatcontainer/${id}/${Version}/${id}.${Version}.nupkg"
Invoke-WebRequest -Uri $url -OutFile $nupkg -UseBasicParsing
$actual = (Get-FileHash -LiteralPath $nupkg -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $Sha256.ToLowerInvariant()) {
    throw "SHA-256 mismatch for ${nupkg}: expected ${Sha256}, got ${actual}"
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($nupkg)
try {
    $entries = "runtimes/win-${Arch}/native/conpty.dll", "build/native/runtimes/${Arch}/OpenConsole.exe"
    foreach ($name in $entries) {
        $entry = $zip.GetEntry($name)
        if (-not $entry) { throw "${name} not found in ${id} ${Version}" }
        $target = Join-Path $Dest (Split-Path $name -Leaf)
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $true)
    }
}
finally {
    $zip.Dispose()
}
$Dest
