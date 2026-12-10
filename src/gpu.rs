//! Métricas de GPU independentes de fabricante.
//!
//! entrega temperatura, clocks, fan e VRAM num tiro só. AMD e Intel não têm
//! equivalente, então caímos nos contadores de performance do Windows (PDH),
//! que são exatamente a fonte da coluna "GPU" do Gerenciador de Tarefas. Isso
//! faz o número do painel bater com o que o usuário vê no Windows.

use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::utils::process_windows::silent_cmd;
#[cfg(not(windows))]
use std::process::Command;

/// Amostra viva da GPU. Campos sem fonte disponível ficam em zero — o front
/// já trata zero como "não informado".
#[derive(Debug, Clone, Default)]
pub struct GpuLive {
    pub load: u32,
    pub temp: u32,
    pub clock_core: u32,
    pub clock_memory: u32,
    pub fan_speed: u32,
    /// MB
    pub vram_used: u64,
    /// MB
    pub vram_free: u64,
}

/// Identificação estática do adaptador (nome + VRAM total em MB).
#[derive(Debug, Clone)]
pub struct GpuIdentity {
    pub name: String,
    pub vram_mb: u64,
}

const TEMP_REFRESH: Duration = Duration::from_secs(15);
/// Se nenhum sensor WMI respondeu, só tentamos de novo bem mais tarde (o
/// usuário pode ter aberto o LibreHardwareMonitor no meio da sessão).
const TEMP_RETRY_WHEN_ABSENT: Duration = Duration::from_secs(300);

/// Coletor com estado — precisa viver entre ticks porque os contadores PDH de
/// taxa só produzem valor a partir da segunda amostra.
pub struct GpuProbe {
    /// `None` = ainda não testado.
    #[cfg(windows)]
    pdh: Option<pdh::PdhGpu>,
    #[cfg(windows)]
    pdh_broken: bool,
    temp_source: TempSource,
    temp_cache: Option<u32>,
    temp_checked_at: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TempSource {
    Unknown,
    Namespace(&'static str),
    Absent,
}

impl Default for GpuProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuProbe {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            pdh: None,
            #[cfg(windows)]
            pdh_broken: false,
            temp_source: TempSource::Unknown,
            temp_cache: None,
            temp_checked_at: None,
        }
    }

    /// Uma amostra. `vram_total_mb` vem do snapshot estático e só é usado para
    /// derivar a VRAM livre no caminho não-NVIDIA.
    pub fn sample(&mut self, vram_total_mb: u64) -> GpuLive {
        self.sample_generic(vram_total_mb)
    }

    #[cfg(windows)]
    fn sample_generic(&mut self, vram_total_mb: u64) -> GpuLive {
        let mut live = GpuLive::default();

        if !self.pdh_broken {
            if self.pdh.as_ref().map(|p| p.is_stale()).unwrap_or(true) {
                self.pdh = pdh::PdhGpu::open();
                if self.pdh.is_none() {
                    self.pdh_broken = true;
                }
            }
            if let Some(counters) = self.pdh.as_mut() {
                counters.collect();
                live.load = counters.utilization();
                live.vram_used = counters.dedicated_usage_mb();
            }
        }

        if vram_total_mb > 0 {
            live.vram_free = vram_total_mb.saturating_sub(live.vram_used);
        }
        live.temp = self.temperature();
        live
    }

    #[cfg(not(windows))]
    fn sample_generic(&mut self, _vram_total_mb: u64) -> GpuLive {
        GpuLive::default()
    }

    /// AMD/Intel não expõem temperatura por caminho nativo do Windows. Se o
    /// usuário tiver LibreHardwareMonitor ou OpenHardwareMonitor rodando,
    /// aproveitamos o namespace WMI deles; senão devolvemos 0 e paramos de
    /// tentar (cada consulta custa um spawn de PowerShell).
    fn temperature(&mut self) -> u32 {
        let due = match (self.temp_checked_at, self.temp_source) {
            (None, _) => true,
            (Some(at), TempSource::Absent) => at.elapsed() >= TEMP_RETRY_WHEN_ABSENT,
            (Some(at), _) => at.elapsed() >= TEMP_REFRESH,
        };
        if !due {
            return self.temp_cache.unwrap_or(0);
        }
        self.temp_checked_at = Some(Instant::now());

        let namespaces: &[&'static str] = match self.temp_source {
            TempSource::Namespace(ns) => &[ns],
            _ => &["root/LibreHardwareMonitor", "root/OpenHardwareMonitor"],
        };

        for ns in namespaces {
            if let Some(value) = query_hardware_monitor_gpu_temp(ns) {
                self.temp_source = TempSource::Namespace(ns);
                self.temp_cache = Some(value);
                return value;
            }
        }

        self.temp_source = TempSource::Absent;
        self.temp_cache = None;
        0
    }
}

