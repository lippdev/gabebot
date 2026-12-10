#[cfg(not(windows))]
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use serde::Serialize;

use super::monitor;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosInfoResponse {
    pub board_manufacturer: String,
    pub board_product: String,
    pub bios_manufacturer: String,
    pub bios_version: String,
    pub bios_release_date: String,
    pub cpu_name: String,
    pub gpu_name: String,
    pub ram_total_gb: u32,
    pub secure_boot_enabled: Option<bool>,
    pub partial_data: bool,
}

struct CacheEntry {
    data: BiosInfoResponse,
    fetched_at: Instant,
}

static BIOS_CACHE: Lazy<Mutex<Option<CacheEntry>>> = Lazy::new(|| Mutex::new(None));
const CACHE_TTL: Duration = Duration::from_secs(60);

pub fn get_bios_info() -> BiosInfoResponse {
    if let Some(cached) = get_cached() {
        return cached;
    }

    let info = collect_bios_info();
    if let Ok(mut guard) = BIOS_CACHE.lock() {
        *guard = Some(CacheEntry {
            data: info.clone(),
            fetched_at: Instant::now(),
        });
    }
    info
}

fn get_cached() -> Option<BiosInfoResponse> {
    let guard = BIOS_CACHE.lock().ok()?;
    let entry = guard.as_ref()?;
    if entry.fetched_at.elapsed() < CACHE_TTL {
        Some(entry.data.clone())
    } else {
        None
    }
}

fn collect_bios_info() -> BiosInfoResponse {
    let hw = monitor::get_hardware_info();

    let mut board_manufacturer = String::new();
    let mut board_product = String::new();
    let mut bios_manufacturer = String::new();
    let mut bios_version = String::new();
    let mut bios_release_date = String::new();
    let mut secure_boot_enabled: Option<bool> = None;
    let mut partial = false;

    if let Some(json) = query_cim_json() {
        board_manufacturer = json
            .get("boardManufacturer")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        board_product = json
            .get("boardProduct")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        bios_manufacturer = json
            .get("biosManufacturer")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        bios_version = json
            .get("biosVersion")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        bios_release_date = json
            .get("biosReleaseDate")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        secure_boot_enabled = json
            .get("secureBoot")
            .and_then(|v| if v.is_null() { None } else { v.as_bool() });
    } else {
        partial = true;
    }

    if board_manufacturer.is_empty() || board_product.is_empty() {
        if let Some((mfr, prod)) = query_wmic_baseboard() {
            if board_manufacturer.is_empty() {
                board_manufacturer = mfr;
            }
            if board_product.is_empty() {
                board_product = prod;
            }
        } else if !hw.board.is_empty() && hw.board != "Placa-mãe" {
            let parts: Vec<&str> = hw.board.splitn(2, ' ').collect();
            if board_manufacturer.is_empty() && !parts.is_empty() {
                board_manufacturer = parts[0].to_string();
            }
            if board_product.is_empty() && parts.len() > 1 {
                board_product = parts[1].to_string();
            }
        }
        if board_manufacturer.is_empty() && board_product.is_empty() {
            partial = true;
        }
    }

    if bios_manufacturer.is_empty() || bios_version.is_empty() {
        if let Some((mfr, ver, date)) = query_wmic_bios() {
            if bios_manufacturer.is_empty() {
                bios_manufacturer = mfr;
            }
            if bios_version.is_empty() {
                bios_version = ver;
            }
            if bios_release_date.is_empty() {
                bios_release_date = date;
            }
        } else {
            partial = true;
        }
    }

    if secure_boot_enabled.is_none() {
        secure_boot_enabled = query_secure_boot();
    }

    apply_fallbacks(
        &mut board_manufacturer,
        &mut board_product,
        &mut bios_manufacturer,
        &mut bios_version,
        &mut bios_release_date,
    );

    BiosInfoResponse {
        board_manufacturer,
        board_product,
        bios_manufacturer,
        bios_version,
        bios_release_date,
        cpu_name: if hw.cpu.is_empty() || hw.cpu == "Processador" {
            partial = true;
            "Unknown".into()
        } else {
            hw.cpu
        },
        gpu_name: if hw.gpu.is_empty() || hw.gpu == "GPU" {
            partial = true;
            "Unknown".into()
        } else {
            hw.gpu
        },
        ram_total_gb: if hw.mem_total == 0 {
            partial = true;
            0
        } else {
            hw.mem_total
        },
        secure_boot_enabled,
        partial_data: partial,
    }
}

