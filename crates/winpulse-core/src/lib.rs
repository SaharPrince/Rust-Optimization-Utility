//! Shared WinPulse contracts and read-only Windows activation inspection.

pub mod capabilities;
pub mod change_control;
pub mod telemetry;

pub use telemetry::TelemetrySnapshot;
pub use capabilities::{
    is_critical_service, is_valid_service_name, PlatformServiceControlProvider,
    PlatformStorageProvider, ServiceControlProvider, ServiceInventory, ServiceRecord,
    ServiceStartupMode, StorageBreakdown, StorageProvider,
};

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// The baseline profile. It is intentionally the default so a fresh install
/// never applies optimization changes implicitly.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallProfile {
    #[default]
    Stock,
}

/// Risk classification for operations exposed by future, explicitly reviewed
/// maintenance commands.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    Tier1Safe,
    Tier2Review,
    Tier3Blocked,
}

/// Version metadata attached to a serialized system snapshot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotContract {
    pub schema_version: u32,
    pub captured_at_unix_ms: u64,
}

impl Default for SnapshotContract {
    fn default() -> Self {
        Self {
            schema_version: 1,
            captured_at_unix_ms: unix_time_ms(),
        }
    }
}

/// A coherent, serializable view of the machine and the selected install
/// profile. Telemetry is collected by the dedicated telemetry module.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSnapshot {
    pub contract: SnapshotContract,
    pub profile: InstallProfile,
    pub telemetry: TelemetrySnapshot,
}

/// Read-only values used to inspect Windows shell activation state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellActivationSnapshot {
    pub is_windows: bool,
    pub winlogon_shell: Option<String>,
    pub winlogon_userinit: Option<String>,
    pub ifeo_subkeys: Vec<String>,
    pub captured_at_unix_ms: u64,
}

/// IFEO and Winlogon are protected system-critical registry targets. Callers
/// must treat them as Tier 3 blocked regardless of any requested profile.
pub fn is_tier3_blocked(target: &str) -> bool {
    let service_target = target.trim().to_ascii_lowercase();
    if service_target.starts_with("service://") {
        return service_target
            .strip_prefix("service://")
            .and_then(|value| value.strip_suffix("/startup"))
            .map(|name| {
                !capabilities::is_valid_service_name(name)
                    || capabilities::is_critical_service(name)
            })
            .unwrap_or(true);
    }

    let normalized = target.replace('/', "\\").to_ascii_lowercase();

    normalized.split('\\').any(|segment| {
        matches!(
            segment.trim(),
            "ifeo" | "image file execution options" | "winlogon"
        )
    })
}

/// Collects the current shell activation values without modifying the registry.
/// On non-Windows platforms the result explicitly reports that inspection is
/// unsupported instead of returning fabricated values.
pub fn collect_shell_activation_snapshot() -> ShellActivationSnapshot {
    #[cfg(target_os = "windows")]
    let (winlogon_shell, winlogon_userinit, ifeo_subkeys) = {
        const WINLOGON_KEY: &str =
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
        const IFEO_KEY: &str =
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";

        (
            query_registry_value(WINLOGON_KEY, "Shell"),
            query_registry_value(WINLOGON_KEY, "Userinit"),
            query_registry_subkeys(IFEO_KEY),
        )
    };

    #[cfg(not(target_os = "windows"))]
    let (winlogon_shell, winlogon_userinit, ifeo_subkeys) = (None, None, Vec::new());

    ShellActivationSnapshot {
        is_windows: cfg!(target_os = "windows"),
        winlogon_shell,
        winlogon_userinit,
        ifeo_subkeys,
        captured_at_unix_ms: unix_time_ms(),
    }
}

#[cfg(target_os = "windows")]
fn query_registry_value(key: &str, value_name: &str) -> Option<String> {
    use std::process::Command;

    let output = Command::new("reg.exe")
        .args(["query", key, "/v", value_name])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            if !name.eq_ignore_ascii_case(value_name) {
                return None;
            }

            let _value_type = fields.next()?;
            let value = fields.collect::<Vec<_>>().join(" ");
            (!value.is_empty()).then_some(value)
        })
        .next()
}

#[cfg(target_os = "windows")]
fn query_registry_subkeys(key: &str) -> Vec<String> {
    use std::process::Command;

    let output = match Command::new("reg.exe").args(["query", key]).output() {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };

    let root = key.to_ascii_lowercase();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.to_ascii_lowercase().starts_with("hkey_")
                && line.to_ascii_lowercase() != root
        })
        .map(str::to_owned)
        .collect()
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{is_tier3_blocked, InstallProfile, SystemSnapshot};

    #[test]
    fn stock_is_the_default_install_profile() {
        assert_eq!(InstallProfile::default(), InstallProfile::Stock);
        assert_eq!(SystemSnapshot::default().profile, InstallProfile::Stock);
    }

    #[test]
    fn ifeo_is_tier_three_blocked() {
        assert!(is_tier3_blocked(
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options"
        ));
        assert!(is_tier3_blocked(r"IFEO\sample.exe"));
    }

    #[test]
    fn winlogon_is_tier_three_blocked() {
        assert!(is_tier3_blocked(
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon"
        ));
        assert!(is_tier3_blocked("winlogon"));
    }

    #[test]
    fn critical_service_targets_are_tier_three_blocked() {
        assert!(is_tier3_blocked("service://windefend/startup"));
        assert!(is_tier3_blocked("service://rpcss/startup"));
        assert!(is_tier3_blocked("service://invalid/name/startup"));
        assert!(!is_tier3_blocked("service://wsearch/startup"));
    }

    #[test]
    fn unrelated_registry_targets_are_not_tier_three_blocked() {
        assert!(!is_tier3_blocked(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer"
        ));
        assert!(!is_tier3_blocked(r"HKLM\Software\Policies\Windows"));
    }
}
