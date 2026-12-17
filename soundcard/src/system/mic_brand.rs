//! SONAIRE by BenniX — Virtual Microphone Friendly-Name Customizer.
//! Renames Windows VB-Audio Virtual Cable endpoints (`CABLE Output (VB-Audio Virtual Cable)`)
//! into the trusted native brand name `SONAIRE Studio Mic (SONAIRE by BenniX)` across
//! Windows Sound Settings, Zoom, Google Meet, Teams, Discord, ChatGPT, Gemini & OBS.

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
        || render_virtual
            .as_deref()
            .map(|n| n.to_lowercase().contains("sonaire"))
            .unwrap_or(false);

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

#[cfg(target_os = "windows")]
const RENAME_PS1: &str = r#"
$ErrorActionPreference = 'Stop'
$descProp  = '{a45c254e-df1c-4efd-8020-67d146a850e0},2'
$ifaceProp = '{b3f8fa53-0004-438e-9003-51a46e139bfc},6'
$drvProp   = '{a8b865dd-2e3d-4094-ad97-e593a70c75d6},8'
$updated = 0
$needAdmin = $false

foreach ($flow in @('Capture','Render')) {
    $base = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\$flow"
    if (-not (Test-Path $base)) { continue }
    Get-ChildItem $base -ErrorAction SilentlyContinue | ForEach-Object {
        $pPath = Join-Path $_.PSPath 'Properties'
        $props = Get-ItemProperty $pPath -ErrorAction SilentlyContinue
        if (-not $props) { return }
        $drv   = [string]$props.$drvProp
        $desc  = [string]$props.$descProp
        $iface = [string]$props.$ifaceProp
        $isVb  = ($drv -eq 'VBAudioVACWDM') -or ($iface -like '*VB-Audio*') -or ($iface -like '*SONAIRE*') -or ($desc -like '*CABLE*')
        if (-not $isVb) { return }

        $newDesc = if ($flow -eq 'Capture') {
            'SONAIRE Studio Mic'
        } elseif ($desc -like '*16ch*') {
            'SONAIRE Acoustic Bus 16ch'
        } else {
            'SONAIRE Acoustic Bus'
        }

        try {
            Set-ItemProperty -Path $pPath -Name $descProp -Value $newDesc -Type String
            $updated++
        } catch {
            $needAdmin = $true
        }
        try {
            Set-ItemProperty -Path $pPath -Name $ifaceProp -Value 'SONAIRE by BenniX' -Type String
        } catch {
            $needAdmin = $true
        }
    }
}
Write-Output ("UPDATED=$updated;NEED_ADMIN=$needAdmin")
"#;

#[cfg(target_os = "windows")]
pub fn apply_sonaire_mic_branding(allow_uac_fallback: bool) -> Result<MicBrandingStatus> {
    use std::os::windows::process::CommandExt;

    let script_path = std::env::temp_dir().join("sonaire_brand_mic.ps1");
    std::fs::write(&script_path, RENAME_PS1)?;

    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script_path.to_string_lossy(),
        ])
        .creation_flags(0x08000000)
        .output()?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let need_admin = stdout.contains("NEED_ADMIN=True") || !out.status.success();

    if need_admin && allow_uac_fallback {
        // Trigger clean UAC elevation so both DeviceDesc & InterfaceFriendlyName become SONAIRE by BenniX
        let elevate_cmd = format!(
            "Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File \"{}\"'",
            script_path.display()
        );
        let _ = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &elevate_cmd])
            .creation_flags(0x08000000)
            .status();
    }

    // Brief settle so Windows MMDeviceEnumerator publishes updated FriendlyName
    std::thread::sleep(std::time::Duration::from_millis(350));
    Ok(inspect_mic_branding())
}

#[cfg(not(target_os = "windows"))]
pub fn apply_sonaire_mic_branding(_allow_uac_fallback: bool) -> Result<MicBrandingStatus> {
    Ok(inspect_mic_branding())
}