fn apply_fallbacks(
    board_manufacturer: &mut String,
    board_product: &mut String,
    bios_manufacturer: &mut String,
    bios_version: &mut String,
    bios_release_date: &mut String,
) {
    if board_manufacturer.is_empty() {
        *board_manufacturer = "Unknown".into();
    }
    if board_product.is_empty() {
        *board_product = "Unknown".into();
    }
    if bios_manufacturer.is_empty() {
        *bios_manufacturer = "Unknown".into();
    }
    if bios_version.is_empty() {
        *bios_version = "N/A".into();
    }
    if bios_release_date.is_empty() {
        *bios_release_date = "N/A".into();
    }
}

fn query_cim_json() -> Option<serde_json::Value> {
    let script = r#"
$bb = Get-CimInstance -ClassName Win32_BaseBoard -ErrorAction SilentlyContinue
$bios = Get-CimInstance -ClassName Win32_BIOS -ErrorAction SilentlyContinue
$sb = $null
try { $sb = Confirm-SecureBootUEFI -ErrorAction Stop } catch { $sb = $null }
[ordered]@{
  boardManufacturer = if ($bb) { $bb.Manufacturer } else { '' }
  boardProduct = if ($bb) { $bb.Product } else { '' }
  biosManufacturer = if ($bios) { $bios.Manufacturer } else { '' }
  biosVersion = if ($bios) { $bios.SMBIOSBIOSVersion } else { '' }
  biosReleaseDate = if ($bios -and $bios.ReleaseDate) { $bios.ReleaseDate.ToString('yyyy-MM-dd') } else { '' }
  secureBoot = $sb
} | ConvertTo-Json -Compress
"#;

    let text = run_powershell(script)?;
    serde_json::from_str(&text).ok()
}

fn query_wmic_baseboard() -> Option<(String, String)> {
    let out = run_cmd(
        "wmic",
        &["baseboard", "get", "Manufacturer,Product", "/format:list"],
    )?;
    let mut manufacturer = String::new();
    let mut product = String::new();
    for line in out.lines() {
        if let Some(v) = line.strip_prefix("Manufacturer=") {
            manufacturer = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Product=") {
            product = v.trim().to_string();
        }
    }
    if manufacturer.is_empty() && product.is_empty() {
        None
    } else {
        Some((manufacturer, product))
    }
}

fn query_wmic_bios() -> Option<(String, String, String)> {
    let out = run_cmd(
        "wmic",
        &[
            "bios",
            "get",
            "Manufacturer,Version,ReleaseDate",
            "/format:list",
        ],
    )?;
    let mut manufacturer = String::new();
    let mut version = String::new();
    let mut release_date = String::new();
    for line in out.lines() {
        if let Some(v) = line.strip_prefix("Manufacturer=") {
            manufacturer = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Version=") {
            version = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("ReleaseDate=") {
            release_date = format_wmic_date(v.trim());
        }
    }
    if manufacturer.is_empty() && version.is_empty() {
        None
    } else {
        Some((manufacturer, version, release_date))
    }
}

fn format_wmic_date(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 8 {
        format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8])
    } else if raw.is_empty() {
        String::new()
    } else {
        raw.to_string()
    }
}

fn query_secure_boot() -> Option<bool> {
    let script = r#"
try { if (Confirm-SecureBootUEFI) { 'true' } else { 'false' } } catch { '' }
"#;
    let text = run_powershell(script)?;
    match text.to_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn run_powershell(script: &str) -> Option<String> {
    #[cfg(windows)]
    let output = crate::utils::process_windows::hidden_powershell(script).ok()?;
    #[cfg(not(windows))]
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    #[cfg(windows)]
    let output = crate::utils::process_windows::silent_cmd(program)
        .args(args)
        .output()
        .ok()?;
    #[cfg(not(windows))]
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}
