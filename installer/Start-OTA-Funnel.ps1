# Start SONAIRE by BenniX Read-Only OTA Update Server on 127.0.0.1:7899 (100% detached, zero Admin required!)
# and expose ONLY `/sonaire-updates` publicly via Tailscale Funnel (HTTPS :443).
param(
    [int]$Port = 7899,
    [switch]$RegisterStartup
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root "dist"
$cli  = Join-Path $root "dist\payload\sonaire-cli.exe"
if (-not (Test-Path $cli)) { $cli = Join-Path $root "soundcard\target\release\sonaire-cli.exe" }
if (-not (Test-Path $cli)) { throw "sonaire-cli.exe not found! Run Build-Installer.ps1 first." }

$tsExe = "C:\Program Files\Tailscale\tailscale.exe"
if (-not (Test-Path $tsExe)) { throw "Tailscale CLI not found at $tsExe" }

# 1. Stop any prior local ota-serve listener on $Port cleanly
$existing = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue
if ($existing) {
    foreach ($c in $existing) {
        $p = Get-Process -Id $c.OwningProcess -ErrorAction SilentlyContinue
        if ($p -and ($p.Name -eq "sonaire-cli" -or $p.Name -eq "sonaire-ota-server")) {
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Milliseconds 300
}

# 2. Copy binary into %LOCALAPPDATA% (so future installer builds NEVER hit file locks on dist\payload!)
$otaDataDir = Join-Path $env:LOCALAPPDATA "SONAIRE by BenniX"
New-Item -ItemType Directory -Force -Path $otaDataDir | Out-Null
$otaBin = Join-Path $otaDataDir "sonaire-ota-server.exe"
Copy-Item $cli $otaBin -Force
$runnerPs1 = Join-Path $otaDataDir "ota_runner.ps1"
$runnerBody = "& `"$otaBin`" ota-serve --port $Port --dist `"$dist`""
[System.IO.File]::WriteAllText($runnerPs1, $runnerBody, [System.Text.UTF8Encoding]::new($true))

$detachedCmd = "powershell.exe -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$runnerPs1`""
$res = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $detachedCmd }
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
if (-not $localHealth) { throw "Detached OTA server did not start on 127.0.0.1:$Port" }
Write-Host ("Detached OTA Server LIVE : http://127.0.0.1:{0}/latest.json (latest=v{1}, PID={2})" -f $Port, $localHealth.latest_version, $res.ProcessId) -ForegroundColor Green

# 3. Expose ONLY `/sonaire-updates` via Tailscale Funnel (never exposes audio console :7890!)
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
    Set-ItemProperty -Path $runPath -Name "SONAIRE_OTA_Server" -Value $detachedCmd
    Write-Host "Registered Windows Startup auto-launch for SONAIRE OTA Server (HKCU\...\Run\SONAIRE_OTA_Server)!" -ForegroundColor Green
}
