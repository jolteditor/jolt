# Makes the Windows installer, which the updater runs too.
#
#   packaging/windows.ps1 PROGRAM LICENSES OUT
#
# PROGRAM is Jolt's release build, LICENSES the folder that licenses.sh makes. Needs NSIS.
param([Parameter(Mandatory)] $Program, [Parameter(Mandatory)] $Licenses, [Parameter(Mandatory)] $Out)
$ErrorActionPreference = 'Stop'

# Through a pipe, as a program without a console writes to nothing else.
$version = (& $Program --version | Out-String).Trim() -replace '^Jolt ', ''
if ($version -notmatch '^\d+\.\d+\.\d+') { throw "$Program does not tell its version: '$version'" }
$numbers = $Matches[0] + '.0'
if (-not (Get-Item "$Licenses/crates.txt").Length) { throw "$Licenses is not from licenses.sh" }
$nightly = $version.Contains('-nightly')
$name = if ($nightly) { 'Jolt Nightly' } else { 'Jolt' }
$id = if ($nightly) { 'com.jolteditor.JoltNightly' } else { 'com.jolteditor.Jolt' }
$command = if ($nightly) { 'jolt-nightly' } else { 'jolt' }

$files = Join-Path ([IO.Path]::GetTempPath()) "jolt-$([guid]::NewGuid())"
New-Item -ItemType Directory $files, $Out -Force | Out-Null
try {
    Copy-Item $Program "$files/jolt.exe"
    Copy-Item $Licenses "$files/licenses" -Recurse
    Set-Content "$files/install.json" '{ "updates": "self" }' -Encoding ascii
    $kilobytes = [math]::Ceiling((Get-ChildItem $files -Recurse -File | Measure-Object Length -Sum).Sum / 1kb)
    $installer = Join-Path (Resolve-Path $Out) "jolt-$version-windows-x86_64.exe"
    $icon = Resolve-Path "$PSScriptRoot/icon/jolt.ico"
    $makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
    if (-not $makensis) { $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe" }
    & $makensis -V2 -WX "-DNAME=$name" "-DID=$id" "-DCOMMAND=$command" "-DVERSION=$version" "-DNUMBERS=$numbers" `
        "-DKILOBYTES=$kilobytes" "-DFILES=$files" "-DICON=$icon" "-DOUT=$installer" "$PSScriptRoot/windows.nsi"
    if ($LASTEXITCODE) { throw "makensis ended with $LASTEXITCODE" }
    Write-Output $installer
} finally {
    Remove-Item $files -Recurse -Force
}
