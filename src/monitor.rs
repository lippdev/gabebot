use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

#[cfg(windows)]
use crate::utils::process_windows::silent_cmd;
#[cfg(not(windows))]
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use serde::Serialize;
use sysinfo::{Disks, Networks, ProcessesToUpdate, System};

use super::gpu::GpuProbe;

static MONITOR: Lazy<Mutex<MonitorState>> = Lazy::new(|| Mutex::new(MonitorState::new()));
static DASHBOARD_SNAPSHOT: Lazy<Arc<RwLock<Option<DashboardMetrics>>>> =
    Lazy::new(|| Arc::new(RwLock::new(None)));
static MONITOR_BG_STARTED: AtomicBool = AtomicBool::new(false);
static COLLECT_TICK: AtomicU64 = AtomicU64::new(0);
const BG_INTERVAL_MS: u64 = 2000;

struct MonitorState {
    sys: System,
    static_cache: Option<StaticSnapshot>,
    static_cache_at: Option<Instant>,
    net_prev: Option<(u64, u64, Instant)>,
    /// Guardado entre ticks de propósito: os contadores de GPU do Windows são
    /// de taxa e precisam de duas amostras consecutivas para valer.
    gpu: GpuProbe,
}

impl MonitorState {
    fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();
        Self {
            sys,
            static_cache: None,
            static_cache_at: None,
            net_prev: None,
            gpu: GpuProbe::new(),
        }
    }

    fn refresh_cpu(&mut self) {
        self.sys.refresh_cpu_usage();
        thread::sleep(Duration::from_millis(200));
        self.sys.refresh_cpu_usage();
    }
}

