//! SONAIRE by BenniX — Virtual Microphone Friendly-Name Customizer (v3.0.1).
//!
//! Root-cause fix for Windows 10/11 `MMDevices\Audio\...\Properties`:
//! Windows grants `KEY_SET_VALUE | KEY_QUERY_VALUE` (and denies `KEY_CREATE_SUB_KEY`) on
//! `MMDevices\...\Properties` even to Administrators. Standard PowerShell `Set-ItemProperty`
//! opens keys with `writable = true` (`KEY_WRITE` including `CreateSubKey`) and therefore
//! ALWAYS failed with `Requested registry access is not allowed`!
//!
//! Our 2-layer renamer fixes this completely:
//! - Layer 1 (Zero UAC — works immediately even as standard user!): opens each VB-Cable
//!   `MMDevices\Audio\{Capture,Render}\{GUID}\Properties` key with exact
//!   `RegistryRights.SetValue | RegistryRights.QueryValues` and writes:
//!     * `{a45c254e-df1c-4efd-8020-67d146a850e0},2` (`DeviceDesc`) -> `SONAIRE Studio Mic` / `SONAIRE Acoustic Bus`
//!     * `{b3f8fa53-0004-438e-9003-51a46e139bfc},6` (`InterfaceFriendlyName`) -> `SONAIRE by BenniX`
//!   Windows WASAPI, Sound Settings, Chrome, Edge, ChatGPT, Gemini, Zoom, Meet, Discord & OBS
//!   immediately display `SONAIRE Studio Mic (SONAIRE by BenniX)`.
//! - Layer 2 (Single consolidated UAC when needed): updates PnP `SWD\MMDEVAPI\*{GUID}` and
//!   `ROOT\MEDIA\*` `FriendlyName` (owned by `BUILTIN\Administrators`) so Device Manager and
//!   post-reboot audio endpoint rebuilds also permanently show `SONAIRE by BenniX`, and installs
//!   the bundled VB-Cable driver in the exact same single elevation if not yet installed.

use anyhow::Result;
use serde::Serialize;

use crate::engine::audio_io::enumerate_devices;

#[derive(Debug, Clone, Serialize)]
pub struct MicBrandingStatus {
    pub driver_installed: bool,
    pub is_branded: bool,
    pub capture_display_name: String,
    pub render_display_name: Option<String>,
    pub target_name: &'static str,
}

pub fn inspect_mic_branding() -> MicBrandingStatus {
    let devs = enumerate_devices();
    let capture_virtual = devs
        .inputs
        .iter()
        .find(|d| d.is_vb_cable)
        .map(|d| d.name.clone());
    let render_virtual = devs
        .outputs
        .iter()
        .find(|d| d.is_vb_cable)
        .map(|d| d.name.clone());

    let is_branded = capture_virtual
        .as_deref()
        .map(|n| n.to_lowercase().contains("sonaire"))
        .unwrap_or(false)
        && render_virtual
            .as_deref()
            .map(|n| n.to_lowercase().contains("sonaire"))
            .unwrap_or(true);

    let capture_display_name = capture_virtual.unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            "BlackHole 2ch".to_string()
        } else if cfg!(target_os = "linux") {
            "SonaireMic (PipeWire)".to_string()
        } else {
            "SONAIRE Studio Mic (SONAIRE by BenniX)".to_string()
        }
    });

    MicBrandingStatus {
        driver_installed: devs.vb_cable_installed,
        is_branded,
        capture_display_name,
        render_display_name: render_virtual,
        target_name: "SONAIRE Studio Mic (SONAIRE by BenniX)",
    }
}

/// Consolidated single-elevation Windows audio branding & optional driver helper script.
/// Uses exact `RegistryRights.SetValue | QueryValues` on `MMDevices` (works even without UAC!)
/// plus `SWD\MMDEVAPI` & `ROOT\MEDIA` `FriendlyName` updates when running elevated.
#[cfg(target_os = "windows")]
pub const RENAME_PS1: &str = r#"param(
    [string]$DriverDir = "",
    [switch]$InstallDriverIfMissing
)
$ErrorActionPreference = 'Continue'
$descProp  = '{a45c254e-df1c-4efd-8020-67d146a850e0},2'
$ifaceProp = '{b3f8fa53-0004-438e-9003-51a46e139bfc},6'
$drvProp   = '{a8b865dd-2e3d-4094-ad97-e593a70c75d6},8'
$setRights = [System.Security.AccessControl.RegistryRights]::SetValue -bor [System.Security.AccessControl.RegistryRights]::QueryValues

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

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

$needAdmin = $false
$updatedMm = 0
$updatedPnp = 0

# Optional single-UAC virtual driver installation if missing
if ($InstallDriverIfMissing -and (-not (Test-HasVirtualCable)) -and $DriverDir -and (Test-Path (Join-Path $DriverDir 'VBCABLE_Setup_x64.exe'))) {
    if ($isAdmin) {
        $tmpDrv = Join-Path $env:TEMP 'SONAIRE_VBCABLE_DRV'
        if (Test-Path $tmpDrv) { Remove-Item $tmpDrv -Recurse -Force -ErrorAction SilentlyContinue }
        New-Item -ItemType Directory -Force -Path $tmpDrv | Out-Null
        Copy-Item (Join-Path $DriverDir '*') $tmpDrv -Recurse -Force
        $p = Start-Process -FilePath (Join-Path $tmpDrv 'VBCABLE_Setup_x64.exe') -ArgumentList '-i -h' -WorkingDirectory $tmpDrv -WindowStyle Hidden -PassThru -Wait
        for ($w = 0; $w -lt 16; $w++) {
            if (Test-HasVirtualCable) { break }
            Start-Sleep -Milliseconds 350
        }
    } else {
        $needAdmin = $true
    }
}

