# Makes the Windows installer, which the updater runs too.
#
#   packaging/windows.ps1 PROGRAM COMMAND LICENSES OUT
#
# PROGRAM is Jolt's release build, COMMAND that of crates/jolt-command, LICENSES the folder that licenses.sh makes. Needs
# NSIS.
param([Parameter(Mandatory)] $Program, [Parameter(Mandatory)] $CommandProgram, [Parameter(Mandatory)] $Licenses, [Parameter(Mandatory)] $Out)
$ErrorActionPreference = 'Stop'

# Through a pipe, as a program without a console writes to nothing else.
$version = (& $Program --version | Out-String).Trim() -replace '^Jolt ', ''
if ($version -notmatch '^\d+\.\d+\.\d+') { throw "$Program does not tell its version: '$version'" }
$numbers = $Matches[0] + '.0'
if (-not (Get-Item "$Licenses/crates.txt").Length) { throw "$Licenses is not from licenses.sh" }
$canary = $version.Contains('-canary')
$name = if ($canary) { 'Jolt Canary' } else { 'Jolt' }
$id = if ($canary) { 'com.jolteditor.JoltCanary' } else { 'com.jolteditor.Jolt' }
$command = if ($canary) { 'jolt-canary' } else { 'jolt' }
# The processor that the program is for is in its header, after the signature `PE\0\0`, whose place is at 0x3C.
$header = [IO.File]::ReadAllBytes((Resolve-Path $Program))
$machine = switch ([BitConverter]::ToUInt16($header, [BitConverter]::ToInt32($header, 0x3C) + 4)) {
    0x8664 { 'x86_64' }
    0xAA64 { 'aarch64' }
    default { throw "$Program is for another processor: $_" }
}

# The logo on black for the installer's last page. The sizes are those of 109 x 193 dialog units at each
# DPI, in the font MS Shell Dlg of 8 points.
function Save-Pictures($folder) {
    Add-Type -AssemblyName System.Drawing
    $logo = [Drawing.Image]::FromFile("$PSScriptRoot/icon/stacked-on-black.png")
    foreach ($size in (96, 164, 314), (120, 218, 386), (144, 245, 483), (168, 300, 579), (192, 327, 603)) {
        $dpi, $width, $height = $size
        $picture = [Drawing.Bitmap]::new($width, $height, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
        $graphics = [Drawing.Graphics]::FromImage($picture)
        $graphics.Clear([Drawing.ColorTranslator]::FromHtml('#111317'))
        $graphics.InterpolationMode = 'HighQualityBicubic'
        $graphics.PixelOffsetMode = 'HighQuality'
        $across = [math]::Round($width * 0.86)
        $down = [math]::Round($across * $logo.Height / $logo.Width)
        $graphics.DrawImage($logo, [int](($width - $across) / 2), [int](($height - $down) / 2), [int]$across, [int]$down)
        $picture.Save("$folder/$dpi.bmp", [Drawing.Imaging.ImageFormat]::Bmp)
        $graphics.Dispose()
        $picture.Dispose()
    }
    $logo.Dispose()
}

$files = Join-Path ([IO.Path]::GetTempPath()) "jolt-$([guid]::NewGuid())"
$pictures = "$files-pictures"
New-Item -ItemType Directory $files, $pictures, $Out -Force | Out-Null
try {
    Save-Pictures $pictures
    Copy-Item $Program "$files/jolt.exe"
    New-Item -ItemType Directory "$files/bin" | Out-Null
    Copy-Item $CommandProgram "$files/bin/$command.exe"
    Copy-Item $Licenses "$files/licenses" -Recurse
    Set-Content "$files/install.json" '{ "updates": "self" }' -Encoding ascii
    $kilobytes = [math]::Ceiling((Get-ChildItem $files -Recurse -File | Measure-Object Length -Sum).Sum / 1kb)
    $installer = Join-Path (Resolve-Path $Out) "jolt-$version-windows-$machine.exe"
    $icon = Resolve-Path "$PSScriptRoot/icon/$command.ico"
    $makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
    if (-not $makensis) { $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe" }
    & $makensis -V2 -WX "-DNAME=$name" "-DID=$id" "-DCOMMAND=$command" "-DVERSION=$version" "-DNUMBERS=$numbers" `
        "-DKILOBYTES=$kilobytes" "-DMACHINE=$machine" "-DFILES=$files" "-DPICTURES=$pictures" "-DICON=$icon" "-DOUT=$installer" "$PSScriptRoot/windows.nsi"
    if ($LASTEXITCODE) { throw "makensis ended with $LASTEXITCODE" }
    Write-Output $installer
} finally {
    Remove-Item $files, $pictures -Recurse -Force
}
