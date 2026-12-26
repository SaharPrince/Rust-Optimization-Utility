use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::Manager;
use tauri::utils::acl::{
    resolved::{Resolved, ResolvedCommand},
    ExecutionContext,
};
use winpulse_core::{
    capabilities::{PlatformServiceControlProvider, PlatformStorageProvider},
    change_control::{
        read_hide_file_extensions_value, read_recent_audit_entries, AuditEvent, AuditEventKind,
        ChangeDiff, ChangePlan, ExecutionReport, JsonlAuditLog, PlannedChange, RollbackEntry,
        ServicePreApplySnapshot, ServiceStartupAdapter, StockRollbackSnapshot, Tier1ActionAdapter,
        Tier1PreApplySnapshot, TIER1_SHOW_FILE_EXTENSIONS_TARGET,
    },
    collect_shell_activation_snapshot,
    telemetry::{collect_telemetry, TelemetrySnapshot},
    InstallProfile, ServiceControlProvider, ServiceInventory, ServiceStartupMode,
    StorageBreakdown, StorageProvider, ShellActivationSnapshot, SnapshotContract, SystemSnapshot,
    is_critical_service, is_valid_service_name,
};

static CHANGE_CONTROL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_change_control() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    CHANGE_CONTROL_LOCK
        .lock()
        .map_err(|_| "the change-control transaction lock is poisoned; restart WinPulse".to_owned())
}

/// Serve the three allow-listed frontend files directly from the executable.
/// This avoids a PHF dependency while keeping the production UI self-contained.
struct WinPulseAssets;

