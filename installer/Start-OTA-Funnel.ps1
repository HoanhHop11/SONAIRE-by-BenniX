# Start SONAIRE by BenniX Silent Background OTA Release Daemon on 127.0.0.1:7899
# Uses GUI-subsystem `SONAIRE.exe --ota-serve` -> ZERO black console window EVER (even on Windows boot!),
# ~4 MB RAM, 0.0% CPU, and exposes ONLY `/sonaire-updates` publicly via Tailscale Funnel (HTTPS :443).
param(
    [int]$Port = 7899,
    [switch]$RegisterStartup
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root "dist"
$guiBin = Join-Path $root "dist\payload\SONAIRE.exe"
if (-not (Test-Path $guiBin)) { $guiBin = Join-Path $root "soundcard\target\release\SONAIRE.exe" }
if (-not (Test-Path $guiBin)) { throw "SONAIRE.exe not found! Run Build-Installer.ps1 first." }

$tsExe = "C:\Program Files\Tailscale\tailscale.exe"
if (-not (Test-Path $tsExe)) { throw "Tailscale CLI not found at $tsExe" }

# 1. Stop any prior local OTA listener on $Port cleanly (including legacy console server)
$existing = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue
if ($existing) {
    foreach ($c in $existing) {
        $p = Get-Process -Id $c.OwningProcess -ErrorAction SilentlyContinue
        if ($p -and ($p.Name -in @("sonaire-cli", "sonaire-ota-server", "sonaire-ota-daemon", "SONAIRE"))) {
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Milliseconds 350
}

# 2. Stage silent GUI-subsystem daemon into %LOCALAPPDATA% (never locks dist\payload on future builds!)
$otaDataDir = Join-Path $env:LOCALAPPDATA "SONAIRE by BenniX"
New-Item -ItemType Directory -Force -Path $otaDataDir | Out-Null
# Clean up legacy console server & PowerShell runner if present
Remove-Item (Join-Path $otaDataDir "sonaire-ota-server.exe"), (Join-Path $otaDataDir "ota_runner.ps1") -Force -ErrorAction SilentlyContinue

$otaBin = Join-Path $otaDataDir "sonaire-ota-daemon.exe"
Copy-Item $guiBin $otaBin -Force

$daemonCmd = "`"$otaBin`" --ota-serve --port $Port --dist `"$dist`""
$res = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $daemonCmd }
if ($res.ReturnValue -ne 0) {
    throw "Win32_Process.Create failed with ReturnValue=$($res.ReturnValue)"
}

$localHealth = $null
for ($i = 1; $i -le 15; $i++) {
    try {
        $localHealth = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/health" -TimeoutSec 2
        break
    } catch {
        Start-Sleep -Milliseconds 350
    }
}
if (-not $localHealth) { throw "Silent OTA daemon did not start on 127.0.0.1:$Port" }
Write-Host ("Silent GUI OTA Daemon LIVE : http://127.0.0.1:{0}/latest.json (latest=v{1}, PID={2}, DistDir={3})" -f $Port, $localHealth.latest_version, $res.ProcessId, $dist) -ForegroundColor Green

# 3. Expose ONLY `/sonaire-updates` via Tailscale Funnel (persists automatically across Windows reboots!)
Write-Host "`nConfiguring Tailscale Funnel on /sonaire-updates -> http://127.0.0.1:$Port ..." -ForegroundColor Cyan
& $tsExe funnel --bg --set-path=/sonaire-updates "http://127.0.0.1:$Port"

$dns = ((& $tsExe status --json | ConvertFrom-Json).Self.DNSName).TrimEnd('.')
$publicUrl = "https://$dns/sonaire-updates/latest.json"
Write-Host "`n--- Tailscale Funnel Status ---" -ForegroundColor Cyan
& $tsExe funnel status

Write-Host "`nTesting live public HTTPS OTA manifest: $publicUrl ..." -ForegroundColor Cyan
$pub = $null
for ($i = 1; $i -le 4; $i++) {
    try {
        $pub = Invoke-RestMethod -Uri $publicUrl -TimeoutSec 12
        break
    } catch {
        if ($i -lt 4) { Start-Sleep -Seconds 2 }
    }
}
if ($pub) {
    Write-Host ("PUBLIC OTA FUNNEL VERIFIED! product='{0}' version='v{1}' size={2:N1}MB sha256={3}..." -f $pub.product, $pub.version, ($pub.size_bytes / 1MB), $pub.sha256.Substring(0, 16)) -ForegroundColor Green
} else {
    throw "Public URL $publicUrl did not respond!"
}

if ($RegisterStartup) {
    $runPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
    # Direct native GUI-subsystem executable in HKCU\...\Run -> 0 console window, 0 PowerShell flash on Windows boot!
    Set-ItemProperty -Path $runPath -Name "SONAIRE_OTA_Server" -Value $daemonCmd
    Write-Host "Registered 100% Silent Windows Startup auto-launch (HKCU\...\Run\SONAIRE_OTA_Server)!" -ForegroundColor Green
}