pub fn query_identity() -> GpuIdentity {
    #[cfg(windows)]
    if let Some(identity) = registry::query_display_adapter() {
        return identity;
    }

    GpuIdentity {
        name: "GPU".into(),
        vram_mb: 0,
    }
}

fn query_hardware_monitor_gpu_temp(namespace: &str) -> Option<u32> {
    let script = format!(
        "(Get-CimInstance -Namespace {namespace} -ClassName Sensor -ErrorAction Stop | \
         Where-Object {{ $_.SensorType -eq 'Temperature' -and $_.Name -match 'GPU' }} | \
         Select-Object -First 1).Value"
    );
    let raw = run_cmd(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )?;
    let value = raw.trim().replace(',', ".").parse::<f64>().ok()?;
    if (5.0..=125.0).contains(&value) {
        Some(value.round() as u32)
    } else {
        None
    }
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

#[cfg(windows)]
mod pdh {
    //! Contadores `GPU Engine` / `GPU Adapter Memory` do Windows via PDH.
    //!
    //! São contadores de taxa: a primeira coleta só arma o estado interno, o
    //! valor formatado só existe a partir da segunda. Por isso a query fica
    //! aberta entre os ticks do monitor em vez de ser recriada a cada leitura.

    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use windows::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA, PdhAddEnglishCounterW,
        PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows::core::PCWSTR;

    const ENGINE_PATH: &str = r"\GPU Engine(*)\Utilization Percentage";
    const ADAPTER_MEMORY_PATH: &str = r"\GPU Adapter Memory(*)\Dedicated Usage";
    const ERROR_SUCCESS: u32 = 0;
    /// Instâncias PDH com curinga são expandidas na criação da query. Processos
    /// que nascem depois (justamente o jogo que o usuário acabou de abrir) só
    /// aparecem se a query for refeita de tempos em tempos.
    const REBUILD_AFTER: Duration = Duration::from_secs(60);
    /// Espera entre as duas primeiras coletas para o primeiro valor já sair
    /// válido em vez de zerado.
    const PRIME_DELAY: Duration = Duration::from_millis(250);

    pub struct PdhGpu {
        query: isize,
        engine: isize,
        adapter_memory: isize,
        opened_at: Instant,
        /// Último valor bom — cobre o intervalo em que a query foi recriada e
        /// ainda não tem duas amostras, evitando o pico de 0% na UI.
        last_load: u32,
        last_vram_mb: u64,
    }

    impl PdhGpu {
        pub fn open() -> Option<Self> {
            unsafe {
                let mut query: isize = 0;
                if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != ERROR_SUCCESS {
                    return None;
                }

                let engine_path = wide(ENGINE_PATH);
                let mut engine: isize = 0;
                if PdhAddEnglishCounterW(query, PCWSTR(engine_path.as_ptr()), 0, &mut engine)
                    != ERROR_SUCCESS
                {
                    let _ = PdhCloseQuery(query);
                    return None;
                }

                // VRAM é opcional: em alguns drivers o provider não existe.
                let memory_path = wide(ADAPTER_MEMORY_PATH);
                let mut adapter_memory: isize = 0;
                if PdhAddEnglishCounterW(
                    query,
                    PCWSTR(memory_path.as_ptr()),
                    0,
                    &mut adapter_memory,
                ) != ERROR_SUCCESS
                {
                    adapter_memory = 0;
                }

                if PdhCollectQueryData(query) != ERROR_SUCCESS {
                    let _ = PdhCloseQuery(query);
                    return None;
                }
                std::thread::sleep(PRIME_DELAY);

                Some(Self {
                    query,
                    engine,
                    adapter_memory,
                    opened_at: Instant::now(),
                    last_load: 0,
                    last_vram_mb: 0,
                })
            }
        }

        pub fn is_stale(&self) -> bool {
            self.opened_at.elapsed() >= REBUILD_AFTER
        }

        pub fn collect(&mut self) {
            unsafe {
                let _ = PdhCollectQueryData(self.query);
            }
        }

        /// Cada instância é `pid_<n>_luid_<hi>_<lo>_phys_<n>_eng_<n>_engtype_<x>`:
        /// um par processo × motor. Somamos os processos dentro do mesmo motor e
        /// pegamos o motor mais ocupado — é a conta que o Gerenciador de Tarefas
        /// mostra como "GPU".
        pub fn utilization(&mut self) -> u32 {
            let items = read_counter_array(self.engine);
            if items.is_empty() {
                return self.last_load;
            }

            let mut engines: HashMap<&str, f64> = HashMap::new();
            for (name, value) in &items {
                let key = match name.find("_luid_") {
                    Some(idx) => &name[idx + 1..],
                    None => name.as_str(),
                };
                *engines.entry(key).or_insert(0.0) += value.max(0.0);
            }

            let busiest = engines.values().copied().fold(0.0_f64, f64::max);
            self.last_load = busiest.round().clamp(0.0, 100.0) as u32;
            self.last_load
        }

        pub fn dedicated_usage_mb(&mut self) -> u64 {
            if self.adapter_memory == 0 {
                return self.last_vram_mb;
            }
            let items = read_counter_array(self.adapter_memory);
            if items.is_empty() {
                return self.last_vram_mb;
            }
            // Uma instância por adaptador: a que mais consome é a placa em uso.
            let bytes = items.iter().map(|(_, v)| *v).fold(0.0_f64, f64::max);
            if bytes > 0.0 {
                self.last_vram_mb = (bytes / 1024.0 / 1024.0).round() as u64;
            }
            self.last_vram_mb
        }
    }

    impl Drop for PdhGpu {
        fn drop(&mut self) {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read_counter_array(counter: isize) -> Vec<(String, f64)> {
        if counter == 0 {
            return Vec::new();
        }
        unsafe {
            let mut size: u32 = 0;
            let mut count: u32 = 0;
            // Primeira chamada só descobre o tamanho do buffer.
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
                != PDH_MORE_DATA
                || size == 0
            {
                return Vec::new();
            }

            let item_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            // O PDH grava os nomes na cauda do mesmo buffer, então reservamos em
            // bytes e só interpretamos os `count` primeiros itens.
            let slots = (size as usize).div_ceil(item_size).max(1);
            let mut buffer: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![Default::default(); slots];

            if PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(buffer.as_mut_ptr()),
            ) != ERROR_SUCCESS
            {
                return Vec::new();
            }

            let mut out = Vec::with_capacity(count as usize);
            for item in buffer.iter().take(count as usize) {
                // 0 = válido, 1 = válido e novo; qualquer outro é lixo.
                if item.FmtValue.CStatus > 1 {
                    continue;
                }
                let name = item.szName.to_string().unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                out.push((name, item.FmtValue.Anonymous.doubleValue));
            }
            out
        }
    }
}

#[cfg(windows)]
mod registry {
    //! Identidade da GPU pela classe de display do registro. É o caminho que o
    //! próprio Windows usa e não depende de WMI nem de spawn de processo.

    use super::GpuIdentity;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    const DISPLAY_CLASS: &str =
        "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";
    /// O Windows numera os adaptadores sequencialmente; 8 cobre qualquer
    /// máquina real (iGPU + dGPU + adaptadores virtuais).
    const MAX_ADAPTERS: u32 = 8;

    pub fn query_display_adapter() -> Option<GpuIdentity> {
        let mut best: Option<GpuIdentity> = None;

        for index in 0..MAX_ADAPTERS {
            let subkey = format!("{DISPLAY_CLASS}\\{index:04}");
            let Some(hkey) = open_key(&subkey) else {
                continue;
            };

            let name = read_string(hkey, "DriverDesc").unwrap_or_default();
            let vram_mb = read_u64(hkey, "HardwareInformation.qwMemorySize")
                .map(|bytes| bytes / 1024 / 1024)
                .unwrap_or(0);

            unsafe {
                let _ = RegCloseKey(hkey);
            }

            // O adaptador básico da Microsoft aparece quando o driver não
            // carregou — nunca é a placa que o usuário quer ver.
            if name.is_empty() || name.contains("Basic Display") {
                continue;
            }

            let candidate = GpuIdentity { name, vram_mb };
            let better = best
                .as_ref()
                .map(|current| candidate.vram_mb > current.vram_mb)
                .unwrap_or(true);
            if better {
                best = Some(candidate);
            }
        }

        best
    }

    fn open_key(subkey: &str) -> Option<HKEY> {
        let wide: Vec<u16> = OsStr::new(subkey)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wide.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
            .ok()
            .ok()?;
        }
        Some(hkey)
    }

    fn read_raw(hkey: HKEY, value: &str, buffer: &mut [u8]) -> Option<u32> {
        let name: Vec<u16> = OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut kind = REG_VALUE_TYPE::default();
        let mut len = buffer.len() as u32;
        let ok = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind as *mut _),
                Some(buffer.as_mut_ptr()),
                Some(&mut len),
            )
            .is_ok()
        };
        if ok { Some(len) } else { None }
    }

    fn read_string(hkey: HKEY, value: &str) -> Option<String> {
        let mut buffer = [0u8; 512];
        let len = read_raw(hkey, value, &mut buffer)? as usize;
        if len < 2 {
            return None;
        }
        let wide: Vec<u16> = buffer[..len.min(buffer.len())]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        let text = String::from_utf16_lossy(&wide).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    }

    fn read_u64(hkey: HKEY, value: &str) -> Option<u64> {
        let mut buffer = [0u8; 8];
        let len = read_raw(hkey, value, &mut buffer)?;
        if len < 8 {
            return None;
        }
        let bytes = u64::from_le_bytes(buffer);
        if bytes > 0 { Some(bytes) } else { None }
    }
}