#[derive(Clone)]
struct StaticSnapshot {
    cpu_name: String,
    gpu_name: String,
    ram_label: String,
    board: String,
    storage_label: String,
    mem_total_gb: u32,
    cpu_speed_mhz: u64,
    cpu_speed_max_mhz: u64,
    cpu_cores: usize,
    cpu_physical_cores: usize,
    ram_speed: u32,
    ram_type: String,
    gpu_vram_mb: u64,
    power_plan: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareInfoResponse {
    pub cpu: String,
    pub gpu: String,
    pub ram: String,
    pub board: String,
    pub storage: String,
    pub storage_free: String,
    pub cpu_load: f32,
    pub mem_free: String,
    pub mem_total: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeStatsResponse {
    pub cpu: CpuStats,
    pub gpu: GpuStats,
    pub ram: RamStats,
    pub disk: DiskStats,
    pub system: SystemStats,
    pub network: NetworkStats,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuStats {
    pub name: String,
    pub load: f32,
    pub speed: u64,
    pub speed_max: u64,
    pub cores: usize,
    pub physical_cores: usize,
    #[serde(rename = "coreLoads")]
    pub core_loads: Vec<f32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuStats {
    pub name: String,
    pub load: u32,
    pub temp: u32,
    pub vram: u64,
    pub vram_used: u64,
    pub vram_free: u64,
    pub clock_core: u32,
    pub clock_memory: u32,
    pub fan_speed: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RamStats {
    pub total: String,
    pub used: String,
    pub used_percent: f32,
    pub speed: u32,
    #[serde(rename = "type")]
    pub ram_type: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskStats {
    pub total: u32,
    pub used: u32,
    pub percent: f32,
    pub free_gb: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemStats {
    pub uptime: String,
    pub uptime_seconds: u64,
    pub power_plan: String,
    pub process_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStats {
    pub down_kbps: f32,
    pub up_kbps: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthAlert {
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealth {
    pub score: u8,
    pub alerts: Vec<HealthAlert>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardMetrics {
    pub hardware: HardwareInfoResponse,
    pub stats: RealtimeStatsResponse,
    pub health: SystemHealth,
}

pub fn start_background_monitor() {
    if MONITOR_BG_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    std::thread::spawn(|| {
        loop {
            let metrics = collect_dashboard_internal();
            if let Ok(mut guard) = DASHBOARD_SNAPSHOT.write() {
                *guard = Some(metrics);
            }
            std::thread::sleep(Duration::from_millis(BG_INTERVAL_MS));
        }
    });
}

fn read_dashboard_snapshot() -> Option<DashboardMetrics> {
    DASHBOARD_SNAPSHOT
        .read()
        .ok()
        .and_then(|guard| guard.clone())
}

pub fn get_hardware_info() -> HardwareInfoResponse {
    read_dashboard_snapshot()
        .map(|m| m.hardware)
        .unwrap_or_else(|| collect_dashboard_internal().hardware)
}

pub fn get_realtime_stats() -> RealtimeStatsResponse {
    read_dashboard_snapshot()
        .map(|m| m.stats)
        .unwrap_or_else(|| collect_dashboard_internal().stats)
}

pub fn get_dashboard_metrics() -> DashboardMetrics {
    read_dashboard_snapshot().unwrap_or_else(collect_dashboard_internal)
}

fn collect_dashboard_internal() -> DashboardMetrics {
    let tick = COLLECT_TICK.fetch_add(1, Ordering::Relaxed);
    let mut guard = MONITOR.lock().unwrap();
    guard.refresh_cpu();
    guard.sys.refresh_memory();
    if tick % 5 == 0 {
        guard.sys.refresh_processes(ProcessesToUpdate::All, true);
    }

    let statics = guard.ensure_static();
    let gpu_live = guard.gpu.sample(statics.gpu_vram_mb);
    let disk = read_disk_c();
    let network = guard.sample_network();

    let cpu_load = guard.sys.global_cpu_usage();
    let core_loads: Vec<f32> = guard.sys.cpus().iter().map(|c| c.cpu_usage()).collect();

    let total_mem = guard.sys.total_memory() as f64;
    let used_mem = guard.sys.used_memory() as f64;
    let avail_mem = guard.sys.available_memory() as f64;
    let mem_used_pct = if total_mem > 0.0 {
        (used_mem / total_mem * 100.0) as f32
    } else {
        0.0
    };
    let mem_total_gb = statics.mem_total_gb;
    let mem_free_gb = avail_mem / 1024.0 / 1024.0 / 1024.0;

    let uptime_secs = System::uptime();
    let stats = RealtimeStatsResponse {
        cpu: CpuStats {
            name: statics.cpu_name.clone(),
            load: (cpu_load * 10.0).round() / 10.0,
            speed: statics.cpu_speed_mhz,
            speed_max: statics.cpu_speed_max_mhz,
            cores: statics.cpu_cores,
            physical_cores: statics.cpu_physical_cores,
            core_loads: core_loads
                .iter()
                .map(|v| (v * 10.0).round() / 10.0)
                .collect(),
        },
        gpu: GpuStats {
            name: statics.gpu_name.clone(),
            load: gpu_live.load,
            temp: gpu_live.temp,
            vram: statics.gpu_vram_mb,
            vram_used: gpu_live.vram_used,
            vram_free: gpu_live.vram_free,
            clock_core: gpu_live.clock_core,
            clock_memory: gpu_live.clock_memory,
            fan_speed: gpu_live.fan_speed,
        },
        ram: RamStats {
            total: format!("{mem_total_gb:.1}"),
            used: format!("{:.1}", used_mem / 1024.0 / 1024.0 / 1024.0),
            used_percent: (mem_used_pct * 10.0).round() / 10.0,
            speed: statics.ram_speed,
            ram_type: statics.ram_type.clone(),
        },
        disk: disk.clone(),
        system: SystemStats {
            uptime: format_uptime(uptime_secs),
            uptime_seconds: uptime_secs,
            power_plan: statics.power_plan.clone(),
            process_count: guard.sys.processes().len(),
        },
        network,
    };

    let hardware = HardwareInfoResponse {
        cpu: statics.cpu_name.clone(),
        gpu: statics.gpu_name.clone(),
        ram: statics.ram_label.clone(),
        board: statics.board.clone(),
        storage: statics.storage_label.clone(),
        storage_free: format_storage_bytes((disk.free_gb * 1024.0 * 1024.0 * 1024.0) as u64),
        cpu_load: stats.cpu.load,
        mem_free: format!("{mem_free_gb:.1}"),
        mem_total: mem_total_gb,
    };

    let health = compute_health(&stats, mem_total_gb, mem_free_gb);

    DashboardMetrics {
        hardware,
        stats,
        health,
    }
}

impl MonitorState {
    fn ensure_static(&mut self) -> StaticSnapshot {
        let stale = self
            .static_cache_at
            .map(|t| t.elapsed() > Duration::from_secs(60))
            .unwrap_or(true);
        if stale || self.static_cache.is_none() {
            self.static_cache = Some(build_static_snapshot(&self.sys));
            self.static_cache_at = Some(Instant::now());
        }
        self.static_cache.clone().unwrap()
    }

    fn sample_network(&mut self) -> NetworkStats {
        let mut networks = Networks::new_with_refreshed_list();
        thread::sleep(Duration::from_millis(120));
        networks.refresh(true);

        let mut rx = 0u64;
        let mut tx = 0u64;
        for (_name, data) in networks.iter() {
            rx += data.received();
            tx += data.transmitted();
        }

        let now = Instant::now();
        let (down_kbps, up_kbps) = if let Some((prev_rx, prev_tx, prev_at)) = self.net_prev {
            let secs = prev_at.elapsed().as_secs_f32().max(0.12);
            (
                ((rx.saturating_sub(prev_rx)) as f32 / 1024.0) / secs,
                ((tx.saturating_sub(prev_tx)) as f32 / 1024.0) / secs,
            )
        } else {
            (0.0, 0.0)
        };
        self.net_prev = Some((rx, tx, now));

        NetworkStats {
            down_kbps: (down_kbps * 10.0).round() / 10.0,
            up_kbps: (up_kbps * 10.0).round() / 10.0,
        }
    }
}

fn build_static_snapshot(sys: &System) -> StaticSnapshot {
    let cpu_name = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Processador".into());

    let cpu_speed_mhz = sys.cpus().first().map(|c| c.frequency()).unwrap_or(0);
    let cpu_cores = sys.cpus().len();
    let cpu_physical = sys.physical_core_count().unwrap_or(cpu_cores) as usize;

    let mem_total_gb = (sys.total_memory() as f64 / 1024.0 / 1024.0 / 1024.0).round() as u32;
    let ram_label = format!("{mem_total_gb} GB");

    let gpu = super::gpu::query_identity();

    let (storage_label, _) = read_disk_totals();
    let board = query_wmic_board().unwrap_or_else(|| "Placa-mãe".into());
    let power_plan = query_power_plan();

    StaticSnapshot {
        cpu_name,
        gpu_name: gpu.name,
        ram_label,
        board,
        storage_label,
        mem_total_gb,
        cpu_speed_mhz: cpu_speed_mhz as u64,
        cpu_speed_max_mhz: cpu_speed_mhz as u64,
        cpu_cores,
        cpu_physical_cores: cpu_physical,
        ram_speed: 0,
        ram_type: String::new(),
        gpu_vram_mb: gpu.vram_mb,
        power_plan,
    }
}

fn read_disk_c() -> DiskStats {
    let disks = Disks::new_with_refreshed_list();
    let c = disks
        .iter()
        .find(|d| {
            d.mount_point()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with('c')
        })
        .or_else(|| disks.iter().next());

    let Some(d) = c else {
        return DiskStats {
            total: 0,
            used: 0,
            percent: 0.0,
            free_gb: 0.0,
        };
    };

    let total = d.total_space() as f64;
    let avail = d.available_space() as f64;
    let used = total - avail;
    let pct = if total > 0.0 {
        (used / total * 100.0) as f32
    } else {
        0.0
    };

    DiskStats {
        total: (total / 1024.0 / 1024.0 / 1024.0).round() as u32,
        used: (used / 1024.0 / 1024.0 / 1024.0).round() as u32,
        percent: (((pct * 10.0).round() / 10.0) as f32),
        free_gb: ((avail / 1024.0 / 1024.0 / 1024.0 * 10.0).round() / 10.0) as f32,
    }
}

fn read_disk_totals() -> (String, u64) {
    let disks = Disks::new_with_refreshed_list();
    let total: u64 = disks.iter().map(|d| d.total_space()).sum();
    (format_storage_bytes(total), total)
}

fn compute_health(
    stats: &RealtimeStatsResponse,
    mem_total_gb: u32,
    mem_free_gb: f64,
) -> SystemHealth {
    let mut score: i16 = 100;
    let mut alerts = Vec::new();

    if stats.cpu.load >= 90.0 {
        score -= 18;
        alerts.push(HealthAlert {
            level: "warn".into(),
            message: format!("CPU em carga crítica ({:.0}%)", stats.cpu.load),
        });
    } else if stats.cpu.load >= 75.0 {
        score -= 8;
        alerts.push(HealthAlert {
            level: "info".into(),
            message: format!("CPU com carga elevada ({:.0}%)", stats.cpu.load),
        });
    }

    if stats.ram.used_percent >= 90.0 {
        score -= 18;
        alerts.push(HealthAlert {
            level: "warn".into(),
            message: format!("RAM quase cheia ({:.0}%)", stats.ram.used_percent),
        });
    } else if stats.ram.used_percent >= 80.0 {
        score -= 8;
    }

    if stats.disk.percent >= 92.0 {
        score -= 22;
        alerts.push(HealthAlert {
            level: "warn".into(),
            message: format!(
                "Disco C: com pouco espaço ({:.0}% usado)",
                stats.disk.percent
            ),
        });
    } else if stats.disk.percent >= 85.0 {
        score -= 10;
    }

    if stats.gpu.temp >= 85 {
        score -= 12;
        alerts.push(HealthAlert {
            level: "warn".into(),
            message: format!("GPU aquecida ({}°C)", stats.gpu.temp),
        });
    }

    let min_free_gb = (mem_total_gb as f64 * 0.08).max(1.0);
    if mem_free_gb < min_free_gb {
        score -= 10;
        alerts.push(HealthAlert {
            level: "info".into(),
            message: format!("Memória livre baixa ({mem_free_gb:.1} GB)"),
        });
    }

    if stats.system.process_count > 220 {
        score -= 6;
        alerts.push(HealthAlert {
            level: "info".into(),
            message: format!("Muitos processos ativos ({})", stats.system.process_count),
        });
    }

    if alerts.is_empty() {
        alerts.push(HealthAlert {
            level: "ok".into(),
            message: "Sistema operando dentro dos parâmetros normais".into(),
        });
    }

    SystemHealth {
        score: score.clamp(0, 100) as u8,
        alerts,
    }
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else {
        format!("{hours}h {mins}m")
    }
}

fn format_storage_bytes(bytes: u64) -> String {
    let gb = 1024.0 * 1024.0 * 1024.0;
    let tb = gb * 1024.0;
    let b = bytes as f64;
    if b >= tb {
        format!("{:.2} TB", b / tb)
    } else {
        format!("{} GB", (b / gb).round() as u64)
    }
}

fn query_power_plan() -> String {
    let out = run_cmd("powercfg", &["/getactivescheme"]);
    out.and_then(|s| {
        s.rsplit('(')
            .next()
            .and_then(|part| part.strip_suffix(')'))
            .map(|name| name.trim().to_string())
    })
    .unwrap_or_else(|| "Desconhecido".into())
}

fn query_wmic_board() -> Option<String> {
    let out = run_cmd(
        "wmic",
        &["baseboard", "get", "Manufacturer,Product", "/format:list"],
    );
    out.map(|raw| {
        let mut manufacturer = String::new();
        let mut product = String::new();
        for line in raw.lines() {
            if let Some(v) = line.strip_prefix("Manufacturer=") {
                manufacturer = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("Product=") {
                product = v.trim().to_string();
            }
        }
        let label = format!("{manufacturer} {product}").trim().to_string();
        if label.is_empty() {
            "Placa-mãe".into()
        } else {
            label
        }
    })
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    #[cfg(windows)]
    let output = silent_cmd(program).args(args).output().ok()?;
    #[cfg(not(windows))]
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}
