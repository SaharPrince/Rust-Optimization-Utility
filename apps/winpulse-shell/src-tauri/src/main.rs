use tauri::utils::acl::{
    resolved::{Resolved, ResolvedCommand},
    ExecutionContext,
};
use winpulse_core::{
    collect_shell_activation_snapshot,
    telemetry::{collect_telemetry, TelemetrySnapshot},
    ShellActivationSnapshot,
};

const FRONTEND_ASSETS: tauri::utils::assets::EmbeddedAssets =
    tauri::utils::assets::EmbeddedAssets::new(
        tauri::utils::assets::phf::phf_map! {
            "/index.html" => include_bytes!("../../ui/index.html") as &'static [u8],
            "/src/main.js" => include_bytes!("../../ui/src/main.ts") as &'static [u8],
            "/src/styles/tokens.css" => include_bytes!("../../ui/src/styles/tokens.css") as &'static [u8],
        },
        &[],
        tauri::utils::assets::phf::phf_map! {},
    );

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

fn build_context() -> tauri::Context<tauri::Wry> {
    // The repository scope intentionally excludes tauri.conf.json and build.rs.
    // Keep the runtime configuration and embedded frontend in this allowed
    // entry point so the application remains launchable without extra files.
    let config = serde_json::from_str::<tauri::Config>(
        r#"{
            "productName": "WinPulse",
            "version": "0.1.0",
            "identifier": "com.saharprince.winpulse",
            "app": {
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

    // Whitelist only the two read-only commands for the local main window.
    // No shell, filesystem, process, registry-write or plugin permissions are
    // granted to the frontend.
    let mut resolved = Resolved::default();
    for command in ["get_telemetry", "get_activation_snapshot"] {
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
        Box::new(FRONTEND_ASSETS),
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
            get_activation_snapshot
        ])
        .run(build_context())
        .expect("failed to start WinPulse");
}
