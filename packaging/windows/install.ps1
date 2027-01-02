[CmdletBinding()]
param(
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'

$installDir = Join-Path $env:LOCALAPPDATA 'openvidia'
$binDir = Join-Path $installDir 'bin'
$exeName = 'teamswarm.exe'
$sourceExe = Join-Path $PSScriptRoot $exeName
$configDir = Join-Path $env:APPDATA 'openvidia'

function Remove-PathEntry([string]$Entry) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ([string]::IsNullOrWhiteSpace($userPath)) { return }
    $kept = ($userPath -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ine $Entry.TrimEnd('\')) }) -join ';'
    [Environment]::SetEnvironmentVariable('Path', $kept, 'User')
}

if ($Uninstall) {
    if (Test-Path $installDir) {
        Remove-Item $installDir -Recurse -Force
    }
    Remove-PathEntry $binDir
    Write-Host "removed $installDir"
    Write-Host "keys and configuration stay in $configDir (delete it to start clean)"
    exit 0
}

if (-not (Test-Path $sourceExe)) {
    throw "missing $sourceExe : run this script from the extracted folder"
}

New-Item -ItemType Directory -Force -Path $binDir | Out-Null
Copy-Item $sourceExe (Join-Path $binDir $exeName) -Force
# Up to 4.x the command was openvidia-rs: a copy with that name keeps scripts working.
Copy-Item $sourceExe (Join-Path $binDir 'openvidia-rs.exe') -Force

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$entries = @()
if ($userPath) {
    $entries = $userPath -split ';' | Where-Object { $_ }
}
if ($entries -notcontains $binDir) {
    [Environment]::SetEnvironmentVariable('Path', (($entries + $binDir) -join ';'), 'User')
    Write-Host "added $binDir to your user PATH"
}
else {
    Write-Host "your user PATH already has $binDir"
}

Write-Host "installed $(Join-Path $binDir $exeName)"
Write-Host "open a new PowerShell window and run: teamswarm setup"