# Layer 1: Rename MMDevices\Audio\{Capture,Render}\{GUID}\Properties using EXACT SetValue | QueryValues
# (Never asks for CreateSubKey, so Windows allows it immediately even without UAC!)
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

        $isVb = ($drv -eq 'VBAudioVACWDM') -or ($iface -like '*VB-Audio*') -or ($iface -like '*SONAIRE*') -or ($desc -like '*CABLE*')
        if (-not $isVb) { continue }

        $newDesc = if ($flow -eq 'Capture') {
            'SONAIRE Studio Mic'
        } elseif ($desc -like '*16ch*') {
            'SONAIRE Acoustic Bus 16ch'
        } else {
            'SONAIRE Acoustic Bus'
        }
        $fullName = "$newDesc (SONAIRE by BenniX)"
        $matchedEndpoints += [PSCustomObject]@{ Flow = $flow; Guid = $guid; FullName = $fullName }

        try {
            $rw = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($propSub, [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $setRights)
            if ($rw) {
                $rw.SetValue($descProp, $newDesc, [Microsoft.Win32.RegistryValueKind]::String)
                $rw.SetValue($ifaceProp, 'SONAIRE by BenniX', [Microsoft.Win32.RegistryValueKind]::String)
                $rw.Close()
                $updatedMm++
            } else {
                $needAdmin = $true
            }
        } catch {
            $needAdmin = $true
        }
    }
    $parent.Close()
}

# Layer 2: Update PnP SWD\MMDEVAPI & ROOT\MEDIA FriendlyName (Device Manager + reboot persistence)
$pnpBase = 'SYSTEM\CurrentControlSet\Enum\SWD\MMDEVAPI'
$pnpRoot = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($pnpBase, $false)
if ($pnpRoot) {
    foreach ($devId in $pnpRoot.GetSubKeyNames()) {
        foreach ($ep in $matchedEndpoints) {
            if ($devId.ToUpperInvariant().Contains($ep.Guid.ToUpperInvariant())) {
                $subPath = "$pnpBase\$devId"
                $ro = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($subPath, $false)
                $curFn = if ($ro) { [string]$ro.GetValue('FriendlyName', '') } else { '' }
                if ($ro) { $ro.Close() }
                if ($curFn -ne $ep.FullName) {
                    if ($isAdmin) {
                        try {
                            $rw = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($subPath, [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $setRights)
                            if ($rw) {
                                $rw.SetValue('FriendlyName', $ep.FullName, [Microsoft.Win32.RegistryValueKind]::String)
                                $rw.Close()
                                $updatedPnp++
                            }
                        } catch {}
                    } else {
                        $needAdmin = $true
                    }
                }
            }
        }
    }
    $pnpRoot.Close()
}

if ($isAdmin) {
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

Write-Output ("UPDATED_MM=$updatedMm;UPDATED_PNP=$updatedPnp;IS_ADMIN=$isAdmin;NEED_ADMIN=$needAdmin")
"#;

#[cfg(target_os = "windows")]
fn find_bundled_vbcable_dir() -> Option<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join("drivers").join("vb-cable");
            if cand.join("VBCABLE_Setup_x64.exe").is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub fn apply_sonaire_mic_branding(allow_uac_fallback: bool) -> Result<MicBrandingStatus> {
    use std::os::windows::process::CommandExt;

    // Pure-ASCII temp path with UTF-8 BOM so Windows PowerShell 5.1 always parses cleanly
    let script_path = std::env::temp_dir().join("sonaire_brand_mic.ps1");
    let mut script_bytes = vec![0xEF, 0xBB, 0xBF];
    script_bytes.extend_from_slice(RENAME_PS1.as_bytes());
    std::fs::write(&script_path, script_bytes)?;

    let drv_dir = find_bundled_vbcable_dir();
    let mut ps_args = vec![
        "-NoProfile".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        script_path.to_string_lossy().to_string(),
    ];
    if let Some(ref d) = drv_dir {
        ps_args.push("-DriverDir".to_string());
        ps_args.push(d.to_string_lossy().to_string());
        if allow_uac_fallback {
            ps_args.push("-InstallDriverIfMissing".to_string());
        }
    }

    // Pass 1: Run non-elevated first (Layer 1 renames WASAPI immediately with 0 UAC!)
    let out = std::process::Command::new("powershell.exe")
        .args(&ps_args)
        .creation_flags(0x08000000)
        .output()?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let need_admin = stdout.contains("NEED_ADMIN=True") || !out.status.success();

    // Pass 2 (Only if Layer 2 PnP sync or driver install needs Admin — ONE single UAC prompt!)
    if need_admin && allow_uac_fallback {
        let mut arg_str = format!(
            "-NoProfile -ExecutionPolicy Bypass -File \"{}\"",
            script_path.display()
        );
        if let Some(ref d) = drv_dir {
            arg_str.push_str(&format!(
                " -DriverDir \"{}\" -InstallDriverIfMissing",
                d.display()
            ));
        }
        let elevate_cmd = format!(
            "Start-Process -FilePath 'powershell.exe' -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList '{}'",
            arg_str.replace('\'', "''")
        );
        let _ = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &elevate_cmd])
            .creation_flags(0x08000000)
            .status();
    }

    // Brief settle so Windows MMDeviceEnumerator publishes updated FriendlyName
    std::thread::sleep(std::time::Duration::from_millis(250));
    Ok(inspect_mic_branding())
}

#[cfg(not(target_os = "windows"))]
pub fn apply_sonaire_mic_branding(_allow_uac_fallback: bool) -> Result<MicBrandingStatus> {
    Ok(inspect_mic_branding())
}
