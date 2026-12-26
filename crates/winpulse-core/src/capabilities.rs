//! Platform capabilities for service startup inspection and storage analysis.
//!
//! Provider traits keep the UI and change-control layer independent of Win32.
//! The production Windows provider uses the Service Control Manager and bounded,
//! read-only filesystem enumeration. Unsupported platforms fail explicitly.

use serde::{Deserialize, Serialize};
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::{SystemTime, UNIX_EPOCH};

pub type ProviderResult<T> = Result<T, String>;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStartupMode {
    Automatic,
    Manual,
    Disabled,
}

impl ServiceStartupMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Manual => "manual",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "automatic" => Some(Self::Automatic),
            "manual" => Some(Self::Manual),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRecord {
    pub name: String,
    pub display_name: String,
    pub state: String,
    pub startup_mode: Option<ServiceStartupMode>,
    pub is_delayed_auto_start: bool,
    pub is_critical: bool,
    pub can_change_startup: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInventory {
    pub captured_at_unix_ms: u64,
    pub services: Vec<ServiceRecord>,
}

pub trait ServiceControlProvider: Send + Sync {
    fn list_services_and_startup(&self) -> ProviderResult<ServiceInventory>;
    fn get_startup_mode(&self, service_name: &str) -> ProviderResult<ServiceStartupMode>;
    fn set_startup_mode(
        &self,
        service_name: &str,
        startup_mode: ServiceStartupMode,
    ) -> ProviderResult<()>;
}

/// Services that protect boot, logon, RPC, core device discovery, management,
/// networking, or Windows security. Names are matched case-insensitively.
pub fn is_critical_service(service_name: &str) -> bool {
    const PROTECTED: &[&str] = &[
        "appidsvc",
        "bfe",
        "bits",
        "cryptsvc",
        "dcomlaunch",
        "dhcp",
        "dnscache",
        "eventlog",
        "lsm",
        "mpssvc",
        "nlasvc",
        "nsi",
        "plugplay",
        "power",
        "profsvc",
        "rpceptmapper",
        "rpcss",
        "samss",
        "schedule",
        "securityhealthservice",
        "sense",
        "trustedinstaller",
        "wdnisvc",
        "windefend",
        "winmgmt",
        "wscsvc",
    ];

    let normalized = service_name.trim().to_ascii_lowercase();
    PROTECTED.contains(&normalized.as_str())
}

pub fn is_valid_service_name(service_name: &str) -> bool {
    !service_name.is_empty()
        && service_name.len() <= 256
        && service_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

pub fn service_startup_target(service_name: &str) -> String {
    format!("service://{}/startup", service_name.to_ascii_lowercase())
}

pub fn service_name_from_startup_target(target: &str) -> Option<&str> {
    target
        .strip_prefix("service://")
        .and_then(|value| value.strip_suffix("/startup"))
}

pub trait StorageProvider: Send + Sync {
    fn scan_storage_breakdown(&self) -> ProviderResult<StorageBreakdown>;
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageRootUsage {
    pub category: String,
    pub path: String,
    pub bytes: u64,
    pub files_scanned: u64,
    pub directories_scanned: u64,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageBreakdown {
    pub captured_at_unix_ms: u64,
    pub dry_run: bool,
    pub total_bytes: u64,
    pub files_scanned: u64,
    pub directories_scanned: u64,
    pub truncated: bool,
    pub roots: Vec<StorageRootUsage>,
    pub warnings: Vec<String>,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsServiceControlProvider;

#[cfg(windows)]
mod windows_services {
    use super::{
        is_critical_service, is_valid_service_name, ProviderResult, ServiceControlProvider,
        ServiceInventory, ServiceRecord, ServiceStartupMode,
    };
    use std::io;
    use std::mem::size_of;
    use std::ptr;
    use std::slice;
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_INSUFFICIENT_BUFFER};
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfigW, CloseServiceHandle, EnumServicesStatusW, OpenSCManagerW,
        OpenServiceW, QueryServiceConfig2W, QueryServiceConfigW, ENUM_SERVICE_STATUSW,
        QUERY_SERVICE_CONFIGW, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
        SERVICE_DELAYED_AUTO_START_INFO,
        SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_AUTO_START,
        SERVICE_CHANGE_CONFIG, SERVICE_CONTINUE_PENDING, SERVICE_DEMAND_START, SERVICE_DISABLED,
        SERVICE_PAUSED, SERVICE_PAUSE_PENDING, SERVICE_QUERY_CONFIG, SERVICE_RUNNING,
        SERVICE_START_PENDING, SERVICE_STATE_ALL, SERVICE_STOPPED, SERVICE_STOP_PENDING,
        SERVICE_WIN32, SERVICE_NO_CHANGE,
    };

    struct ScHandle(SC_HANDLE);

    impl ScHandle {
        fn new(handle: SC_HANDLE, context: &str) -> ProviderResult<Self> {
            if handle.is_null() {
                Err(format!("{context}: {}", io::Error::last_os_error()))
            } else {
                Ok(Self(handle))
            }
        }

        fn raw(&self) -> SC_HANDLE {
            self.0
        }
    }

    impl Drop for ScHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = CloseServiceHandle(self.0);
                }
            }
        }
    }

    fn open_manager(access: u32) -> ProviderResult<ScHandle> {
        let handle = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), access) };
        ScHandle::new(handle, "could not open the Windows Service Control Manager")
    }

    fn wide_string(value: &str, label: &str) -> ProviderResult<Vec<u16>> {
        if value.contains('\0') {
            return Err(format!("{label} contains an embedded NUL character"));
        }
        Ok(value.encode_utf16().chain(std::iter::once(0)).collect())
    }

    fn read_wide(pointer: *const u16) -> String {
        if pointer.is_null() {
            return String::new();
        }

        let mut length = 0usize;
        unsafe {
            while *pointer.add(length) != 0 && length < 32_768 {
                length += 1;
            }
            String::from_utf16_lossy(slice::from_raw_parts(pointer, length))
        }
    }

    fn open_service(
        manager: &ScHandle,
        service_name: &str,
        access: u32,
    ) -> ProviderResult<ScHandle> {
        if !is_valid_service_name(service_name) {
            return Err("service name contains unsupported characters".to_owned());
        }
        let wide_name = wide_string(service_name, "service name")?;
        let handle = unsafe { OpenServiceW(manager.raw(), wide_name.as_ptr(), access) };
        ScHandle::new(handle, &format!("could not open service {service_name}"))
    }

    fn query_config(service: &ScHandle) -> ProviderResult<QUERY_SERVICE_CONFIGW> {
        let mut required = 0u32;
        let first = unsafe {
            QueryServiceConfigW(service.raw(), ptr::null_mut(), 0, &mut required)
        };
        if first == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
                return Err(format!("could not query service configuration: {error}"));
            }
        }

        if required < size_of::<QUERY_SERVICE_CONFIGW>() as u32 {
            return Err("Windows returned an invalid service configuration buffer size".to_owned());
        }

        let word_count = (required as usize).div_ceil(size_of::<u64>());
        let mut buffer = vec![0u64; word_count];
        let success = unsafe {
            QueryServiceConfigW(
                service.raw(),
                buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
                (buffer.len() * size_of::<u64>()) as u32,
                &mut required,
            )
        };
        if success == 0 {
            return Err(format!(
                "could not read service configuration: {}",
                io::Error::last_os_error()
            ));
        }

        Ok(unsafe { ptr::read(buffer.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()) })
    }

    fn startup_mode_from_native(value: u32) -> ProviderResult<ServiceStartupMode> {
        match value {
            SERVICE_AUTO_START => Ok(ServiceStartupMode::Automatic),
            SERVICE_DEMAND_START => Ok(ServiceStartupMode::Manual),
            SERVICE_DISABLED => Ok(ServiceStartupMode::Disabled),
            other => Err(format!(
                "service uses an unsupported start type ({other}); boot/system drivers are not editable"
            )),
        }
    }

    fn is_delayed_auto_start(service: &ScHandle) -> ProviderResult<bool> {
        let mut delayed = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: 0,
        };
        let mut required = 0u32;
        let success = unsafe {
            QueryServiceConfig2W(
                service.raw(),
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                (&mut delayed as *mut SERVICE_DELAYED_AUTO_START_INFO).cast::<u8>(),
                size_of::<SERVICE_DELAYED_AUTO_START_INFO>() as u32,
                &mut required,
            )
        };
        if success == 0 {
            return Err(format!(
                "could not inspect delayed-start configuration: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(delayed.fDelayedAutostart != 0)
    }

    fn startup_mode_to_native(value: ServiceStartupMode) -> u32 {
        match value {
            ServiceStartupMode::Automatic => SERVICE_AUTO_START,
            ServiceStartupMode::Manual => SERVICE_DEMAND_START,
            ServiceStartupMode::Disabled => SERVICE_DISABLED,
        }
    }

    fn state_label(value: u32) -> String {
        match value {
            SERVICE_STOPPED => "Stopped".to_owned(),
            SERVICE_START_PENDING => "Starting".to_owned(),
            SERVICE_STOP_PENDING => "Stopping".to_owned(),
            SERVICE_RUNNING => "Running".to_owned(),
            SERVICE_CONTINUE_PENDING => "Resuming".to_owned(),
            SERVICE_PAUSE_PENDING => "Pausing".to_owned(),
            SERVICE_PAUSED => "Paused".to_owned(),
            other => format!("Unknown ({other})"),
        }
    }

    fn enumerate_service_rows(manager: &ScHandle) -> ProviderResult<Vec<(String, String, String)>> {
        let mut resume = 0u32;
        let mut rows = Vec::new();
        let mut buffer_size = 64 * 1024usize;

        loop {
            // Resume handles continue enumeration. If one unusually large
            // service record cannot fit, retry once with the required size.
            let word_count = buffer_size.div_ceil(size_of::<u64>());
            let mut buffer = vec![0u64; word_count];
            let mut needed = 0u32;
            let mut returned = 0u32;
            let success = unsafe {
                EnumServicesStatusW(
                    manager.raw(),
                    SERVICE_WIN32,
                    SERVICE_STATE_ALL,
                    buffer.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>(),
                    (buffer.len() * size_of::<u64>()) as u32,
                    &mut needed,
                    &mut returned,
                    &mut resume,
                )
            };

            if returned > 0 {
                let entries = unsafe {
                    slice::from_raw_parts(
                        buffer.as_ptr().cast::<ENUM_SERVICE_STATUSW>(),
                        returned as usize,
                    )
                };
                for entry in entries {
                    rows.push((
                        read_wide(entry.lpServiceName),
                        read_wide(entry.lpDisplayName),
                        state_label(entry.ServiceStatus.dwCurrentState),
                    ));
                }
            }

            if success != 0 {
                break;
            }

            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) {
                if returned == 0 {
                    let required = needed as usize;
                    if required <= buffer_size || required > 16 * 1024 * 1024 {
                        return Err("service enumeration could not make progress within the 16 MiB buffer limit".to_owned());
                    }
                    buffer_size = required;
                }
                continue;
            }
            return Err(format!("could not enumerate Windows services: {error}"));
        }

        Ok(rows)
    }

    impl ServiceControlProvider for super::WindowsServiceControlProvider {
        fn list_services_and_startup(&self) -> ProviderResult<ServiceInventory> {
            let manager = open_manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
            let rows = enumerate_service_rows(&manager)?;
            let mut services = Vec::with_capacity(rows.len());

            for (name, display_name, state) in rows {
                if name.is_empty() {
                    continue;
                }
                let critical = is_critical_service(&name);
                let startup_config = open_service(&manager, &name, SERVICE_QUERY_CONFIG)
                    .and_then(|service| {
                        let config = query_config(&service)?;
                        match startup_mode_from_native(config.dwStartType) {
                            Ok(ServiceStartupMode::Automatic) => {
                                match is_delayed_auto_start(&service) {
                                    Ok(true) => Ok((None, true)),
                                    Ok(false) => Ok((Some(ServiceStartupMode::Automatic), false)),
                                    Err(_) => Ok((None, false)),
                                }
                            }
                            Ok(mode) => Ok((Some(mode), false)),
                            Err(_) => Ok((None, false)),
                        }
                    })
                    .unwrap_or((None, false));
                let (startup_mode, is_delayed_auto_start) = startup_config;

                services.push(ServiceRecord {
                    name,
                    display_name,
                    state,
                    can_change_startup: startup_mode.is_some() && !critical,
                    startup_mode,
                    is_delayed_auto_start,
                    is_critical: critical,
                });
            }

            services.sort_by(|left, right| {
                left.display_name
                    .to_ascii_lowercase()
                    .cmp(&right.display_name.to_ascii_lowercase())
            });

            Ok(ServiceInventory {
                captured_at_unix_ms: unix_time_ms(),
                services,
            })
        }

        fn get_startup_mode(&self, service_name: &str) -> ProviderResult<ServiceStartupMode> {
            let manager = open_manager(SC_MANAGER_CONNECT)?;
            let service = open_service(&manager, service_name, SERVICE_QUERY_CONFIG)?;
            let config = query_config(&service)?;
            if config.dwServiceType & SERVICE_WIN32 == 0 {
                return Err("driver services are not exposed to the startup-mode editor".to_owned());
            }
            let mode = startup_mode_from_native(config.dwStartType)?;
            if mode == ServiceStartupMode::Automatic && is_delayed_auto_start(&service)? {
                return Err(
                    "automatic delayed-start services are read-only until exact delayed-start rollback is supported"
                        .to_owned(),
                );
            }
            Ok(mode)
        }

        fn set_startup_mode(
            &self,
            service_name: &str,
            startup_mode: ServiceStartupMode,
        ) -> ProviderResult<()> {
            if is_critical_service(service_name) {
                return Err(format!("service {service_name} is protected"));
            }

            let manager = open_manager(SC_MANAGER_CONNECT)?;
            let service = open_service(
                &manager,
                service_name,
                SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG,
            )?;
            let config = query_config(&service)?;
            if config.dwServiceType & SERVICE_WIN32 == 0 {
                return Err("driver services cannot be changed".to_owned());
            }
            if config.dwStartType == SERVICE_AUTO_START && is_delayed_auto_start(&service)? {
                return Err(
                    "automatic delayed-start services are read-only to preserve their original startup configuration"
                        .to_owned(),
                );
            }

            let success = unsafe {
                ChangeServiceConfigW(
                    service.raw(),
                    SERVICE_NO_CHANGE,
                    startup_mode_to_native(startup_mode),
                    SERVICE_NO_CHANGE,
                    ptr::null(),
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                )
            };
            if success == 0 {
                return Err(format!(
                    "Windows refused the startup-mode change for {service_name}: {}",
                    io::Error::last_os_error()
                ));
            }
            Ok(())
        }
    }

    fn unix_time_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or_default()
    }
}

