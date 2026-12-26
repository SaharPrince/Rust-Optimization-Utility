use std::borrow::Cow;

use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::utils::acl::{
    resolved::{Resolved, ResolvedCommand},
    ExecutionContext,
};
use winpulse_core::{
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

    // Register only the two read-only application commands for the local
    // main window. No shell, filesystem, process or registry-write API is added.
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
            get_activation_snapshot
        ])
        .run(build_context())
        .expect("failed to start WinPulse");
}