impl tauri::Assets<tauri::Wry> for WinPulseAssets {
    fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
        match key.as_ref() {
            "/index.html" => {
                Some(Cow::Borrowed(include_bytes!("../../ui/index.html") as &'static [u8]))
            }
            "/src/main.js" => {
                Some(Cow::Borrowed(include_bytes!("../../ui/src/main.ts") as &'static [u8]))
            }
            "/src/styles/tokens.css" => Some(Cow::Borrowed(
                include_bytes!("../../ui/src/styles/tokens.css") as &'static [u8],
            )),
            _ => None,
        }
    }

    fn iter(&self) -> Box<AssetsIter<'_>> {
        let assets: [(&'static str, &'static [u8]); 3] = [
            (
                "/index.html",
                include_bytes!("../../ui/index.html") as &'static [u8],
            ),
            (
                "/src/main.js",
                include_bytes!("../../ui/src/main.ts") as &'static [u8],
            ),
            (
                "/src/styles/tokens.css",
                include_bytes!("../../ui/src/styles/tokens.css") as &'static [u8],
            ),
        ];

        Box::new(
            assets
                .into_iter()
                .map(|(path, bytes)| (Cow::Borrowed(path), Cow::Borrowed(bytes))),
        )
    }

    fn csp_hashes(
        &self,
        _html_path: &AssetKey,
    ) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

#[tauri::command]
async fn get_telemetry() -> Result<TelemetrySnapshot, String> {
    tauri::async_runtime::spawn_blocking(collect_telemetry)
        .await
        .map_err(|error| format!("telemetry worker failed: {error}"))?
}

#[tauri::command]
async fn get_activation_snapshot() -> Result<ShellActivationSnapshot, String> {
    tauri::async_runtime::spawn_blocking(collect_shell_activation_snapshot)
        .await
        .map_err(|error| format!("activation inspection worker failed: {error}"))
}

/// Query the real Windows Service Control Manager inventory on a blocking worker.
#[tauri::command]
async fn list_services_and_startup() -> Result<ServiceInventory, String> {
    let provider = PlatformServiceControlProvider::default();
    tauri::async_runtime::spawn_blocking(move || provider.list_services_and_startup())
        .await
        .map_err(|error| format!("service inventory worker failed: {error}"))?
}

/// Perform a bounded, read-only size scan of known temporary and cache folders.
#[tauri::command]
async fn scan_storage_breakdown() -> Result<StorageBreakdown, String> {
    let provider = PlatformStorageProvider::default();
    tauri::async_runtime::spawn_blocking(move || provider.scan_storage_breakdown())
        .await
        .map_err(|error| format!("storage analysis worker failed: {error}"))?
}

fn capture_service_pre_apply_snapshot(
    provider: &impl ServiceControlProvider,
    service_name: &str,
) -> Result<(ServicePreApplySnapshot, u64), String> {
    if !is_valid_service_name(service_name) {
        return Err("service name contains unsupported characters".to_owned());
    }
    if is_critical_service(service_name) {
        return Err(format!("Tier 3 protected service is blocked: {service_name}"));
    }

    let telemetry = collect_telemetry()
        .map_err(|error| format!("could not capture pre-change system telemetry: {error}"))?;
    let system = SystemSnapshot {
        contract: SnapshotContract::default(),
        profile: InstallProfile::Stock,
        telemetry,
    };
    let shell_activation = collect_shell_activation_snapshot();
    if !shell_activation.is_windows {
        return Err("service startup changes are supported only on Windows".to_owned());
    }

    let before = provider
        .get_startup_mode(service_name)
        .map_err(|error| format!("could not capture {service_name} startup mode: {error}"))?;
    let rollback_timestamp = unix_time_ms()
        .max(system.contract.captured_at_unix_ms.saturating_add(1))
        .max(shell_activation.captured_at_unix_ms.saturating_add(1));
    let rollback = StockRollbackSnapshot {
        profile: InstallProfile::Stock,
        captured_at_unix_ms: rollback_timestamp,
        entries: vec![RollbackEntry {
            target: winpulse_core::capabilities::service_startup_target(service_name),
            value: Some(before.as_str().to_owned()),
        }],
    };
    let created_at_unix_ms = unix_time_ms().max(rollback_timestamp.saturating_add(1));

    Ok((
        ServicePreApplySnapshot {
            system,
            shell_activation,
            rollback,
        },
        created_at_unix_ms,
    ))
}

/// Change only the selected Win32 service startup type. The live value is
/// rechecked against a fresh Stock snapshot; audit failure invokes compensation.
#[tauri::command]
async fn set_service_startup_mode(
    app: tauri::AppHandle<tauri::Wry>,
    service_name: String,
    startup_mode: ServiceStartupMode,
) -> Result<Tier1ActionResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _change_control_guard = lock_change_control()?;
        if !is_valid_service_name(&service_name) {
            return Err("service name contains unsupported characters".to_owned());
        }
        if is_critical_service(&service_name) {
            return Err(format!("Tier 3 protected service is blocked: {service_name}"));
        }

        let provider = PlatformServiceControlProvider::default();
        let audit_path = change_audit_path(&app)?;
        let _existing_audit = recent_tier1_audit(&audit_path)?;
        let (snapshot, created_at_unix_ms) =
            capture_service_pre_apply_snapshot(&provider, &service_name)?;
        let mut audit = open_change_audit(&audit_path)?;
        let report = ServiceStartupAdapter::execute_set_startup_mode(
            &provider,
            Some(&snapshot),
            &service_name,
            startup_mode,
            created_at_unix_ms,
            &mut audit,
        )
        .map_err(|error| format!("service startup change failed: {error}"))?;
        drop(audit);

        let recent_audit = recent_tier1_audit(&audit_path)?;
        Ok(Tier1ActionResult {
            action: "service_startup_updated".to_owned(),
            report,
            recent_audit,
        })
    })
    .await
    .map_err(|error| format!("service startup worker failed: {error}"))?
}

/// Read-only response containing a validated dry-run diff and recent audit data.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeControlSnapshot {
    diff: ChangeDiff,
    recent_audit: Vec<AuditEvent>,
}

