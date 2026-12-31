# Builds the release version and the installer: dist\SDK-Sweep-Setup-<version>.exe
# and signs it for updates: dist\update-windows.txt. Both belong in the release on GitHub.
# Needs NSIS. Uses the one in PATH, or the copy that electron-builder keeps.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$nsis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $nsis) {
    $cache = Join-Path $env:LOCALAPPDATA 'electron-builder\Cache'
    $nsis = Get-ChildItem "$cache\nsis-*\makensis.exe", "$cache\nsis-*\*\makensis.exe" -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
}
if (-not $nsis) { throw 'NSIS was not found. Install it from https://nsis.sourceforge.io and run this again.' }

# The release build compiles shaders with fxc.exe, which the Windows SDK doesn't add to PATH.
if (-not (Get-Command fxc -ErrorAction SilentlyContinue)) {
    $fxc = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName | Select-Object -Last 1
    if (-not $fxc) { throw 'fxc.exe was not found. Install the Windows SDK and run this again.' }
    $env:PATH = "$($fxc.DirectoryName);$env:PATH"
}

$version = (Select-String "$root\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
Push-Location $root
try { cargo build --release; if ($LASTEXITCODE) { throw 'The build failed.' } } finally { Pop-Location }

$dist = New-Item -ItemType Directory -Force "$root\dist"
$output = Join-Path $dist "SDK-Sweep-Setup-$version.exe"
& $nsis /V2 "/DVERSION=$version" "/DSOURCE=$root\target\release\sweep.exe" "/DOUTPUT=$output" "$PSScriptRoot\sweep.nsi"
if ($LASTEXITCODE) { throw 'The installer could not be built.' }
Write-Output $output

# What the app checks before it updates itself. It belongs next to the installer in the release.
$key = Join-Path $env:USERPROFILE '.sdk-sweep\update-key.txt'
if (Test-Path $key) {
    $signed = Join-Path $dist 'update-windows.txt'
    Push-Location $root
    try { cargo run -q --release -p sweep-update --example sign -- release $key $version $output $signed } finally { Pop-Location }
    if ($LASTEXITCODE) { throw 'The update could not be signed.' }
    Write-Output $signed
} else {
    Write-Warning "There is no key at $key, so this installer can't be offered as an update."
}