#[cfg(windows)]
pub use windows_services::WindowsServiceControlProvider as PlatformServiceControlProvider;

#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, Default)]
pub struct UnsupportedServiceControlProvider;

#[cfg(not(windows))]
impl ServiceControlProvider for UnsupportedServiceControlProvider {
    fn list_services_and_startup(&self) -> ProviderResult<ServiceInventory> {
        Err("Windows Service Control Manager inspection is available only on Windows".to_owned())
    }

    fn get_startup_mode(&self, _service_name: &str) -> ProviderResult<ServiceStartupMode> {
        Err("Windows Service Control Manager inspection is available only on Windows".to_owned())
    }

    fn set_startup_mode(
        &self,
        _service_name: &str,
        _startup_mode: ServiceStartupMode,
    ) -> ProviderResult<()> {
        Err("Windows service startup changes are available only on Windows".to_owned())
    }
}

#[cfg(not(windows))]
pub type PlatformServiceControlProvider = UnsupportedServiceControlProvider;

#[cfg(any(windows, test))]
const MAX_STORAGE_SCAN_ENTRIES: u64 = 50_000;
#[cfg(any(windows, test))]
const MAX_STORAGE_SCAN_DEPTH: usize = 8;

#[cfg(any(windows, test))]
#[derive(Default)]
struct DirectoryScanAccumulator {
    bytes: u64,
    files: u64,
    directories: u64,
    entries: u64,
    truncated: bool,
    warnings: Vec<String>,
}