/// Validate a proposed change plan without executing it, then read recent
/// JSONL audit events from WinPulse's private application-data directory.
/// The frontend cannot supply an arbitrary audit path and this command has
/// no registry, process, shell or filesystem-write capability.
#[tauri::command]
async fn get_change_control_snapshot(
    app: tauri::AppHandle<tauri::Wry>,
    plan: ChangePlan,
    recent_limit: Option<usize>,
) -> Result<ChangeControlSnapshot, String> {
    let audit_path = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("could not resolve WinPulse app-data directory: {error}"))?
        .join("audit")
        .join("change-control.jsonl");

    tauri::async_runtime::spawn_blocking(move || {
        let _change_control_guard = lock_change_control()?;
        let diff = plan
            .dry_run_diff()
            .map_err(|error| format!("change plan preview rejected: {error}"))?;
        let recent_audit = match read_recent_audit_entries(
            &audit_path,
            recent_limit.unwrap_or(20),
        ) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("could not read change audit log: {error}")),
        };

        Ok(ChangeControlSnapshot { diff, recent_audit })
    })
    .await
    .map_err(|error| format!("change-control inspection worker failed: {error}"))?
}


/// Preview produced from a fresh backend-captured Stock pre-apply snapshot.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Tier1ActionPreview {
    plan_id: String,
    before_value: Option<String>,
    after_value: Option<String>,
    diff: ChangeDiff,
}

/// Result of a guarded apply or rollback, including the latest persisted journal.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Tier1ActionResult {
    action: String,
    report: ExecutionReport,
    recent_audit: Vec<AuditEvent>,
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

fn capture_tier1_pre_apply_snapshot() -> Result<(Tier1PreApplySnapshot, u64), String> {
    let telemetry = collect_telemetry()
        .map_err(|error| format!("could not capture pre-apply system telemetry: {error}"))?;
    let system = SystemSnapshot {
        contract: SnapshotContract::default(),
        profile: InstallProfile::Stock,
        telemetry,
    };

    let shell_activation = collect_shell_activation_snapshot();
    if !shell_activation.is_windows {
        return Err("Tier 1 Explorer changes are supported only on Windows".to_owned());
    }

    let before = read_hide_file_extensions_value()?;
    let rollback_timestamp = unix_time_ms()
        .max(system.contract.captured_at_unix_ms.saturating_add(1))
        .max(shell_activation.captured_at_unix_ms.saturating_add(1));
    let rollback = StockRollbackSnapshot {
        profile: InstallProfile::Stock,
        captured_at_unix_ms: rollback_timestamp,
        entries: vec![RollbackEntry {
            target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
            value: before,
        }],
    };

    let created_at_unix_ms = unix_time_ms().max(rollback_timestamp.saturating_add(1));
    Ok((
        Tier1PreApplySnapshot {
            system,
            shell_activation,
            rollback,
        },
        created_at_unix_ms,
    ))
}

fn change_audit_path(app: &tauri::AppHandle<tauri::Wry>) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join("audit").join("change-control.jsonl"))
        .map_err(|error| format!("could not resolve WinPulse app-data directory: {error}"))
}

fn open_change_audit(path: &Path) -> Result<JsonlAuditLog, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create change audit directory: {error}"))?;
    }
    JsonlAuditLog::open(path)
        .map_err(|error| format!("could not open change audit log: {error}"))
}

fn recent_tier1_audit(path: &Path) -> Result<Vec<AuditEvent>, String> {
    match read_recent_audit_entries(path, 100) {
        Ok(events) => Ok(events),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("could not read change audit log: {error}")),
    }
}

#[derive(Clone)]
struct Tier1RollbackCandidate {
    plan_id: String,
    change: PlannedChange,
    rollback_entry: RollbackEntry,
}

