# Offline installer for an already verified and extracted ACF release archive.
param([Parameter(Mandatory = $true)][string]$InstallDir)
$ErrorActionPreference = 'Stop'
if ($InstallDir -notmatch '^[a-zA-Z]:[\\/]') { throw 'Specify an absolute local drive path.' }
$dest = [IO.Path]::GetFullPath($InstallDir)
# No -Force: fail if the destination already exists. Do not edit the user's PATH.
New-Item -ItemType Directory -Path $dest -ErrorAction Stop | Out-Null
foreach ($name in @('acf.exe', 'LICENSE', 'README.md')) {
    [IO.File]::Copy((Join-Path $PSScriptRoot $name), (Join-Path $dest $name), $false)
}
Write-Output "Installed $dest\acf.exe. Add $dest to your user PATH if desired."
