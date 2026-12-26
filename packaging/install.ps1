# Installs Jolt on Windows, for the current user. It updates itself from then on.
#
#   irm https://updates.jolteditor.com/install.ps1 | iex
#
# $env:JOLT_CHANNEL = 'nightly' installs the nightly version, beside the stable one. $env:JOLT_INSTALL_DIR names another
# folder to install into than %LOCALAPPDATA%\Programs\Jolt. Works with Windows PowerShell 5.1 too.

function Install-Jolt {
    $ErrorActionPreference = 'Stop'
    # Its progress bar makes downloads many times slower in 5.1.
    $ProgressPreference = 'SilentlyContinue'
    $updates = if ($env:JOLT_UPDATES) { $env:JOLT_UPDATES } else { 'https://updates.jolteditor.com' }
    $channel = if ($env:JOLT_CHANNEL) { $env:JOLT_CHANNEL } else { 'stable' }
    if ($channel -notin 'stable', 'nightly') { throw "There is no channel ""$channel"": it is stable or nightly." }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Jolt needs a 64-bit version of Windows.' }
    if ([Net.ServicePointManager]::SecurityProtocol -ne 0) {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    }

    # A line for each platform: its name, the file's SHA-256 and the address.
    $list = Join-Path ([IO.Path]::GetTempPath()) "jolt-$([guid]::NewGuid()).txt"
    $installer = [IO.Path]::ChangeExtension($list, 'exe')
    try {
        Invoke-WebRequest "$updates/$channel.txt" -OutFile $list -UseBasicParsing
        $platform, $hash, $url = (Get-Content $list | Where-Object { $_ -match '^windows-x86_64\s' } | Select-Object -First 1) -split '\s+'
        if (-not $url) { throw "There is no $channel version for Windows yet." }
        Write-Host "Downloading $url"
        Invoke-WebRequest $url -OutFile $installer -UseBasicParsing
        if ((Get-FileHash $installer -Algorithm SHA256).Hash -ne $hash) { throw 'The download is damaged. Try again.' }
        # The folder has to come last, and without quotes.
        $arguments = '/S'
        if ($env:JOLT_INSTALL_DIR) { $arguments += " /D=$env:JOLT_INSTALL_DIR" }
        $process = Start-Process $installer $arguments -Wait -PassThru
        if ($process.ExitCode) { throw 'Jolt was not installed. If it is open, close it and try again.' }
    } finally {
        Remove-Item $list, $installer -Force -ErrorAction SilentlyContinue
    }
    $id = if ($channel -eq 'nightly') { 'com.jolteditor.JoltNightly' } else { 'com.jolteditor.Jolt' }
    $entry = Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$id"
    Write-Host "Installed $($entry.DisplayName) $($entry.DisplayVersion) in $($entry.InstallLocation). Start it from the Start menu."
}

Install-Jolt