#[cfg(any(windows, test))]
fn is_link_or_reparse(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        return metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }

    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(any(windows, test))]
fn scan_directory_tree(root: &Path) -> StorageRootUsage {
    let mut result = DirectoryScanAccumulator::default();
    let root_metadata = match std::fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) => {
            result.warnings.push(format!("Could not inspect root {}: {error}", root.display()));
            return StorageRootUsage {
                category: String::new(),
                path: root.display().to_string(),
                bytes: 0,
                files_scanned: 0,
                directories_scanned: 0,
                truncated: false,
                warnings: result.warnings,
            };
        }
    };
    if is_link_or_reparse(&root_metadata) || !root_metadata.is_dir() {
        result.warnings.push(format!(
            "Skipped redirected or non-directory scan root: {}",
            root.display()
        ));
        return StorageRootUsage {
            category: String::new(),
            path: root.display().to_string(),
            bytes: 0,
            files_scanned: 0,
            directories_scanned: 0,
            truncated: false,
            warnings: result.warnings,
        };
    }
    let mut pending = vec![(root.to_path_buf(), 0usize)];

    while let Some((directory, depth)) = pending.pop() {
        if depth >= MAX_STORAGE_SCAN_DEPTH {
            result.truncated = true;
            result.warnings.push(format!(
                "Depth limit reached below {}",
                directory.display()
            ));
            continue;
        }

        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                result.warnings.push(format!(
                    "Could not enumerate {}: {error}",
                    directory.display()
                ));
                continue;
            }
        };

        for entry in entries {
            result.entries = result.entries.saturating_add(1);
            if result.entries > MAX_STORAGE_SCAN_ENTRIES {
                result.truncated = true;
                result.warnings.push(format!(
                    "Entry limit ({MAX_STORAGE_SCAN_ENTRIES}) reached; remaining files were not scanned"
                ));
                pending.clear();
                break;
            }

            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    result.warnings.push(format!(
                        "Could not read an entry in {}: {error}",
                        directory.display()
                    ));
                    continue;
                }
            };

            let path = entry.path();
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    result.warnings.push(format!("Could not inspect {}: {error}", path.display()));
                    continue;
                }
            };

            if is_link_or_reparse(&metadata) {
                continue;
            }

            if metadata.is_dir() {
                result.directories = result.directories.saturating_add(1);
                pending.push((path, depth + 1));
            } else if metadata.is_file() {
                result.files = result.files.saturating_add(1);
                result.bytes = result.bytes.saturating_add(metadata.len());
            }
        }
    }

    StorageRootUsage {
        category: String::new(),
        path: root.display().to_string(),
        bytes: result.bytes,
        files_scanned: result.files,
        directories_scanned: result.directories,
        truncated: result.truncated,
        warnings: result.warnings,
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsStorageProvider;

#[cfg(windows)]
impl StorageProvider for WindowsStorageProvider {
    fn scan_storage_breakdown(&self) -> ProviderResult<StorageBreakdown> {
        let mut targets: Vec<(String, PathBuf)> = Vec::new();
        if let Some(temp) = std::env::var_os("TEMP").or_else(|| std::env::var_os("TMP")) {
            targets.push(("User temporary files".to_owned(), PathBuf::from(temp)));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let local = PathBuf::from(local_app_data);
            targets.push((
                "Windows internet cache".to_owned(),
                local.join("Microsoft").join("Windows").join("INetCache"),
            ));
            targets.push((
                "Windows web cache".to_owned(),
                local.join("Microsoft").join("Windows").join("WebCache"),
            ));
            targets.push((
                "Direct3D shader cache".to_owned(),
                local.join("D3DSCache"),
            ));
            targets.push((
                "User application temporary files".to_owned(),
                local.join("Temp"),
            ));
            targets.push((
                "User crash dumps".to_owned(),
                local.join("CrashDumps"),
            ));
        }
        if let Some(windows_directory) = std::env::var_os("WINDIR") {
            targets.push((
                "Windows temporary files".to_owned(),
                PathBuf::from(windows_directory).join("Temp"),
            ));
        }
        if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
            targets.push((
                "Delivery Optimization cache".to_owned(),
                PathBuf::from(program_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("DeliveryOptimization")
                    .join("Cache"),
            ));
        }

        let mut seen = Vec::<String>::new();
        let mut result = StorageBreakdown {
            captured_at_unix_ms: unix_time_ms(),
            dry_run: true,
            ..StorageBreakdown::default()
        };

        for (category, path) in targets {
            if !path.is_dir() {
                continue;
            }
            let identity = path
                .canonicalize()
                .unwrap_or_else(|_| path.clone())
                .to_string_lossy()
                .to_ascii_lowercase();
            if seen.iter().any(|existing| existing == &identity) {
                continue;
            }
            seen.push(identity);

            let mut usage = scan_directory_tree(&path);
            usage.category = category;
            result.total_bytes = result.total_bytes.saturating_add(usage.bytes);
            result.files_scanned = result.files_scanned.saturating_add(usage.files_scanned);
            result.directories_scanned = result
                .directories_scanned
                .saturating_add(usage.directories_scanned);
            result.truncated |= usage.truncated;
            result.warnings.extend(usage.warnings.iter().cloned());
            result.roots.push(usage);
        }

        if result.roots.is_empty() {
            result
                .warnings
                .push("No known temporary or cache directories were available to scan".to_owned());
        }

        Ok(result)
    }
}

#[cfg(windows)]
pub use WindowsStorageProvider as PlatformStorageProvider;

#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, Default)]
pub struct UnsupportedStorageProvider;

#[cfg(not(windows))]
impl StorageProvider for UnsupportedStorageProvider {
    fn scan_storage_breakdown(&self) -> ProviderResult<StorageBreakdown> {
        Err("Windows temporary-directory and cache analysis is available only on Windows".to_owned())
    }
}

#[cfg(not(windows))]
pub type PlatformStorageProvider = UnsupportedStorageProvider;

#[cfg(windows)]
fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{
        is_critical_service, is_valid_service_name, scan_directory_tree, ServiceStartupMode,
    };
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn service_startup_modes_have_stable_wire_values() {
        assert_eq!(ServiceStartupMode::Automatic.as_str(), "automatic");
        assert_eq!(ServiceStartupMode::parse("manual"), Some(ServiceStartupMode::Manual));
        assert_eq!(ServiceStartupMode::parse("disabled"), Some(ServiceStartupMode::Disabled));
        assert_eq!(ServiceStartupMode::parse("boot"), None);
    }

    #[test]
    fn critical_services_and_invalid_names_are_rejected() {
        assert!(is_critical_service("WinDefend"));
        assert!(is_critical_service("RPCSS"));
        assert!(!is_critical_service("WSearch"));
        assert!(is_valid_service_name("WSearch"));
        assert!(is_valid_service_name("OneSyncSvc_123"));
        assert!(!is_valid_service_name("../WinDefend"));
        assert!(!is_valid_service_name("Name With Spaces"));
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_platform_providers_fail_explicitly() {
        use super::{
            PlatformServiceControlProvider, PlatformStorageProvider, ServiceControlProvider,
            StorageProvider,
        };
        assert!(PlatformServiceControlProvider::default()
            .list_services_and_startup()
            .expect_err("SCM is Windows-only")
            .contains("only on Windows"));
        assert!(PlatformStorageProvider::default()
            .scan_storage_breakdown()
            .expect_err("Windows cache locations are Windows-only")
            .contains("only on Windows"));
    }

    #[test]
    fn directory_scan_reports_real_file_bytes_without_following_links() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "winpulse-storage-scan-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("nested")).expect("create storage fixture");
        fs::write(root.join("one.bin"), [0u8; 17]).expect("write first file");
        fs::write(root.join("nested").join("two.bin"), [0u8; 31]).expect("write second file");

        let result = scan_directory_tree(&root);
        assert_eq!(result.bytes, 48);
        assert_eq!(result.files_scanned, 2);
        assert_eq!(result.directories_scanned, 1);
        fs::remove_dir_all(root).expect("remove storage fixture");
    }
}
