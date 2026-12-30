$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
$debug = Join-Path $root 'target\debug\gmcanvas.exe'
$release = Join-Path $root 'target\release\gmcanvas.exe'
$running = @(Get-Process -Name gmcanvas -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -in @($debug, $release) })
if ($running.Count) {
    # Agent helpers run the same executable but never handle restart requests.
    $helpers = @(Get-CimInstance Win32_Process -Filter "Name = 'gmcanvas.exe'" |
        Where-Object { $_.CommandLine -match '\s--(canvas-mcp|codex-provider-auth)(\s|$)' } |
        Select-Object -ExpandProperty ProcessId)
    $running = @($running | Where-Object { $_.Id -notin $helpers })
}
if ($running.Count -gt 1) {
    throw 'Multiple GMCanvas instances are running in this workspace. No window was closed.'
}

$app = $running[0]
$build = @('build', '--locked', '--target-dir', 'target')
if ($app) {
    $exe = $app.Path
    $dir = Split-Path -Parent $exe
    $backup = Join-Path $dir "gmcanvas-running-$($app.Id).exe"
    $request = Join-Path $dir "gmcanvas-restart-$($app.Id)"
    # A later build supersedes a pending one. Never restart into an unfinished build.
    if (Test-Path -LiteralPath $request) { Remove-Item -LiteralPath $request }
    if ($exe -eq $release) { $build += '--release' }
}

$renamed = $false
Push-Location -LiteralPath $root
try {
    # Windows locks the running image. Keep it alive while Cargo builds its replacement.
    if ($app -and !(Test-Path -LiteralPath $backup)) {
        Rename-Item -LiteralPath $exe -NewName (Split-Path -Leaf $backup)
        $renamed = $true
    }
    cargo @build
    if ($LASTEXITCODE -ne 0) { throw 'Build failed. GMCanvas was not restarted.' }
} finally {
    Pop-Location
    if ($renamed -and !(Test-Path -LiteralPath $exe)) {
        Rename-Item -LiteralPath $backup -NewName 'gmcanvas.exe'
    }
}
if (!$app -or $app.HasExited) { return }

# This script may be a descendant of the very session that must finish before restart.
# Let the running app save and relaunch itself. No waiter, including in the background.
New-Item -ItemType File -Path $request -Force | Out-Null
Write-Host "Build succeeded. GMCanvas ($($app.Id)) will restart when idle."
