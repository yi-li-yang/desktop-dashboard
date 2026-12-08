//! Local machine readings for the System box: CPU, memory, NVIDIA GPU, a
//! network round trip and the busiest program.
//!
//! The box must cost the machine nothing it can notice. So: no child
//! processes, no driver, no administrator rights; the cheap readings run on
//! every poll and the one costly reading (the process list) on every tenth.

use super::{ProviderError, StatProvider};
use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use nvml_wrapper::Nvml;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

const POLL: Duration = Duration::from_secs(3);
/// The process list is read on every Nth poll (30 s).
const PROCESS_EVERY: u32 = 10;
/// Where the round trip is timed to: a TCP handshake with Cloudflare's public
/// resolver. ICMP needs administrator rights on Windows; a handshake takes
/// the same round trip.
const PING_TARGET: &str = "1.1.1.1:443";
const PING_TIMEOUT: Duration = Duration::from_secs(1);
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, PartialEq)]
struct TopProcess {
    name: String,
    /// Percent of the whole CPU (all cores), like Task Manager.
    cpu: f64,
    mem_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct GpuReading {
    name: String,
    usage: Option<u32>,
    temp_c: Option<u32>,
    vram_used: Option<u64>,
    vram_total: Option<u64>,
    power_mw: Option<u32>,
    fan_pct: Option<u32>,
}

struct Readings {
    cpu_usage: f32,
    per_core: Vec<f32>,
    mem_used: u64,
    mem_total: u64,
    gpu: Option<GpuReading>,
    ping_ms: Option<f64>,
    top: Option<TopProcess>,
}

struct Local {
    /// `None` when the operating system refuses the readings.
    sys: Option<System>,
    polls: u32,
    process_reads: u32,
    top: Option<TopProcess>,
}

pub struct SystemInfoProvider {
    local: Mutex<Local>,
    /// `None` when there is no NVIDIA driver; the box then shows no GPU rows.
    nvml: Option<Nvml>,
}

impl SystemInfoProvider {
    pub fn new() -> Self {
        Self {
            local: Mutex::new(Local { sys: System::new().ok(), polls: 0, process_reads: 0, top: None }),
            nvml: Nvml::init().ok(),
        }
    }

    fn read_gpu(&self) -> Option<GpuReading> {
        let device = self.nvml.as_ref()?.device_by_index(0).ok()?;
        let memory = device.memory_info().ok();
        Some(GpuReading {
            name: device.name().unwrap_or_else(|_| "GPU".into()),
            usage: device.utilization_rates().ok().map(|u| u.gpu),
            temp_c: device.temperature(TemperatureSensor::Gpu).ok(),
            vram_used: memory.as_ref().map(|m| m.used),
            vram_total: memory.as_ref().map(|m| m.total),
            power_mw: device.power_usage().ok(),
            fan_pct: device.fan_speed(0).ok(),
        })
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn gib(bytes: u64) -> f64 {
    round1(bytes as f64 / GIB)
}

fn percent(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        round1(used as f64 / total as f64 * 100.0)
    }
}

/// Sums CPU and memory by program name (a browser is many processes) and
/// returns the program that uses the most CPU. `cpu` comes in as percent of
/// one core and goes out as percent of all `cores`.
fn top_process<I>(processes: I, cores: usize) -> Option<TopProcess>
where
    I: IntoIterator<Item = (String, f32, u64)>,
{
    let mut by_name: HashMap<String, (f64, u64)> = HashMap::new();
    for (name, cpu, mem) in processes {
        let e = by_name.entry(name).or_default();
        e.0 += cpu as f64;
        e.1 += mem;
    }
    let cores = cores.max(1) as f64;
    by_name
        .into_iter()
        .max_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then_with(|| b.0.cmp(&a.0)))
        .map(|(name, (cpu, mem_bytes))| TopProcess { name, cpu: round1(cpu / cores), mem_bytes })
}

/// Pure: the JSON the System box draws from.
fn build_payload(r: &Readings) -> Value {
    let busiest = r.per_core.iter().copied().fold(0.0_f32, f32::max);
    json!({
        "cpu": {
            "usage": round1(r.cpu_usage as f64),
            "busiest_core": round1(busiest as f64),
            "cores": r.per_core.len(),
        },
        "memory": {
            "used_gb": gib(r.mem_used),
            "total_gb": gib(r.mem_total),
            "percent": percent(r.mem_used, r.mem_total),
        },
        "gpu": r.gpu.as_ref().map(|g| json!({
            "name": g.name,
            "usage": g.usage,
            "temp_c": g.temp_c,
            "vram_used_gb": g.vram_used.map(gib),
            "vram_total_gb": g.vram_total.map(gib),
            "vram_percent": match (g.vram_used, g.vram_total) {
                (Some(u), Some(t)) => Some(percent(u, t)),
                _ => None,
            },
            "power_w": g.power_mw.map(|mw| (mw as f64 / 1000.0).round()),
            "fan_pct": g.fan_pct,
        })),
        "ping_ms": r.ping_ms.map(|ms| ms.round()),
        "top": r.top.as_ref().map(|t| json!({
            "name": t.name,
            "cpu": t.cpu,
            "mem_gb": gib(t.mem_bytes),
        })),
    })
}

/// Time of one TCP handshake, or `None` when it fails or takes too long.
async fn ping() -> Option<f64> {
    let start = Instant::now();
    match tokio::time::timeout(PING_TIMEOUT, tokio::net::TcpStream::connect(PING_TARGET)).await {
        Ok(Ok(_)) => Some(start.elapsed().as_secs_f64() * 1000.0),
        _ => None,
    }
}

#[async_trait::async_trait]
impl StatProvider for SystemInfoProvider {
    fn id(&self) -> &'static str {
        "system-info"
    }

