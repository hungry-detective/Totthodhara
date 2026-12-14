# The portable release: dist\Totthodhara-windows-portable.zip and its .sha256.
#
#   powershell -ExecutionPolicy Bypass -File scripts\package.ps1
#
# Both updaters (Totthodhara 2 and 3) look for EXACTLY this zip name on the
# latest release and check it against the ".sha256" beside it. Build with
# `cargo build --release` first, and raise `version` in Cargo.toml: the tag
# is v<version>.
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$exe = Join-Path $root "target\release\totthodhara.exe"
if (-not (Test-Path $exe)) { throw "Build first: cargo build --release" }

$dist = Join-Path $root "dist"
$stage = Join-Path $dist "Totthodhara"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item $exe (Join-Path $stage "Totthodhara.exe")
@"
Totthodhara v$version, portable

Run Totthodhara.exe. Everything it keeps lives next to it in the "data"
folder, so the whole folder can move to another place or PC.

Updates are looked for on GitHub and installed when you click Update.
They replace the program and never touch "data".
"@ | Set-Content -Path (Join-Path $stage "README.txt") -Encoding utf8

$zip = Join-Path $dist "Totthodhara-windows-portable.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
# Files at the zip's root: both updaters and Explorer's "Extract all" take that.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$fs = [System.IO.File]::Open($zip, [System.IO.FileMode]::Create)
$za = New-Object System.IO.Compression.ZipArchive($fs, [System.IO.Compression.ZipArchiveMode]::Create)
Get-ChildItem $stage -Recurse -File | ForEach-Object {
    $rel = $_.FullName.Substring($stage.Length + 1).Replace('\', '/')
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($za, $_.FullName, $rel, [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
}
$za.Dispose()
$fs.Dispose()
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
"$hash  Totthodhara-windows-portable.zip" | Set-Content -Path "$zip.sha256" -Encoding ascii -NoNewline
Write-Host "Packaged v${version}: $zip"
Write-Host "SHA-256: $hash"
