//! Single-pass system telemetry collection used by the WinPulse shell.

use serde::{Deserialize, Serialize};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::{Disks, System, MINIMUM_CPU_UPDATE_INTERVAL};

const BYTES_PER_MIB: u64 = 1024 * 1024;
const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// CPU, memory and aggregate mounted-volume telemetry from one collection pass.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    pub cpu_percent: f32,
    pub ram_used_mib: u64,
    pub ram_total_mib: u64,
    pub disk_free_gib: f64,
    pub disk_total_gib: f64,
    pub captured_at_unix_ms: u64,
}

/// Collects CPU percentage, RAM MiB and aggregate disk GiB.
///
/// CPU usage is sampled twice with sysinfo's minimum measurement interval
/// between reads; callers should run this function on a worker thread.
pub fn collect_telemetry() -> Result<TelemetrySnapshot, String> {
    let mut system =
        System::new().map_err(|error| format!("could not initialize system telemetry: {error}"))?;

    system.refresh_memory();
    system.refresh_cpu_usage();
    thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
    system.refresh_cpu_usage();

    let disks = Disks::new_with_refreshed_list()
        .map_err(|error| format!("could not enumerate mounted disks: {error}"))?;

    let (disk_total_bytes, disk_free_bytes) =
        disks.iter().fold((0_u64, 0_u64), |(total, free), disk| {
            (
                total.saturating_add(disk.total_space()),
                free.saturating_add(disk.available_space()),
            )
        });

    let cpu_percent = system.global_cpu_usage();
    let cpu_percent = if cpu_percent.is_finite() {
        cpu_percent.clamp(0.0, 100.0)
    } else {
        0.0
    };

    Ok(TelemetrySnapshot {
        cpu_percent,
        ram_used_mib: system.used_memory() / BYTES_PER_MIB,
        ram_total_mib: system.total_memory() / BYTES_PER_MIB,
        disk_free_gib: disk_free_bytes as f64 / BYTES_PER_GIB,
        disk_total_gib: disk_total_bytes as f64 / BYTES_PER_GIB,
        captured_at_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::{BYTES_PER_GIB, BYTES_PER_MIB};

    #[test]
    fn memory_units_are_binary_mebibytes() {
        assert_eq!(BYTES_PER_MIB, 1_048_576);
        assert_eq!(2 * BYTES_PER_MIB / BYTES_PER_MIB, 2);
    }

    #[test]
    fn disk_unit_is_binary_gibibytes() {
        assert_eq!(BYTES_PER_GIB, 1_073_741_824.0);
    }
}
