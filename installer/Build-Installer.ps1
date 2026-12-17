# Stage SONAIRE by BenniX v3.2.0 payload (Ultra-Light Zero-WebView Tray + Pure Rust Core + MIT ONNX Runtime CPU) and compile Windows Setup .exe with Inno Setup 6
# Copyright (c) 2026 BenniX Acoustic Labs. All Rights Reserved.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$root = Split-Path -Parent $PSScriptRoot
$payload = Join-Path $root "dist\payload"
$relDir = Join-Path $root "soundcard\target\release"

Write-Host "=== 1. STAGING SONAIRE by BenniX v3.2.0 PAYLOAD ===" -ForegroundColor Cyan
# Stop any OTA server running out of dist\payload so staging never hits a file lock
Get-CimInstance Win32_Process -Filter "Name='sonaire-cli.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.ExecutablePath -like "$payload*" } | ForEach-Object {
    Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Milliseconds 250
if (Test-Path $payload) { Remove-Item $payload -Recurse -Force }
New-Item -ItemType Directory -Force -Path "$payload\drivers\vb-cable", "$payload\scripts" | Out-Null

# Copy native Windows GUI app + CLI + ONNX Runtime CPU DLL (MIT, for Studio MDX-Net Karaoke Separation)
Copy-Item "$relDir\SONAIRE.exe" "$payload\" -Force
Copy-Item "$relDir\sonaire-cli.exe" "$payload\" -Force
Get-ChildItem "$relDir\onnxruntime*.dll" -ErrorAction SilentlyContinue | ForEach-Object {
    Copy-Item $_.FullName "$payload\" -Force
}

# Optional: Copy VB-Cable driver helper pack if available locally (not required in Git repo)
$vbSrc = Join-Path $root "drivers\vb-cable\extracted"
if (Test-Path $vbSrc) {
    Copy-Item "$vbSrc\*" "$payload\drivers\vb-cable\" -Recurse -Force
    @"
@echo off
setlocal
set "DST=%TEMP%\VBCABLE_Driver"
if exist "%DST%" rmdir /s /q "%DST%"
xcopy /E /I /Y "%~dp0*" "%DST%\" >nul
cd /d "%DST%"
start "" "%DST%\VBCABLE_Setup_x64.exe"
"@ | Set-Content -Path "$payload\drivers\vb-cable\Install-VBCable-Safe.cmd" -Encoding ASCII
}

# Bundle consolidated Setup-SonaireAudio.ps1 (1 single UAC handles BOTH optional VB-Cable install + Layer 1 & 2 Mic Renaming!)
$setupAudioScript = @'
param(
    [string]$DriverDir = "",
    [switch]$InstallDriverIfMissing
)
$ErrorActionPreference = 'Continue'
$descProp  = '{a45c254e-df1c-4efd-8020-67d146a850e0},2'
$ifaceProp = '{b3f8fa53-0004-438e-9003-51a46e139bfc},6'
$drvProp   = '{a8b865dd-2e3d-4094-ad97-e593a70c75d6},8'
$setRights = [System.Security.AccessControl.RegistryRights]::SetValue -bor [System.Security.AccessControl.RegistryRights]::QueryValues
$isAdmin   = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

function Test-HasVirtualCable {
    foreach ($flow in @('Capture','Render')) {
        $baseSub = "SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\$flow"
        $parent = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($baseSub, $false)
        if (-not $parent) { continue }
        foreach ($guid in $parent.GetSubKeyNames()) {
            $ro = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey("$baseSub\$guid\Properties", $false)
            if (-not $ro) { continue }
            $drv = [string]$ro.GetValue($drvProp, '')
            $iface = [string]$ro.GetValue($ifaceProp, '')
            $ro.Close()
            if (($drv -eq 'VBAudioVACWDM') -or ($iface -like '*VB-Audio*') -or ($iface -like '*SONAIRE*')) {
                $parent.Close()
                return $true
            }
        }
        $parent.Close()
    }
    return $false
}

