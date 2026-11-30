# Rux32 installer for Windows (PowerShell).
#
#   irm https://raw.githubusercontent.com/yonisubin/OS/HEAD/install/install.ps1 | iex
#
# Installs the latest release bundle (kernel, disk image and the rux-emu
# emulator) into %LOCALAPPDATA%\Programs\rux32 and adds it to your PATH.
# Set $env:RUX32_BUNDLE to a local .zip to install from a file instead.
$ErrorActionPreference = "Stop"
$Repo = if ($env:RUX32_REPO) { $env:RUX32_REPO } else { "yonisubin/OS" }
$Prefix = Join-Path $env:LOCALAPPDATA "Programs\rux32"
$Src = if ($env:RUX32_BUNDLE) { $env:RUX32_BUNDLE } else { "https://github.com/$Repo/releases/latest/download/rux32-windows-x86_64.zip" }

$Tmp = Join-Path ([IO.Path]::GetTempPath()) ("rux32-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
    $Zip = Join-Path $Tmp "bundle.zip"
    Write-Host "rux32-install: downloading $Src"
    if ($Src -match '^https?://') { Invoke-WebRequest -Uri $Src -OutFile $Zip -UseBasicParsing }
    else { Copy-Item $Src $Zip }
    Expand-Archive -Path $Zip -DestinationPath (Join-Path $Tmp "x")
    $Dir = Get-ChildItem (Join-Path $Tmp "x") -Directory | Select-Object -First 1
    if (Test-Path $Prefix) { Remove-Item -Recurse -Force $Prefix }
    New-Item -ItemType Directory -Path (Split-Path $Prefix) -Force | Out-Null
    Move-Item $Dir.FullName $Prefix
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not ($UserPath -split ';' | Where-Object { $_ -eq $Prefix })) {
        [Environment]::SetEnvironmentVariable("Path", "$UserPath;$Prefix", "User")
        Write-Host "rux32-install: added $Prefix to your PATH (open a new terminal)"
    }
    Write-Host ("rux32-install: installed " + (Get-Content (Join-Path $Prefix "VERSION")) + " into $Prefix")
    Write-Host "rux32-install: run 'rux32' to start Rux32, or 'rux32 test' to run its self-tests"
} finally {
    Remove-Item -Recurse -Force $Tmp
}
