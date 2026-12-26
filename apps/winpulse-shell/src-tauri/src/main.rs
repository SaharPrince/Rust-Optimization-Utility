use std::borrow::Cow;

use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::Manager;
use tauri::utils::acl::{
    resolved::{Resolved, ResolvedCommand},
    ExecutionContext,
};
use winpulse_core::{
    change_control::{
        read_recent_audit_entries, AuditEvent, ChangeDiff, ChangePlan,
    },
    collect_shell_activation_snapshot,
    telemetry::{collect_telemetry, TelemetrySnapshot},
    ShellActivationSnapshot,
};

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

    // Register only read-only telemetry, activation and change-preview commands
    // for the local main window. No shell, process or registry-write API is added.
    let mut resolved = Resolved::default();
    for command in [
        "get_telemetry",
        "get_activation_snapshot",
        "get_change_control_snapshot",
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
            get_change_control_snapshot
        ])
        .run(build_context())
        .expect("failed to start WinPulse");
}