    fn poll_interval(&self) -> Duration {
        POLL
    }

    async fn fetch(&self) -> Result<Value, ProviderError> {
        let ping_ms = ping().await;
        let gpu = self.read_gpu();
        let mut local = self
            .local
            .lock()
            .map_err(|_| ProviderError::Other("System readings unavailable".into()))?;
        let local = &mut *local;
        let Some(sys) = local.sys.as_mut() else {
            return Err(ProviderError::Other("System readings unavailable".into()));
        };
        // CPU use is measured between two reads, so the first poll shows 0.
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let cores = sys.cpus().len();
        // A program's CPU use is also measured between two reads. The second
        // poll reads the list again so the line appears after 3 s, not 30.
        if local.polls % PROCESS_EVERY == 0 || local.polls == 1 {
            sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing().with_cpu().with_memory(),
            );
            local.process_reads = local.process_reads.saturating_add(1);
            if local.process_reads >= 2 {
                local.top = top_process(
                    sys.processes()
                        .iter()
                        .filter(|(pid, _)| pid.as_u32() != 0) // the idle process is not a program
                        .map(|(_, p)| (p.name().to_string_lossy().into_owned(), p.cpu_usage(), p.memory())),
                    cores,
                );
            }
        }
        local.polls = local.polls.wrapping_add(1);

        Ok(build_payload(&Readings {
            cpu_usage: sys.global_cpu_usage(),
            per_core: sys.cpus().iter().map(|c| c.usage()).collect(),
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory(),
            gpu,
            ping_ms,
            top: local.top.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings() -> Readings {
        Readings {
            cpu_usage: 12.34,
            per_core: vec![5.0, 97.26, 10.0, 0.0],
            mem_used: 12 * 1024 * 1024 * 1024,
            mem_total: 32 * 1024 * 1024 * 1024,
            gpu: None,
            ping_ms: Some(11.6),
            top: None,
        }
    }

    #[test]
    fn payload_without_gpu() {
        let v = build_payload(&readings());
        assert_eq!(v["cpu"]["usage"], 12.3);
        assert_eq!(v["cpu"]["busiest_core"], 97.3);
        assert_eq!(v["cpu"]["cores"], 4);
        assert_eq!(v["memory"]["used_gb"], 12.0);
        assert_eq!(v["memory"]["total_gb"], 32.0);
        assert_eq!(v["memory"]["percent"], 37.5);
        assert!(v["gpu"].is_null());
        assert_eq!(v["ping_ms"], 12.0);
        assert!(v["top"].is_null());
    }

    #[test]
    fn payload_with_gpu_and_missing_sensors() {
        let mut r = readings();
        r.ping_ms = None;
        r.gpu = Some(GpuReading {
            name: "Test GPU".into(),
            usage: Some(88),
            temp_c: Some(71),
            vram_used: Some(6 * 1024 * 1024 * 1024),
            vram_total: Some(24 * 1024 * 1024 * 1024),
            power_mw: Some(284_600),
            fan_pct: None,
        });
        let v = build_payload(&r);
        assert_eq!(v["gpu"]["usage"], 88);
        assert_eq!(v["gpu"]["temp_c"], 71);
        assert_eq!(v["gpu"]["vram_used_gb"], 6.0);
        assert_eq!(v["gpu"]["vram_percent"], 25.0);
        assert_eq!(v["gpu"]["power_w"], 285.0);
        assert!(v["gpu"]["fan_pct"].is_null());
        assert!(v["ping_ms"].is_null());
    }

    #[test]
    fn top_process_sums_by_name_and_scales_to_all_cores() {
        let top = top_process(
            vec![
                ("browser.exe".to_string(), 30.0, 100),
                ("game.exe".to_string(), 50.0, 4000),
                ("browser.exe".to_string(), 30.0, 200),
            ],
            4,
        )
        .unwrap();
        assert_eq!(top, TopProcess { name: "browser.exe".into(), cpu: 15.0, mem_bytes: 300 });
    }

    #[test]
    fn top_process_of_nothing_is_none() {
        assert_eq!(top_process(Vec::new(), 8), None);
    }

    #[test]
    fn zero_total_memory_does_not_divide_by_zero() {
        assert_eq!(percent(5, 0), 0.0);
    }

    /// Prints two real readings from this machine, to compare by eye with
    /// Task Manager and `nvidia-smi`: `cargo test live_reading -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_reading() {
        let provider = SystemInfoProvider::new();
        tauri::async_runtime::block_on(async {
            provider.fetch().await.unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
            let started = Instant::now();
            let v = provider.fetch().await.unwrap();
            println!("{v:#}
fetch took {:?}", started.elapsed());
        });
    }
}
