# Download official scrcpy win64 binaries into assets/ (verified by SHA256).
# Source: Genymobile/scrcpy GitHub releases only. No third-party mirrors.
$ErrorActionPreference = "Stop"

$Version = "v5.1"
$ZipName = "scrcpy-win64-v5.1.zip"
$Url = "https://github.com/Genymobile/scrcpy/releases/download/$Version/$ZipName"
$ExpectedSha256 = "c605b06a5875f54dcceecc499dcee0eca0e3102ecfacf738660c12dbcbdc78d4"

$Root = Split-Path -Parent $PSScriptRoot
$Assets = Join-Path $Root "assets"
$Tmp = Join-Path $env:TEMP $ZipName

Write-Host "Downloading $Url"
Invoke-WebRequest -Uri $Url -OutFile $Tmp

$Actual = (Get-FileHash -Algorithm SHA256 $Tmp).Hash.ToLower()
if ($Actual -ne $ExpectedSha256) {
    throw "SHA256 mismatch: expected $ExpectedSha256, got $Actual. Refusing to use this download."
}
Write-Host "SHA256 OK: $Actual"

$Extract = Join-Path $env:TEMP "scrcpy-win64-extract"
if (Test-Path $Extract) { Remove-Item $Extract -Recurse -Force }
Expand-Archive -Path $Tmp -DestinationPath $Extract

New-Item -ItemType Directory -Force -Path $Assets | Out-Null
$Keep = @("scrcpy.exe", "adb.exe", "scrcpy-server", "LICENSE.txt")
Get-ChildItem -Path $Extract -Recurse -File | Where-Object {
    $Keep -contains $_.Name -or $_.Extension -eq ".dll"
} | ForEach-Object {
    Copy-Item $_.FullName -Destination (Join-Path $Assets $_.Name) -Force
    Write-Host "assets/$($_.Name)"
}
Write-Host "Done. Now: cargo build --release"