fn last_unrolled_tier1_action(events: &[AuditEvent]) -> Option<Tier1RollbackCandidate> {
    let mut candidates = Vec::new();
    let mut completed = HashSet::new();
    let mut rolled_back = HashSet::new();

    for event in events {
        if event.profile != InstallProfile::Stock {
            continue;
        }
        if event.plan_id.starts_with("tier1-show-file-extensions-")
            && event.kind == AuditEventKind::ChangeApplied
        {
            if let (Some(change), Some(rollback_entry)) =
                (event.change.as_ref(), event.rollback_entry.as_ref())
            {
                let target_matches = change.target.eq_ignore_ascii_case(TIER1_SHOW_FILE_EXTENSIONS_TARGET)
                    && rollback_entry.target.eq_ignore_ascii_case(TIER1_SHOW_FILE_EXTENSIONS_TARGET);
                if target_matches
                    && change.before == rollback_entry.value
                    && [change.before.as_deref(), change.after.as_deref(), rollback_entry.value.as_deref()]
                        .iter()
                        .all(|value| matches!(value, None | Some("0") | Some("1")))
                {
                    candidates.push(Tier1RollbackCandidate {
                        plan_id: event.plan_id.clone(),
                        change: change.clone(),
                        rollback_entry: rollback_entry.clone(),
                    });
                }
            }
        }

        if event.kind == AuditEventKind::Completed {
            if event.plan_id.starts_with("tier1-show-file-extensions-") {
                completed.insert(event.plan_id.clone());
            } else if let Some(original_plan_id) = event.plan_id.strip_prefix("tier1-rollback-of-") {
                rolled_back.insert(original_plan_id.to_owned());
            }
        }
    }

    candidates
        .into_iter()
        .rev()
        .find(|candidate| completed.contains(&candidate.plan_id) && !rolled_back.contains(&candidate.plan_id))
}

/// Capture a real pre-apply snapshot and return a dry-run diff. This command
/// never writes the registry or audit log.
#[tauri::command]
async fn preview_tier1_action() -> Result<Tier1ActionPreview, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let (snapshot, created_at_unix_ms) = capture_tier1_pre_apply_snapshot()?;
        let plan = Tier1ActionAdapter::build_show_file_extensions_plan(
            Some(&snapshot),
            created_at_unix_ms,
        )
        .map_err(|error| format!("Tier 1 preview rejected: {error}"))?;
        let before_value = plan.changes.first().and_then(|change| change.before.clone());
        let after_value = plan.changes.first().and_then(|change| change.after.clone());
        let diff = plan
            .dry_run_diff()
            .map_err(|error| format!("Tier 1 preview diff rejected: {error}"))?;
        Ok(Tier1ActionPreview {
            plan_id: plan.id,
            before_value,
            after_value,
            diff,
        })
    })
    .await
    .map_err(|error| format!("Tier 1 preview worker failed: {error}"))?
}

/// Re-capture the setting immediately before applying. The frontend must send
/// the value it previewed; if it changed in the meantime, the command refuses.
#[tauri::command]
async fn apply_tier1_action(
    app: tauri::AppHandle<tauri::Wry>,
    expected_before: Option<String>,
) -> Result<Tier1ActionResult, String> {
    let audit_path = change_audit_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _change_control_guard = lock_change_control()?;
        // The append-only journal is the source of the rollback value. Refuse
        // to mutate if its recent complete records cannot be parsed.
        let _existing_audit = recent_tier1_audit(&audit_path)?;
        let (snapshot, created_at_unix_ms) = capture_tier1_pre_apply_snapshot()?;
        let plan = Tier1ActionAdapter::build_show_file_extensions_plan(
            Some(&snapshot),
            created_at_unix_ms,
        )
        .map_err(|error| format!("Tier 1 apply rejected: {error}"))?;
        let actual_before = plan.changes.first().and_then(|change| change.before.clone());
        if actual_before != expected_before {
            return Err("HideFileExt changed after preview; preview the action again before applying".to_owned());
        }

        let mut audit = open_change_audit(&audit_path)?;
        let report = Tier1ActionAdapter::execute_show_file_extensions(
            Some(&snapshot),
            created_at_unix_ms,
            &mut audit,
        )
        .map_err(|error| format!("Tier 1 apply failed: {error}"))?;
        drop(audit);
        let recent_audit = recent_tier1_audit(&audit_path)?;
        Ok(Tier1ActionResult {
            action: "applied".to_owned(),
            report,
            recent_audit,
        })
    })
    .await
    .map_err(|error| format!("Tier 1 apply worker failed: {error}"))?
}