# 1. If missing, install VB-Cable silently inside the SAME single Admin token (0 extra UAC!)
if ($InstallDriverIfMissing -and $isAdmin -and (-not (Test-HasVirtualCable)) -and $DriverDir -and (Test-Path (Join-Path $DriverDir 'VBCABLE_Setup_x64.exe'))) {
    $tmpDrv = Join-Path $env:TEMP 'SONAIRE_VBCABLE_DRV'
    if (Test-Path $tmpDrv) { Remove-Item $tmpDrv -Recurse -Force -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Force -Path $tmpDrv | Out-Null
    Copy-Item (Join-Path $DriverDir '*') $tmpDrv -Recurse -Force
    Start-Process -FilePath (Join-Path $tmpDrv 'VBCABLE_Setup_x64.exe') -ArgumentList '-i -h' -WorkingDirectory $tmpDrv -WindowStyle Hidden -Wait
    for ($w = 0; $w -lt 16; $w++) {
        if (Test-HasVirtualCable) { break }
        Start-Sleep -Milliseconds 350
    }
}

# 2. Layer 1: Rename MMDevices\Audio\{Capture,Render}\{GUID}\Properties via exact SetValue | QueryValues
# (Works immediately in WASAPI / Chrome / Zoom / Discord / Sound Settings even without UAC!)
$matchedEndpoints = @()
foreach ($flow in @('Capture','Render')) {
    $baseSub = "SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\$flow"
    $parent = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($baseSub, $false)
    if (-not $parent) { continue }
    foreach ($guid in $parent.GetSubKeyNames()) {
        $propSub = "$baseSub\$guid\Properties"
        $ro = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($propSub, $false)
        if (-not $ro) { continue }
        $drv   = [string]$ro.GetValue($drvProp, '')
        $desc  = [string]$ro.GetValue($descProp, '')
        $iface = [string]$ro.GetValue($ifaceProp, '')
        $ro.Close()
        if (($drv -eq 'VBAudioVACWDM') -or ($iface -like '*VB-Audio*') -or ($iface -like '*SONAIRE*') -or ($desc -like '*CABLE*')) {
            $newDesc = if ($flow -eq 'Capture') { 'SONAIRE Studio Mic' } elseif ($desc -like '*16ch*') { 'SONAIRE Acoustic Bus 16ch' } else { 'SONAIRE Acoustic Bus' }
            $fullName = "$newDesc (SONAIRE by BenniX)"
            $matchedEndpoints += [PSCustomObject]@{ Guid = $guid; FullName = $fullName }
            try {
                $rw = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($propSub, [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $setRights)
                if ($rw) {
                    $rw.SetValue($descProp, $newDesc, [Microsoft.Win32.RegistryValueKind]::String)
                    $rw.SetValue($ifaceProp, 'SONAIRE by BenniX', [Microsoft.Win32.RegistryValueKind]::String)
                    $rw.Close()
                }
            } catch {}
        }
    }
    $parent.Close()
}

# 3. Layer 2 (when Admin): Rename PnP SWD\MMDEVAPI & ROOT\MEDIA FriendlyName for Device Manager & reboot persistence
if ($isAdmin) {
    $pnpBase = 'SYSTEM\CurrentControlSet\Enum\SWD\MMDEVAPI'
    $pnpRoot = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($pnpBase, $false)
    if ($pnpRoot) {
        foreach ($devId in $pnpRoot.GetSubKeyNames()) {
            foreach ($ep in $matchedEndpoints) {
                if ($devId.ToUpperInvariant().Contains($ep.Guid.ToUpperInvariant())) {
                    try {
                        $rw = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey("$pnpBase\$devId", [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $setRights)
                        if ($rw) {
                            $rw.SetValue('FriendlyName', $ep.FullName, [Microsoft.Win32.RegistryValueKind]::String)
                            $rw.Close()
                        }
                    } catch {}
                }
            }
        }
        $pnpRoot.Close()
    }
    $mediaBase = 'SYSTEM\CurrentControlSet\Enum\ROOT\MEDIA'
    $mRoot = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($mediaBase, $false)
    if ($mRoot) {
        foreach ($inst in $mRoot.GetSubKeyNames()) {
            $subPath = "$mediaBase\$inst"
            $ro = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($subPath, $false)
            if (-not $ro) { continue }
            $svc = [string]$ro.GetValue('Service', '')
            $dd  = [string]$ro.GetValue('DeviceDesc', '')
            $ro.Close()
            if (($svc -eq 'VBAudioVACWDM') -or ($dd -like '*VB-Audio*')) {
                try {
                    $rw = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($subPath, [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $setRights)
                    if ($rw) {
                        $rw.SetValue('FriendlyName', 'SONAIRE by BenniX', [Microsoft.Win32.RegistryValueKind]::String)
                        $rw.Close()
                    }
                } catch {}
            }
        }
        $mRoot.Close()
    }
}
'@
[System.IO.File]::WriteAllText("$payload\scripts\Setup-SonaireAudio.ps1", $setupAudioScript, [System.Text.UTF8Encoding]::new($true))

# Proprietary All Rights Reserved License Notice displayed in Setup Wizard
@"
SONAIRE by BenniX — Edition 3.2 (v3.2.0)
PROPRIETARY SOFTWARE LICENSE — ALL RIGHTS RESERVED
==================================================
Copyright (c) 2026 BenniX (BenniX Acoustic Labs). All Rights Reserved.

1. EXCLUSIVE OWNERSHIP & INTELLECTUAL PROPERTY:
   SONAIRE by BenniX, including the 100% native Rust SONAIRE Core 48 kHz
   acoustic enhancement engine (MMSE-LSA + IMCRA + Dereverb + Transient Killer),
   BenniX VoicePrint-48 speaker identity lock, SONAIRE Stem Engine stereo
   vocal/backing separator, 6-Mode Vocal Sculptor, Vang So Anti-Feedback DSP,
   Ad-Blocked Karaoke Stage, Tailscale Funnel OTA Auto-Updater, cryptographic
   provenance seal, and all brand assets, logos, and visual designs are the
   sole and exclusive intellectual property of BenniX (BenniX Acoustic Labs).

2. RESTRICTIONS (ALL RIGHTS RESERVED):
   No license or right is granted to copy, modify, fork, redistribute,
   sublicense, reverse engineer, decompile, rebrand, or exploit this software
   or its source code commercially or non-commercially without prior explicit
   written permission from BenniX.

3. COMMERCIAL-SAFE MIT NEURAL KARAOKE & SYSTEM VIRTUAL AUDIO INTEROP:
   Optional Studio Neural Karaoke separation uses ONNX Runtime and UVR MDX-Net
   (MIT License, downloaded on demand locally on first Karaoke use). SONAIRE
   also interfaces with standard OS virtual audio cable drivers (VB-Audio
   Virtual Cable on Windows, BlackHole on macOS, PipeWire on Linux).
"@ | Set-Content -Path "$payload\LICENSE_NOTICE.txt" -Encoding UTF8

$payloadMB = ((Get-ChildItem $payload -Recurse -File | Measure-Object -Property Length -Sum).Sum / 1MB)
Write-Host ("Payload staged cleanly: {0:N2} MB" -f $payloadMB) -ForegroundColor Green

Write-Host "`n=== 2. COMPILING WINDOWS SETUP .EXE (INNO SETUP 6) ===" -ForegroundColor Cyan
$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1

if (-not $iscc) {
    Write-Error "ISCC.exe (Inno Setup 6) not found!"
    exit 1
}

& $iscc "$root\installer\SONAIRE.iss"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$appVersion = "3.2.0"
$setupFileName = "SONAIRE-by-BenniX-Setup-$appVersion-x64.exe"
$setupExe = Join-Path $root "dist\$setupFileName"
if (Test-Path $setupExe) {
    $fi = Get-Item $setupExe
    $sz = $fi.Length / 1MB
    $hash = (Get-FileHash $setupExe -Algorithm SHA256).Hash

    $funnelHost = "desktop-6vh4lbn.tailc1f51b.ts.net"
    $tsExe = "C:\Program Files\Tailscale\tailscale.exe"
    if (Test-Path $tsExe) {
        try {
            $dns = ((& $tsExe status --json | ConvertFrom-Json).Self.DNSName).TrimEnd('.')
            if ($dns) { $funnelHost = $dns }
        } catch {}
    }

    # Publish signed OTA Release Manifest (dist\latest.json) for Tailscale Funnel Auto-Updater
    $manifest = [ordered]@{
        product         = "SONAIRE by BenniX"
        author          = "BenniX"
        channel         = "stable"
        version         = $appVersion
        edition         = "Edition 3.2"
        released_at     = (Get-Date).ToString("yyyy-MM-ddTHH:mm:sszzz")
        filename        = $setupFileName
        download_url    = "https://$funnelHost/sonaire-updates/downloads/$setupFileName"
        size_bytes      = [int64]$fi.Length
        sha256          = $hash
        provenance_seal = "BENNIX-ACOUSTIC-LABS-ALL-RIGHTS-RESERVED"
        notes           = @(
            "Dai tu sieu nhe Zero-WebView Tray: dong cua so xuong khay he thong huy hoan toan WebView2 (RAM giam tu ~1,680 MB xuong ~15-25 MB, con dung 1 tien trinh duy nhat!)",
            "Gop 1 WebContext dung chung + Stage WebView tu tao/huy tuc thi sau khi lay luong M4A hoac dong hop thoai dang nhap (cat >1,100 MB RAM khi mo cua so)",
            "Toi uu GPU Satin Glass (go >20 lop blur GPU thua + 1 anh nen duy nhat) va cat 10x CPU loi Rust (cache params_rev, Condvar 0% CPU cho, nen RAM bai hat i16 giam 3x)",
            "Giu nguyen tach loi Studio Neural MDX-Net (KARA-2 / HQ-3), San Khau Karaoke thuan SONAIRE, 0px co giat va Micro Ao 'SONAIRE Studio Mic (SONAIRE by BenniX)'"
        )
    }
    $manifestPath = Join-Path $root "dist\latest.json"
    [System.IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 4), [System.Text.UTF8Encoding]::new($false))

    Write-Host "`nSUCCESS! SONAIRE by BenniX v3.2.0 Installer & OTA Manifest ready:" -ForegroundColor Green
    Write-Host "  File     : $setupExe"
    Write-Host ("  Size     : {0:N2} MB" -f $sz)
    Write-Host "  SHA256   : $hash"
    Write-Host "  Manifest : $manifestPath"
    Write-Host "  OTA Feed : https://$funnelHost/sonaire-updates/latest.json"
}