/// Roll back the newest completed Tier 1 action that has not already been
/// rolled back. Only the fixed HideFileExt target and its audited old value
/// can be restored; the fresh snapshot must still match the applied value.
#[tauri::command]
async fn rollback_last_action(
    app: tauri::AppHandle<tauri::Wry>,
) -> Result<Tier1ActionResult, String> {
    let audit_path = change_audit_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _change_control_guard = lock_change_control()?;
        let events = recent_tier1_audit(&audit_path)?;
        let candidate = last_unrolled_tier1_action(&events)
            .ok_or_else(|| "no completed, unrolled Tier 1 action is available in the recent audit journal".to_owned())?;

        let (snapshot, created_at_unix_ms) = capture_tier1_pre_apply_snapshot()?;
        let mut audit = open_change_audit(&audit_path)?;
        let report = Tier1ActionAdapter::execute_rollback_show_file_extensions(
            Some(&snapshot),
            &candidate.plan_id,
            &candidate.change,
            &candidate.rollback_entry,
            created_at_unix_ms,
            &mut audit,
        )
        .map_err(|error| format!("Tier 1 rollback rejected: {error}"))?;
        drop(audit);
        let recent_audit = recent_tier1_audit(&audit_path)?;
        Ok(Tier1ActionResult {
            action: "rolled_back".to_owned(),
            report,
            recent_audit,
        })
    })
    .await
    .map_err(|error| format!("Tier 1 rollback worker failed: {error}"))?
}

fn build_context() -> tauri::Context<tauri::Wry> {
    // The repository's permitted paths exclude tauri.conf.json and build.rs.
    // Keep the small runtime configuration here and serve only the embedded UI.
    let config = serde_json::from_str::<tauri::Config>(
        r#"{
            "productName": "WinPulse",
            "version": "0.1.0",
            "identifier": "com.saharprince.winpulse",
            "app": {
                "withGlobalTauri": true,
                "windows": [{
                    "label": "main",
                    "title": "WinPulse",
                    "width": 1380,
                    "height": 900,
                    "minWidth": 900,
                    "minHeight": 620,
                    "resizable": true
                }],
                "security": {
                    "csp": "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost"
                }
            }
        }"#,
    )
    .expect("the embedded WinPulse Tauri configuration must be valid");

    // Register only the local-window commands explicitly used by the shell.
    // Privileged service changes still pass the guarded Stock rollback adapter.
    let mut resolved = Resolved::default();
    for command in [
        "get_telemetry",
        "get_activation_snapshot",
        "list_services_and_startup",
        "set_service_startup_mode",
        "scan_storage_breakdown",
        "get_change_control_snapshot",
        "preview_tier1_action",
        "apply_tier1_action",
        "rollback_last_action",
    ] {
        resolved.allowed_commands.insert(
            command.to_owned(),
            vec![ResolvedCommand {
                context: ExecutionContext::Local,
                windows: vec!["main".parse().expect("valid Tauri window pattern")],
                ..Default::default()
            }],
        );
    }

    let runtime_authority = tauri::runtime_authority!(Default::default(), resolved);

    let package_info = tauri::PackageInfo {
        name: "WinPulse".to_owned(),
        version: "0.1.0".parse().expect("valid package version"),
        authors: "",
        description: "WinPulse Windows system tools",
        crate_name: "winpulse_shell",
    };

    tauri::Context::new(
        config,
        Box::new(WinPulseAssets),
        None,
        None,
        package_info,
        tauri::Pattern::Brownfield,
        runtime_authority,
        None,
    )
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_telemetry,
            get_activation_snapshot,
            list_services_and_startup,
            set_service_startup_mode,
            scan_storage_breakdown,
            get_change_control_snapshot,
            preview_tier1_action,
            apply_tier1_action,
            rollback_last_action
        ])
        .run(build_context())
        .expect("failed to start WinPulse");
}
