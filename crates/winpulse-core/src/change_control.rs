//! Guarded change planning, Stock rollback enforcement and JSONL audit logging.
//!
//! This module is the supported core path for future mutating operations. It
//! validates a dry-run plan before invoking any mutation callback, requires a
//! matching Stock rollback snapshot, and restores completed changes in reverse
//! order if a later step fails. Each mutation callback must be atomic: Err
//! means that the individual change was not applied.

use crate::{
    capabilities::{
        is_critical_service, is_valid_service_name, service_name_from_startup_target,
        service_startup_target, ServiceControlProvider, ServiceStartupMode,
    },
    is_tier3_blocked, InstallProfile, RiskTier, ShellActivationSnapshot, SystemSnapshot,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// One requested state transition. None represents an absent value.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedChange {
    pub target: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub rationale: String,
}

/// The pre-change state that must be captured before a mutation is eligible.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackEntry {
    pub target: String,
    pub value: Option<String>,
}

/// A rollback snapshot captured while the Stock profile is active.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StockRollbackSnapshot {
    pub profile: InstallProfile,
    pub captured_at_unix_ms: u64,
    pub entries: Vec<RollbackEntry>,
}

/// A proposed group of state changes and its complete rollback data.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePlan {
    pub id: String,
    pub profile: InstallProfile,
    pub created_at_unix_ms: u64,
    pub changes: Vec<PlannedChange>,
    pub rollback: StockRollbackSnapshot,
}

/// The operation represented by one dry-run diff entry.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffOperation {
    Create,
    Update,
    Delete,
    Unchanged,
}

/// One before/after row in the generated dry-run diff.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffEntry {
    pub target: String,
    pub operation: DiffOperation,
    pub before: Option<String>,
    pub after: Option<String>,
    pub rationale: String,
}

/// A validated, serializable dry-run diff. It never mutates system state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeDiff {
    pub plan_id: String,
    pub profile: InstallProfile,
    pub generated_at_unix_ms: u64,
    pub entries: Vec<DiffEntry>,
}

/// JSONL audit event kinds written by the guarded executor.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditEventKind {
    DryRunReady,
    MutationStarted,
    ChangeApplied,
    MutationFailed,
    RollbackStarted,
    RollbackApplied,
    RollbackFailed,
    Completed,
}

/// A single append-only audit record. Each record is one JSON object per line.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEvent {
    pub schema_version: u32,
    pub timestamp_unix_ms: u64,
    pub plan_id: String,
    pub profile: InstallProfile,
    pub kind: AuditEventKind,
    pub diff: Option<ChangeDiff>,
    pub change: Option<PlannedChange>,
    pub rollback_entry: Option<RollbackEntry>,
    pub message: Option<String>,
}

/// Successful guarded execution. Failed executions return an error after
/// attempting to restore all previously completed changes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionReport {
    pub plan_id: String,
    pub diff: ChangeDiff,
    pub applied_targets: Vec<String>,
}

/// Coherent, pre-mutation state required by the Tier 1 adapter. The system
/// snapshot contract, read-only shell activation snapshot and exact rollback
/// values must all predate the requested operation and use the Stock profile.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tier1PreApplySnapshot {
    pub system: SystemSnapshot,
    pub shell_activation: ShellActivationSnapshot,
    pub rollback: StockRollbackSnapshot,
}

/// Coherent Stock and shell snapshots plus the exact original service start mode.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServicePreApplySnapshot {
    pub system: SystemSnapshot,
    pub shell_activation: ShellActivationSnapshot,
    pub rollback: StockRollbackSnapshot,
}

/// The one Tier 1 operation currently supported by the core adapter.
pub const TIER1_SHOW_FILE_EXTENSIONS_RISK: RiskTier = RiskTier::Tier1Safe;
pub const TIER1_SHOW_FILE_EXTENSIONS_TARGET: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\HideFileExt";
#[cfg(target_os = "windows")]
const TIER1_EXPLORER_ADVANCED_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

/// Errors raised before, during, or while recovering a guarded change plan.
#[derive(Debug)]
pub enum ChangeControlError {
    EmptyPlan,
    MissingPreApplySnapshot,
    UnsupportedSnapshotSchema { version: u32 },
    PreApplySnapshotNotPrior,
    UnsupportedPlatform,
    InvalidTier1SnapshotValue { value: String },
    UnsupportedProfile { profile: InstallProfile },
    RollbackSnapshotNotPrior,
    Tier3Blocked { target: String },
    DuplicateTarget { target: String },
    DuplicateRollbackTarget { target: String },
    MissingRollbackEntry { target: String },
    RollbackValueMismatch { target: String },
    AuditLog(io::Error),
    Execution {
        cause: String,
        rollback_failures: Vec<String>,
    },
}

impl From<io::Error> for ChangeControlError {
    fn from(error: io::Error) -> Self {
        Self::AuditLog(error)
    }
}

impl std::fmt::Display for ChangeControlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPlan => write!(formatter, "change plan contains no entries"),
            Self::MissingPreApplySnapshot => write!(formatter, "Tier 1 mutation requires a complete pre-apply snapshot"),
            Self::UnsupportedSnapshotSchema { version } => write!(formatter, "unsupported pre-apply snapshot schema version: {version}"),
            Self::PreApplySnapshotNotPrior => write!(formatter, "system, shell activation and rollback snapshots must predate the change plan"),
            Self::UnsupportedPlatform => write!(formatter, "the Tier 1 Explorer preference adapter is available only on Windows"),
            Self::InvalidTier1SnapshotValue { value } => write!(formatter, "pre-apply HideFileExt value is not a supported REG_DWORD: {value}"),
            Self::UnsupportedProfile { profile } => {
                write!(formatter, "mutations require the Stock profile, got {profile:?}")
            }
            Self::RollbackSnapshotNotPrior => {
                write!(formatter, "Stock rollback snapshot must predate the change plan")
            }
            Self::Tier3Blocked { target } => {
                write!(formatter, "Tier 3 protected target is blocked: {target}")
            }
            Self::DuplicateTarget { target } => {
                write!(formatter, "change plan contains a duplicate target: {target}")
            }
            Self::DuplicateRollbackTarget { target } => {
                write!(formatter, "rollback snapshot contains a duplicate target: {target}")
            }
            Self::MissingRollbackEntry { target } => {
                write!(formatter, "Stock rollback snapshot is missing target: {target}")
            }
            Self::RollbackValueMismatch { target } => {
                write!(formatter, "rollback value does not match the planned before-state: {target}")
            }
            Self::AuditLog(error) => write!(formatter, "JSONL audit log error: {error}"),
            Self::Execution { cause, rollback_failures } => {
                write!(formatter, "{cause}")?;
                if !rollback_failures.is_empty() {
                    write!(formatter, "; rollback failures: {}", rollback_failures.join("; "))?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ChangeControlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AuditLog(error) => Some(error),
            _ => None,
        }
    }
}

/// Append-only JSON Lines file. flush also calls sync_data so each completed
/// audit record is handed to the filesystem before the next mutation starts.
pub struct JsonlAuditLog {
    file: File,
}

impl JsonlAuditLog {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self { file })
    }
}

impl Write for JsonlAuditLog {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.file.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()?;
        self.file.sync_data()
    }
}

/// Serialize one audit record as JSON followed by a newline, then flush it.
pub fn append_jsonl_event<W: Write>(writer: &mut W, event: &AuditEvent) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, event).map_err(io::Error::other)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Maximum amount of the audit log read by the recent-entry query.
pub const MAX_AUDIT_READ_BYTES: u64 = 1024 * 1024;
/// Maximum number of recent audit events returned to callers.
pub const MAX_RECENT_AUDIT_ENTRIES: usize = 100;

/// Read the newest JSONL audit events without loading an unbounded log file.
///
/// The reader examines at most the final 1 MiB and returns at most 100 events.
/// When that byte window starts in the middle of a record, the partial first
/// line is discarded. Invalid complete records in the inspected window are
/// reported as InvalidData rather than silently hidden.
pub fn read_recent_audit_entries(
    path: impl AsRef<Path>,
    limit: usize,
) -> io::Result<Vec<AuditEvent>> {
    let limit = limit.min(MAX_RECENT_AUDIT_ENTRIES);
    if limit == 0 {
        return Ok(Vec::new());
    }

    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        return Ok(Vec::new());
    }

    let start = file_len.saturating_sub(MAX_AUDIT_READ_BYTES);
    file.seek(SeekFrom::Start(start))?;

    let mut bytes = Vec::with_capacity((file_len - start) as usize);
    file.take(MAX_AUDIT_READ_BYTES).read_to_end(&mut bytes)?;
    if !bytes.ends_with(b"\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "audit JSONL journal has an unterminated trailing record",
        ));
    }
    let contents = String::from_utf8_lossy(&bytes);

    let mut lines = contents.lines();
    if start > 0 {
        // The leading bytes may be a partial JSON object from the truncated
        // beginning of the read window. Skip it instead of parsing bad data.
        let _ = lines.next();
    }

    let mut recent = VecDeque::with_capacity(limit);
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let event = serde_json::from_str::<AuditEvent>(line).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid JSONL audit record: {error}"),
            )
        })?;

        if recent.len() == limit {
            recent.pop_front();
        }
        recent.push_back(event);
    }

    Ok(recent.into_iter().collect())
}

/// Adapter for the one supported Tier 1 reversible user preference.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tier1ActionAdapter;

fn validate_tier1_pre_apply_snapshot(
    snapshot: &Tier1PreApplySnapshot,
    created_at_unix_ms: u64,
) -> Result<(), ChangeControlError> {
    if snapshot.system.profile != InstallProfile::Stock {
        return Err(ChangeControlError::UnsupportedProfile {
            profile: snapshot.system.profile,
        });
    }
    if snapshot.rollback.profile != InstallProfile::Stock {
        return Err(ChangeControlError::UnsupportedProfile {
            profile: snapshot.rollback.profile,
        });
    }
    if snapshot.system.contract.schema_version != 1 {
        return Err(ChangeControlError::UnsupportedSnapshotSchema {
            version: snapshot.system.contract.schema_version,
        });
    }
    if !snapshot.shell_activation.is_windows {
        return Err(ChangeControlError::UnsupportedPlatform);
    }

    let captured_at = [
        snapshot.system.contract.captured_at_unix_ms,
        snapshot.shell_activation.captured_at_unix_ms,
        snapshot.rollback.captured_at_unix_ms,
    ];
    if created_at_unix_ms == 0
        || captured_at.iter().any(|timestamp| *timestamp == 0 || *timestamp >= created_at_unix_ms)
    {
        return Err(ChangeControlError::PreApplySnapshotNotPrior);
    }
    Ok(())
}

impl Tier1ActionAdapter {
    /// Build a plan using only the exact value recorded in the supplied snapshot.
    pub fn build_show_file_extensions_plan(
        pre_apply: Option<&Tier1PreApplySnapshot>,
        created_at_unix_ms: u64,
    ) -> Result<ChangePlan, ChangeControlError> {
        let snapshot = pre_apply.ok_or(ChangeControlError::MissingPreApplySnapshot)?;
        validate_tier1_pre_apply_snapshot(snapshot, created_at_unix_ms)?;

        let target = TIER1_SHOW_FILE_EXTENSIONS_TARGET;
        if is_tier3_blocked(target) {
            return Err(ChangeControlError::Tier3Blocked { target: target.to_owned() });
        }
        let before = find_rollback_entry(&snapshot.rollback, target)
            .ok_or_else(|| ChangeControlError::MissingRollbackEntry { target: target.to_owned() })?
            .value
            .clone();
        validate_hide_file_extensions_value(before.as_deref())?;

        Ok(ChangePlan {
            id: format!("tier1-show-file-extensions-{created_at_unix_ms}"),
            profile: InstallProfile::Stock,
            created_at_unix_ms,
            changes: vec![PlannedChange {
                target: target.to_owned(),
                before,
                after: Some("0".to_owned()),
                rationale: "Show known file extensions for the current Windows user".to_owned(),
            }],
            rollback: snapshot.rollback.clone(),
        })
    }

    /// Apply the fixed HKCU preference using the guarded JSONL executor.
    /// Missing snapshots, invalid contracts and blocked targets fail before
    /// the first registry write; completed operations are restored in reverse.
    pub fn execute_show_file_extensions<W: Write>(
        pre_apply: Option<&Tier1PreApplySnapshot>,
        created_at_unix_ms: u64,
        audit: &mut W,
    ) -> Result<ExecutionReport, ChangeControlError> {
        let plan = Self::build_show_file_extensions_plan(pre_apply, created_at_unix_ms)?;
        execute_with_rollback(
            &plan,
            audit,
            apply_show_file_extensions,
            rollback_show_file_extensions,
        )
    }

    /// Build a rollback plan only from a completed action's audit-recorded
    /// pre-apply value and a fresh snapshot of the current value. Both values
    /// are restricted to the fixed HideFileExt REG_DWORD adapter.
    pub fn build_rollback_show_file_extensions_plan(
        pre_apply: Option<&Tier1PreApplySnapshot>,
        original_plan_id: &str,
        original_change: &PlannedChange,
        original_rollback: &RollbackEntry,
        created_at_unix_ms: u64,
    ) -> Result<ChangePlan, ChangeControlError> {
        let snapshot = pre_apply.ok_or(ChangeControlError::MissingPreApplySnapshot)?;
        validate_tier1_pre_apply_snapshot(snapshot, created_at_unix_ms)?;

        let target = TIER1_SHOW_FILE_EXTENSIONS_TARGET;
        if !original_plan_id.starts_with("tier1-show-file-extensions-")
            || normalize_target(&original_change.target) != normalize_target(target)
            || normalize_target(&original_rollback.target) != normalize_target(target)
        {
            return Err(ChangeControlError::Tier3Blocked { target: original_change.target.clone() });
        }
        if original_change.before != original_rollback.value {
            return Err(ChangeControlError::RollbackValueMismatch { target: target.to_owned() });
        }
        validate_hide_file_extensions_value(original_change.before.as_deref())?;
        validate_hide_file_extensions_value(original_change.after.as_deref())?;
        validate_hide_file_extensions_value(original_rollback.value.as_deref())?;

        let current = find_rollback_entry(&snapshot.rollback, target)
            .ok_or_else(|| ChangeControlError::MissingRollbackEntry { target: target.to_owned() })?
            .value
            .clone();
        if current != original_change.after {
            return Err(ChangeControlError::RollbackValueMismatch { target: target.to_owned() });
        }

        Ok(ChangePlan {
            id: format!("tier1-rollback-of-{original_plan_id}"),
            profile: InstallProfile::Stock,
            created_at_unix_ms,
            changes: vec![PlannedChange {
                target: target.to_owned(),
                before: current,
                after: original_rollback.value.clone(),
                rationale: format!("Restore the captured pre-apply value from {original_plan_id}"),
            }],
            rollback: snapshot.rollback.clone(),
        })
    }

    /// Restore the exact value recorded by the original completed action.
    /// The current value is re-snapshotted and compared before any registry
    /// write, and this rollback itself is protected by the same executor.
    pub fn execute_rollback_show_file_extensions<W: Write>(
        pre_apply: Option<&Tier1PreApplySnapshot>,
        original_plan_id: &str,
        original_change: &PlannedChange,
        original_rollback: &RollbackEntry,
        created_at_unix_ms: u64,
        audit: &mut W,
    ) -> Result<ExecutionReport, ChangeControlError> {
        let plan = Self::build_rollback_show_file_extensions_plan(
            pre_apply,
            original_plan_id,
            original_change,
            original_rollback,
            created_at_unix_ms,
        )?;
        execute_with_rollback(
            &plan,
            audit,
            apply_show_file_extensions,
            rollback_show_file_extensions,
        )
    }
}

/// Guarded adapter for changing only a Win32 service's startup configuration.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServiceStartupAdapter;

impl ServiceStartupAdapter {
    /// Capture the provider state into a Stock rollback plan, then execute
    /// through the same audited transaction engine used by Tier 1 changes.
    pub fn execute_set_startup_mode<P, W>(
        provider: &P,
        pre_apply: Option<&ServicePreApplySnapshot>,
        service_name: &str,
        requested_mode: ServiceStartupMode,
        created_at_unix_ms: u64,
        audit: &mut W,
    ) -> Result<ExecutionReport, ChangeControlError>
    where
        P: ServiceControlProvider + ?Sized,
        W: Write,
    {
        if !is_valid_service_name(service_name) {
            return Err(ChangeControlError::Tier3Blocked {
                target: service_startup_target(service_name),
            });
        }
        if is_critical_service(service_name) {
            return Err(ChangeControlError::Tier3Blocked {
                target: service_startup_target(service_name),
            });
        }

        let snapshot = pre_apply.ok_or(ChangeControlError::MissingPreApplySnapshot)?;
        if snapshot.system.profile != InstallProfile::Stock
            || snapshot.rollback.profile != InstallProfile::Stock
        {
            return Err(ChangeControlError::UnsupportedProfile {
                profile: snapshot.system.profile,
            });
        }
        if snapshot.system.contract.schema_version != 1 {
            return Err(ChangeControlError::UnsupportedSnapshotSchema {
                version: snapshot.system.contract.schema_version,
            });
        }
        if !snapshot.shell_activation.is_windows {
            return Err(ChangeControlError::UnsupportedPlatform);
        }

        let timestamps = [
            snapshot.system.contract.captured_at_unix_ms,
            snapshot.shell_activation.captured_at_unix_ms,
            snapshot.rollback.captured_at_unix_ms,
        ];
        if created_at_unix_ms == 0
            || timestamps.iter().any(|value| *value == 0 || *value >= created_at_unix_ms)
        {
            return Err(ChangeControlError::PreApplySnapshotNotPrior);
        }
        if snapshot.rollback.captured_at_unix_ms > created_at_unix_ms {
            return Err(ChangeControlError::RollbackSnapshotNotPrior);
        }

        let target = service_startup_target(service_name);
        if is_tier3_blocked(&target) {
            return Err(ChangeControlError::Tier3Blocked { target });
        }
        let before_mode = provider
            .get_startup_mode(service_name)
            .map_err(|error| ChangeControlError::Execution {
                cause: format!("could not capture service startup mode: {error}"),
                rollback_failures: Vec::new(),
            })?;
        let before = Some(before_mode.as_str().to_owned());
        let rollback_entry = snapshot
            .rollback
            .entries
            .iter()
            .find(|entry| entry.target.eq_ignore_ascii_case(&target))
            .ok_or_else(|| ChangeControlError::MissingRollbackEntry {
                target: target.clone(),
            })?;
        if rollback_entry.value != before {
            return Err(ChangeControlError::RollbackValueMismatch {
                target: target.clone(),
            });
        }

        let plan = ChangePlan {
            id: format!("service-startup-{}-{created_at_unix_ms}", service_name.to_ascii_lowercase()),
            profile: InstallProfile::Stock,
            created_at_unix_ms,
            changes: vec![PlannedChange {
                target: target.clone(),
                before: before.clone(),
                after: Some(requested_mode.as_str().to_owned()),
                rationale: format!("Change {service_name} startup configuration only"),
            }],
            rollback: snapshot.rollback.clone(),
        };

        execute_with_rollback(
            &plan,
            audit,
            |change| {
                let Some(name) = service_name_from_startup_target(&change.target) else {
                    return Err("invalid service startup change target".to_owned());
                };
                if is_critical_service(name) || !is_valid_service_name(name) {
                    return Err(format!("service {name} is protected"));
                }
                let current = provider.get_startup_mode(name)?;
                if Some(current.as_str().to_owned()) != change.before {
                    return Err(format!(
                        "service {name} startup mode changed after snapshot; refresh the inventory"
                    ));
                }
                let next = change
                    .after
                    .as_deref()
                    .and_then(ServiceStartupMode::parse)
                    .ok_or_else(|| "requested service startup mode is invalid".to_owned())?;
                provider.set_startup_mode(name, next)
            },
            |entry| {
                let Some(name) = service_name_from_startup_target(&entry.target) else {
                    return Err("invalid service rollback target".to_owned());
                };
                let expected_applied = requested_mode;
                let current = provider.get_startup_mode(name)?;
                if current != expected_applied {
                    return Err(format!(
                        "service {name} startup mode changed after apply; refusing to overwrite the newer value"
                    ));
                }
                let original = entry
                    .value
                    .as_deref()
                    .and_then(ServiceStartupMode::parse)
                    .ok_or_else(|| "saved service startup mode is invalid".to_owned())?;
                provider.set_startup_mode(name, original)
            },
        )
    }
}

fn apply_show_file_extensions(change: &PlannedChange) -> Result<(), String> {
    apply_show_file_extensions_with(
        change,
        read_hide_file_extensions_value,
        set_hide_file_extensions,
    )
}

fn apply_show_file_extensions_with<ReadCurrent, WriteValue>(
    change: &PlannedChange,
    mut read_current: ReadCurrent,
    mut write_value: WriteValue,
) -> Result<(), String>
where
    ReadCurrent: FnMut() -> Result<Option<String>, String>,
    WriteValue: FnMut(Option<&str>) -> Result<(), String>,
{
    if normalize_target(&change.target) != normalize_target(TIER1_SHOW_FILE_EXTENSIONS_TARGET) {
        return Err(format!("unsupported Tier 1 Explorer change: {}", change.target));
    }
    validate_hide_file_extensions_value(change.after.as_deref())
        .map_err(|error| error.to_string())?;

    let current = read_current()?;
    if current != change.before {
        return Err("HideFileExt changed after the pre-apply snapshot; refresh the preview".to_owned());
    }
    write_value(change.after.as_deref())
}

fn validate_hide_file_extensions_value(value: Option<&str>) -> Result<(), ChangeControlError> {
    match value {
        None | Some("0" | "1") => Ok(()),
        Some(value) => Err(ChangeControlError::InvalidTier1SnapshotValue {
            value: value.to_owned(),
        }),
    }
}

/// Read the current per-user HideFileExt REG_DWORD. Missing key/value is
/// represented as None; access errors and unexpected registry types fail closed.
#[cfg(target_os = "windows")]
pub fn read_hide_file_extensions_value() -> Result<Option<String>, String> {
    use std::process::Command;

    let output = Command::new("reg.exe")
        .args(["query", TIER1_EXPLORER_ADVANCED_KEY, "/v", "HideFileExt"])
        .output()
        .map_err(|error| format!("could not query HideFileExt: {error}"))?;

    if !output.status.success() {
        let details = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let normalized = details.to_ascii_lowercase();
        if normalized.contains("unable to find the specified registry key or value")
            || normalized.contains("cannot find the file specified")
        {
            return Ok(None);
        }
        return Err(format!("could not read HideFileExt ({}): {}", output.status, details.trim()));
    }

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        if !name.eq_ignore_ascii_case("HideFileExt") {
            continue;
        }
        let value_type = fields.next().unwrap_or_default();
        let raw_value = fields.next().unwrap_or_default();
        if !value_type.eq_ignore_ascii_case("REG_DWORD") {
            return Err(format!("HideFileExt has unexpected registry type: {value_type}"));
        }
        let parsed = raw_value
            .strip_prefix("0x")
            .and_then(|value| u32::from_str_radix(value, 16).ok())
            .or_else(|| raw_value.parse::<u32>().ok())
            .ok_or_else(|| format!("could not parse HideFileExt REG_DWORD value: {raw_value}"))?;
        return match parsed {
            0 => Ok(Some("0".to_owned())),
            1 => Ok(Some("1".to_owned())),
            value => Err(format!("unsupported HideFileExt REG_DWORD value: {value}")),
        };
    }

    Ok(None)
}

#[cfg(not(target_os = "windows"))]
pub fn read_hide_file_extensions_value() -> Result<Option<String>, String> {
    Err("the Explorer registry adapter requires a Windows host".to_owned())
}

fn rollback_show_file_extensions(entry: &RollbackEntry) -> Result<(), String> {
    if normalize_target(&entry.target) != normalize_target(TIER1_SHOW_FILE_EXTENSIONS_TARGET) {
        return Err(format!("unsupported Tier 1 Explorer rollback target: {}", entry.target));
    }
    match entry.value.as_deref() {
        None => set_hide_file_extensions(None),
        Some("0") => set_hide_file_extensions(Some("0")),
        Some("1") => set_hide_file_extensions(Some("1")),
        Some(value) => Err(format!("unsupported saved HideFileExt value: {value}")),
    }
}

#[cfg(target_os = "windows")]
fn set_hide_file_extensions(value: Option<&str>) -> Result<(), String> {
    use std::process::Command;

    match value {
        None | Some("0" | "1") => {}
        Some(value) => {
            return Err(format!("unsupported HideFileExt REG_DWORD value: {value}"));
        }
    }

    let mut command = Command::new("reg.exe");
    match value {
        Some(value) => {
            command.args([
                "add",
                TIER1_EXPLORER_ADVANCED_KEY,
                "/v",
                "HideFileExt",
                "/t",
                "REG_DWORD",
                "/d",
                value,
                "/f",
            ]);
        }
        None => {
            command.args(["delete", TIER1_EXPLORER_ADVANCED_KEY, "/v", "HideFileExt", "/f"]);
        }
    }
    let output = command.output().map_err(|error| format!("could not start reg.exe: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "reg.exe failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(not(target_os = "windows"))]
fn set_hide_file_extensions(_value: Option<&str>) -> Result<(), String> {
    Err("the Explorer registry adapter requires a Windows host".to_owned())
}

impl ChangePlan {
    /// Validate the target denylist and Stock rollback contract, then return a
    /// before/after diff without invoking any mutation callback.
    pub fn dry_run_diff(&self) -> Result<ChangeDiff, ChangeControlError> {
        validate_plan(self)?;

        let entries = self
            .changes
            .iter()
            .map(|change| DiffEntry {
                target: change.target.clone(),
                operation: diff_operation(&change.before, &change.after),
                before: change.before.clone(),
                after: change.after.clone(),
                rationale: change.rationale.clone(),
            })
            .collect();

        Ok(ChangeDiff {
            plan_id: self.id.clone(),
            profile: self.profile,
            generated_at_unix_ms: unix_time_ms(),
            entries,
        })
    }
}

/// Execute a validated plan through caller-supplied mutation and rollback
/// adapters. Tier 3 checks, complete matching Stock rollback data, and the
/// initial JSONL dry-run/start records are enforced before the first mutation
/// callback is invoked. On failure, completed changes roll back in reverse.
pub fn execute_with_rollback<W, Apply, Rollback>(
    plan: &ChangePlan,
    audit: &mut W,
    mut apply: Apply,
    mut rollback: Rollback,
) -> Result<ExecutionReport, ChangeControlError>
where
    W: Write,
    Apply: FnMut(&PlannedChange) -> Result<(), String>,
    Rollback: FnMut(&RollbackEntry) -> Result<(), String>,
{
    let diff = plan.dry_run_diff()?;

    record_event(
        audit,
        plan,
        AuditEventKind::DryRunReady,
        Some(diff.clone()),
        None,
        None,
        Some("Validated diff and Stock rollback snapshot".to_owned()),
    )?;
    record_event(
        audit,
        plan,
        AuditEventKind::MutationStarted,
        None,
        None,
        None,
        Some("All pre-mutation safety gates passed".to_owned()),
    )?;

    let mut applied: Vec<&PlannedChange> = Vec::with_capacity(plan.changes.len());
    let mut failure = None;

    for change in plan.changes.iter().filter(|change| change.before != change.after) {
        match apply(change) {
            Ok(()) => {
                applied.push(change);
                let rollback_entry = find_rollback_entry(&plan.rollback, &change.target)
                    .expect("validated plans contain a matching rollback entry")
                    .clone();
                if let Err(error) = record_event(
                    audit,
                    plan,
                    AuditEventKind::ChangeApplied,
                    None,
                    Some(change.clone()),
                    Some(rollback_entry),
                    None,
                ) {
                    failure = Some(format!(
                        "audit log failed after applying {}: {error}",
                        change.target
                    ));
                    break;
                }
            }
            Err(error) => {
                let cause = format!("mutation failed for {}: {error}", change.target);
                let _ = record_event(
                    audit,
                    plan,
                    AuditEventKind::MutationFailed,
                    None,
                    Some(change.clone()),
                    None,
                    Some(cause.clone()),
                );
                failure = Some(cause);
                break;
            }
        }
    }

    if failure.is_none() {
        if let Err(error) = record_event(
            audit,
            plan,
            AuditEventKind::Completed,
            None,
            None,
            None,
            Some("All planned changes completed".to_owned()),
        ) {
            failure = Some(format!("audit log failed at transaction completion: {error}"));
        }
    }

    if let Some(cause) = failure {
        let mut rollback_failures = Vec::new();
        if let Err(error) = record_event(
            audit,
            plan,
            AuditEventKind::RollbackStarted,
            None,
            None,
            None,
            Some("Restoring completed changes in reverse order".to_owned()),
        ) {
            rollback_failures.push(format!("could not record rollback start: {error}"));
        }

        for change in applied.iter().rev() {
            let entry = find_rollback_entry(&plan.rollback, &change.target)
                .expect("plan validation guarantees a matching rollback entry")
                .clone();

            match rollback(&entry) {
                Ok(()) => {
                    if let Err(error) = record_event(
                        audit,
                        plan,
                        AuditEventKind::RollbackApplied,
                        None,
                        None,
                        Some(entry.clone()),
                        None,
                    ) {
                        rollback_failures.push(format!(
                            "restored {} but could not record it: {error}",
                            entry.target
                        ));
                    }
                }
                Err(error) => {
                    let message = format!("could not restore {}: {error}", entry.target);
                    let _ = record_event(
                        audit,
                        plan,
                        AuditEventKind::RollbackFailed,
                        None,
                        None,
                        Some(entry),
                        Some(message.clone()),
                    );
                    rollback_failures.push(message);
                }
            }
        }

        return Err(ChangeControlError::Execution {
            cause,
            rollback_failures,
        });
    }

    Ok(ExecutionReport {
        plan_id: plan.id.clone(),
        diff,
        applied_targets: applied.into_iter().map(|change| change.target.clone()).collect(),
    })
}

fn validate_plan(plan: &ChangePlan) -> Result<(), ChangeControlError> {
    if plan.profile != InstallProfile::Stock || plan.rollback.profile != InstallProfile::Stock {
        return Err(ChangeControlError::UnsupportedProfile { profile: plan.profile });
    }
    if plan.rollback.captured_at_unix_ms > plan.created_at_unix_ms {
        return Err(ChangeControlError::RollbackSnapshotNotPrior);
    }
    if plan.changes.is_empty() {
        return Err(ChangeControlError::EmptyPlan);
    }

    let mut change_targets = HashSet::with_capacity(plan.changes.len());
    for change in &plan.changes {
        if is_tier3_blocked(&change.target) {
            return Err(ChangeControlError::Tier3Blocked { target: change.target.clone() });
        }

        if !change_targets.insert(normalize_target(&change.target)) {
            return Err(ChangeControlError::DuplicateTarget { target: change.target.clone() });
        }

        let Some(snapshot_entry) = find_rollback_entry(&plan.rollback, &change.target) else {
            return Err(ChangeControlError::MissingRollbackEntry { target: change.target.clone() });
        };
        if snapshot_entry.value != change.before {
            return Err(ChangeControlError::RollbackValueMismatch { target: change.target.clone() });
        }
    }

    let mut rollback_targets = HashSet::with_capacity(plan.rollback.entries.len());
    for entry in &plan.rollback.entries {
        if is_tier3_blocked(&entry.target) {
            return Err(ChangeControlError::Tier3Blocked { target: entry.target.clone() });
        }
        if !rollback_targets.insert(normalize_target(&entry.target)) {
            return Err(ChangeControlError::DuplicateRollbackTarget { target: entry.target.clone() });
        }
    }

    Ok(())
}

fn find_rollback_entry<'a>(
    snapshot: &'a StockRollbackSnapshot,
    target: &str,
) -> Option<&'a RollbackEntry> {
    let normalized = normalize_target(target);
    snapshot.entries.iter().find(|entry| normalize_target(&entry.target) == normalized)
}

fn normalize_target(target: &str) -> String {
    target.replace('/', "\\").trim().to_ascii_lowercase()
}

fn diff_operation(before: &Option<String>, after: &Option<String>) -> DiffOperation {
    match (before, after) {
        (None, None) => DiffOperation::Unchanged,
        (Some(_), Some(_)) if before == after => DiffOperation::Unchanged,
        (None, Some(_)) => DiffOperation::Create,
        (Some(_), None) => DiffOperation::Delete,
        (Some(_), Some(_)) => DiffOperation::Update,
    }
}

fn record_event<W: Write>(
    writer: &mut W,
    plan: &ChangePlan,
    kind: AuditEventKind,
    diff: Option<ChangeDiff>,
    change: Option<PlannedChange>,
    rollback_entry: Option<RollbackEntry>,
    message: Option<String>,
) -> io::Result<()> {
    append_jsonl_event(
        writer,
        &AuditEvent {
            schema_version: 1,
            timestamp_unix_ms: unix_time_ms(),
            plan_id: plan.id.clone(),
            profile: plan.profile,
            kind,
            diff,
            change,
            rollback_entry,
            message,
        },
    )
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{
        apply_show_file_extensions_with, execute_with_rollback, AuditEvent, AuditEventKind,
        ChangeControlError, ChangePlan, DiffOperation, PlannedChange, RollbackEntry,
        ServicePreApplySnapshot, ServiceStartupAdapter, StockRollbackSnapshot, Tier1ActionAdapter,
        Tier1PreApplySnapshot, TIER1_SHOW_FILE_EXTENSIONS_TARGET,
    };
    use crate::{InstallProfile, ShellActivationSnapshot, SnapshotContract, SystemSnapshot};
    use std::io::{self, Write};

    fn sample_tier1_snapshot() -> Tier1PreApplySnapshot {
        let system = SystemSnapshot {
            contract: SnapshotContract {
                schema_version: 1,
                captured_at_unix_ms: 100,
            },
            ..SystemSnapshot::default()
        };
        Tier1PreApplySnapshot {
            system,
            shell_activation: ShellActivationSnapshot {
                is_windows: true,
                winlogon_shell: None,
                winlogon_userinit: None,
                ifeo_subkeys: Vec::new(),
                captured_at_unix_ms: 100,
            },
            rollback: StockRollbackSnapshot {
                profile: InstallProfile::Stock,
                captured_at_unix_ms: 100,
                entries: vec![RollbackEntry {
                    target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
                    value: Some("1".to_owned()),
                }],
            },
        }
    }

    fn sample_plan() -> ChangePlan {
        let target = r"HKCU\Software\Example\Setting".to_owned();
        ChangePlan {
            id: "test-plan-1".to_owned(),
            profile: InstallProfile::Stock,
            created_at_unix_ms: 200,
            changes: vec![PlannedChange {
                target: target.clone(),
                before: Some("enabled".to_owned()),
                after: Some("disabled".to_owned()),
                rationale: "test-only reversible setting".to_owned(),
            }],
            rollback: StockRollbackSnapshot {
                profile: InstallProfile::Stock,
                captured_at_unix_ms: 100,
                entries: vec![RollbackEntry {
                    target,
                    value: Some("enabled".to_owned()),
                }],
            },
        }
    }

    #[test]
    fn tier1_adapter_requires_a_valid_pre_apply_snapshot() {
        assert!(matches!(
            Tier1ActionAdapter::build_show_file_extensions_plan(None, 200),
            Err(ChangeControlError::MissingPreApplySnapshot)
        ));

        let mut bad_contract = sample_tier1_snapshot();
        bad_contract.system.contract.schema_version = 0;
        assert!(matches!(
            Tier1ActionAdapter::build_show_file_extensions_plan(Some(&bad_contract), 200),
            Err(ChangeControlError::UnsupportedSnapshotSchema { version: 0 })
        ));

        let future_snapshot = sample_tier1_snapshot();
        assert!(matches!(
            Tier1ActionAdapter::build_show_file_extensions_plan(Some(&future_snapshot), 100),
            Err(ChangeControlError::PreApplySnapshotNotPrior)
        ));

        let mut non_windows_snapshot = sample_tier1_snapshot();
        non_windows_snapshot.shell_activation.is_windows = false;
        assert!(matches!(
            Tier1ActionAdapter::build_show_file_extensions_plan(Some(&non_windows_snapshot), 200),
            Err(ChangeControlError::UnsupportedPlatform)
        ));
    }

    #[test]
    fn tier1_adapter_builds_only_from_the_captured_stock_value() {
        let snapshot = sample_tier1_snapshot();
        let plan = Tier1ActionAdapter::build_show_file_extensions_plan(Some(&snapshot), 200)
            .expect("valid Stock pre-apply snapshot");
        assert_eq!(plan.profile, InstallProfile::Stock);
        assert_eq!(plan.rollback.profile, InstallProfile::Stock);
        assert_eq!(plan.changes.len(), 1);
        assert_eq!(plan.changes[0].target, TIER1_SHOW_FILE_EXTENSIONS_TARGET);
        assert_eq!(plan.changes[0].before.as_deref(), Some("1"));
        assert_eq!(plan.changes[0].after.as_deref(), Some("0"));

        let mut missing_value = sample_tier1_snapshot();
        missing_value.rollback.entries.clear();
        assert!(matches!(
            Tier1ActionAdapter::build_show_file_extensions_plan(Some(&missing_value), 200),
            Err(ChangeControlError::MissingRollbackEntry { .. })
        ));
    }

    #[test]
    fn tier1_rollback_plan_uses_saved_value_and_rejects_stale_current_state() {
        let mut current_snapshot = sample_tier1_snapshot();
        current_snapshot.rollback.entries[0].value = Some("0".to_owned());
        let original_change = PlannedChange {
            target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
            before: Some("1".to_owned()),
            after: Some("0".to_owned()),
            rationale: "show known file extensions".to_owned(),
        };
        let original_rollback = RollbackEntry {
            target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
            value: Some("1".to_owned()),
        };
        let rollback_plan = Tier1ActionAdapter::build_rollback_show_file_extensions_plan(
            Some(&current_snapshot),
            "tier1-show-file-extensions-200",
            &original_change,
            &original_rollback,
            300,
        )
        .expect("valid rollback plan");
        assert_eq!(rollback_plan.profile, InstallProfile::Stock);
        assert_eq!(rollback_plan.rollback.profile, InstallProfile::Stock);
        assert_eq!(
            rollback_plan.id,
            "tier1-rollback-of-tier1-show-file-extensions-200"
        );
        assert_eq!(rollback_plan.changes[0].before.as_deref(), Some("0"));
        assert_eq!(rollback_plan.changes[0].after.as_deref(), Some("1"));

        current_snapshot.rollback.entries[0].value = Some("1".to_owned());
        assert!(matches!(
            Tier1ActionAdapter::build_rollback_show_file_extensions_plan(
                Some(&current_snapshot),
                "tier1-show-file-extensions-200",
                &original_change,
                &original_rollback,
                300
            ),
            Err(ChangeControlError::RollbackValueMismatch { .. })
        ));
    }

    #[test]
    fn stale_tier1_registry_value_aborts_before_write() {
        let change = PlannedChange {
            target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
            before: Some("1".to_owned()),
            after: Some("0".to_owned()),
            rationale: "show known file extensions".to_owned(),
        };
        let mut write_called = false;

        let error = apply_show_file_extensions_with(
            &change,
            || Ok(Some("0".to_owned())),
            |_| {
                write_called = true;
                Ok(())
            },
        )
        .expect_err("a stale live registry value must abort the apply");

        assert!(error.contains("HideFileExt changed after the pre-apply snapshot"));
        assert!(!write_called, "the registry writer must not run for stale state");
    }

    #[test]
    fn tier1_double_rollback_is_idempotently_rejected_after_first_restore() {
        use std::cell::RefCell;

        let mut rollback_snapshot = sample_tier1_snapshot();
        rollback_snapshot.rollback.entries[0].value = Some("0".to_owned());
        let original_change = PlannedChange {
            target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
            before: Some("1".to_owned()),
            after: Some("0".to_owned()),
            rationale: "show known file extensions".to_owned(),
        };
        let original_rollback = RollbackEntry {
            target: TIER1_SHOW_FILE_EXTENSIONS_TARGET.to_owned(),
            value: Some("1".to_owned()),
        };
        let rollback_plan = Tier1ActionAdapter::build_rollback_show_file_extensions_plan(
            Some(&rollback_snapshot),
            "tier1-show-file-extensions-200",
            &original_change,
            &original_rollback,
            300,
        )
        .expect("first rollback plan is eligible");

        let current_value = RefCell::new(Some("0".to_owned()));
        execute_with_rollback(
            &rollback_plan,
            &mut Vec::new(),
            |change| {
                apply_show_file_extensions_with(
                    change,
                    || Ok(current_value.borrow().clone()),
                    |value| {
                        *current_value.borrow_mut() = value.map(str::to_owned);
                        Ok(())
                    },
                )
            },
            |_| Ok(()),
        )
        .expect("the first rollback restores the saved value");

        assert_eq!(current_value.borrow().as_deref(), Some("1"));

        let already_rolled_back_snapshot = sample_tier1_snapshot();
        assert!(matches!(
            Tier1ActionAdapter::build_rollback_show_file_extensions_plan(
                Some(&already_rolled_back_snapshot),
                "tier1-show-file-extensions-200",
                &original_change,
                &original_rollback,
                400
            ),
            Err(ChangeControlError::RollbackValueMismatch { .. })
        ));
        assert_eq!(
            current_value.borrow().as_deref(),
            Some("1"),
            "a duplicate rollback attempt must not change the restored value"
        );
    }

    #[test]
    fn partial_audit_write_surfaces_error_and_attempts_compensation() {
        use std::io::{self, Write};

        struct PartialAuditWriter {
            bytes: Vec<u8>,
            successful_flushes: usize,
            partial_record_started: bool,
        }

        impl Write for PartialAuditWriter {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                if self.successful_flushes < 2 {
                    self.bytes.extend_from_slice(buffer);
                    return Ok(buffer.len());
                }

                if !self.partial_record_started {
                    let partial_len = buffer.len().min(7);
                    self.bytes.extend_from_slice(&buffer[..partial_len]);
                    self.partial_record_started = true;
                    return Ok(partial_len);
                }

                Err(io::Error::other("simulated partial JSONL write"))
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.successful_flushes < 2 {
                    self.successful_flushes += 1;
                    Ok(())
                } else {
                    Err(io::Error::other("simulated JSONL flush failure"))
                }
            }
        }

        let mut audit = PartialAuditWriter {
            bytes: Vec::new(),
            successful_flushes: 0,
            partial_record_started: false,
        };
        let mut rollback_called = false;
        let result = execute_with_rollback(
            &sample_plan(),
            &mut audit,
            |_| Ok(()),
            |_| {
                rollback_called = true;
                Ok(())
            },
        );

        match result.expect_err("partial audit persistence must fail the transaction") {
            ChangeControlError::Execution {
                cause,
                rollback_failures,
            } => {
                assert!(cause.contains("audit log failed after applying"));
                assert!(!rollback_failures.is_empty());
            }
            other => panic!("expected execution error with compensation diagnostics, got {other}"),
        }
        assert!(rollback_called, "a successful mutation must be compensated");
        assert!(!audit.bytes.ends_with(b"\n"), "the failed write leaves an incomplete tail");

        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "winpulse-audit-partial-{}-{}.jsonl",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, &audit.bytes).expect("persist simulated partial journal");
        let read_result = super::read_recent_audit_entries(&path, 100);
        std::fs::remove_file(path).expect("remove simulated partial journal");
        assert_eq!(
            read_result
                .expect_err("an incomplete trailing record must fail closed")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    struct FakeServiceProvider {
        mode: std::sync::Mutex<crate::capabilities::ServiceStartupMode>,
    }

    impl FakeServiceProvider {
        fn with_mode(mode: crate::capabilities::ServiceStartupMode) -> Self {
            Self { mode: std::sync::Mutex::new(mode) }
        }

        fn mode(&self) -> crate::capabilities::ServiceStartupMode {
            *self.mode.lock().expect("fake service lock")
        }
    }

    impl crate::capabilities::ServiceControlProvider for FakeServiceProvider {
        fn list_services_and_startup(
            &self,
        ) -> crate::capabilities::ProviderResult<crate::capabilities::ServiceInventory> {
            Ok(crate::capabilities::ServiceInventory::default())
        }

        fn get_startup_mode(
            &self,
            _service_name: &str,
        ) -> crate::capabilities::ProviderResult<crate::capabilities::ServiceStartupMode> {
            Ok(self.mode())
        }

        fn set_startup_mode(
            &self,
            _service_name: &str,
            startup_mode: crate::capabilities::ServiceStartupMode,
        ) -> crate::capabilities::ProviderResult<()> {
            *self.mode.lock().expect("fake service lock") = startup_mode;
            Ok(())
        }
    }

    fn sample_service_pre_apply_snapshot(
        mode: crate::capabilities::ServiceStartupMode,
    ) -> ServicePreApplySnapshot {
        ServicePreApplySnapshot {
            system: SystemSnapshot {
                contract: crate::SnapshotContract {
                    schema_version: 1,
                    captured_at_unix_ms: 100,
                },
                profile: InstallProfile::Stock,
                telemetry: crate::TelemetrySnapshot::default(),
            },
            shell_activation: ShellActivationSnapshot {
                is_windows: true,
                winlogon_shell: None,
                winlogon_userinit: None,
                ifeo_subkeys: Vec::new(),
                captured_at_unix_ms: 100,
            },
            rollback: StockRollbackSnapshot {
                profile: InstallProfile::Stock,
                captured_at_unix_ms: 101,
                entries: vec![RollbackEntry {
                    target: crate::capabilities::service_startup_target("WSearch"),
                    value: Some(mode.as_str().to_owned()),
                }],
            },
        }
    }

    #[test]
    fn service_startup_adapter_records_stock_rollback_and_applies_requested_mode() {
        use crate::capabilities::ServiceStartupMode;

        let provider = FakeServiceProvider::with_mode(ServiceStartupMode::Manual);
        let snapshot = sample_service_pre_apply_snapshot(ServiceStartupMode::Manual);
        let mut audit = Vec::new();
        let report = ServiceStartupAdapter::execute_set_startup_mode(
            &provider,
            Some(&snapshot),
            "WSearch",
            ServiceStartupMode::Disabled,
            102,
            &mut audit,
        )
        .expect("unprotected Win32 service startup change");
        assert_eq!(provider.mode(), ServiceStartupMode::Disabled);
        assert_eq!(report.diff.profile, InstallProfile::Stock);
        assert_eq!(report.applied_targets, vec!["service://wsearch/startup"]);
        let events = audit
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice::<AuditEvent>(line).expect("valid audit event"))
            .collect::<Vec<_>>();
        assert!(events.iter().any(|event| {
            event.kind == AuditEventKind::ChangeApplied
                && event.rollback_entry.as_ref().and_then(|entry| entry.value.as_deref())
                    == Some("manual")
        }));
    }

    #[test]
    fn service_startup_adapter_blocks_critical_services_before_provider_write() {
        use crate::capabilities::ServiceStartupMode;

        let provider = FakeServiceProvider::with_mode(ServiceStartupMode::Automatic);
        let snapshot = sample_service_pre_apply_snapshot(ServiceStartupMode::Automatic);
        let mut audit = Vec::new();
        let error = ServiceStartupAdapter::execute_set_startup_mode(
            &provider,
            Some(&snapshot),
            "WinDefend",
            ServiceStartupMode::Disabled,
            102,
            &mut audit,
        )
        .expect_err("critical Windows Defender service must be blocked");
        assert!(matches!(error, ChangeControlError::Tier3Blocked { .. }));
        assert_eq!(provider.mode(), ServiceStartupMode::Automatic);
        assert!(audit.is_empty());
    }

    struct FailAfterTwoFlushes {
        successful_flushes: usize,
    }

    impl Write for FailAfterTwoFlushes {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.successful_flushes < 2 {
                self.successful_flushes += 1;
                Ok(())
            } else {
                Err(io::Error::other("simulated audit disk failure"))
            }
        }
    }

    #[test]
    fn service_startup_adapter_restores_original_mode_when_audit_write_fails() {
        use crate::capabilities::ServiceStartupMode;

        let provider = FakeServiceProvider::with_mode(ServiceStartupMode::Manual);
        let snapshot = sample_service_pre_apply_snapshot(ServiceStartupMode::Manual);
        let mut audit = FailAfterTwoFlushes { successful_flushes: 0 };
        let error = ServiceStartupAdapter::execute_set_startup_mode(
            &provider,
            Some(&snapshot),
            "WSearch",
            ServiceStartupMode::Disabled,
            102,
            &mut audit,
        )
        .expect_err("journal failure after apply must fail the transaction");
        assert!(matches!(error, ChangeControlError::Execution { .. }));
        assert_eq!(
            provider.mode(),
            ServiceStartupMode::Manual,
            "the service configuration must be restored after journal failure"
        );
    }

    #[test]
    fn service_startup_adapter_refuses_stale_snapshot_before_write() {
        use crate::capabilities::ServiceStartupMode;

        let provider = FakeServiceProvider::with_mode(ServiceStartupMode::Automatic);
        let snapshot = sample_service_pre_apply_snapshot(ServiceStartupMode::Manual);
        let mut audit = Vec::new();
        let error = ServiceStartupAdapter::execute_set_startup_mode(
            &provider,
            Some(&snapshot),
            "WSearch",
            ServiceStartupMode::Disabled,
            102,
            &mut audit,
        )
        .expect_err("provider state no longer matches rollback snapshot");
        assert!(matches!(error, ChangeControlError::RollbackValueMismatch { .. }));
        assert_eq!(provider.mode(), ServiceStartupMode::Automatic);
    }

    #[test]
    fn dry_run_returns_a_before_after_diff_without_mutating() {
        let diff = sample_plan().dry_run_diff().expect("valid dry-run");
        assert_eq!(diff.entries.len(), 1);
        assert_eq!(diff.entries[0].operation, DiffOperation::Update);
        assert_eq!(diff.entries[0].before.as_deref(), Some("enabled"));
        assert_eq!(diff.entries[0].after.as_deref(), Some("disabled"));
    }

    #[test]
    fn tier_three_targets_are_rejected_before_mutation() {
        let blocked_targets = [
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell",
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\sample.exe",
        ];
        for target in blocked_targets {
            let mut plan = sample_plan();
            plan.changes[0].target = target.to_owned();
            plan.rollback.entries[0].target = plan.changes[0].target.clone();

            let mut audit = Vec::new();
            let mut called = false;
            let result = execute_with_rollback(
                &plan,
                &mut audit,
                |_| {
                    called = true;
                    Ok(())
                },
                |_| Ok(()),
            );

            assert!(matches!(result, Err(ChangeControlError::Tier3Blocked { .. })));
            assert!(!called);
            assert!(audit.is_empty());
        }
    }

    #[test]
    fn matching_stock_rollback_is_required_before_mutation() {
        let mut plan = sample_plan();
        plan.rollback.entries[0].value = Some("unexpected".to_owned());

        let mut called = false;
        let result = execute_with_rollback(
            &plan,
            &mut Vec::new(),
            |_| {
                called = true;
                Ok(())
            },
            |_| Ok(()),
        );

        assert!(matches!(result, Err(ChangeControlError::RollbackValueMismatch { .. })));
        assert!(!called);
    }

    #[test]
    fn jsonl_audit_records_are_valid_one_object_per_line() {
        let plan = sample_plan();
        let mut audit = Vec::new();
        let report = execute_with_rollback(&plan, &mut audit, |_| Ok(()), |_| Ok(()))
            .expect("guarded execution");

        assert_eq!(report.applied_targets.len(), 1);
        let output = String::from_utf8(audit).expect("UTF-8 JSONL");
        let records = output.lines().collect::<Vec<_>>();
        assert_eq!(records.len(), 4);
        let decoded = records
            .iter()
            .map(|line| serde_json::from_str::<AuditEvent>(line).expect("valid JSON event"))
            .collect::<Vec<_>>();
        assert_eq!(decoded[0].kind, AuditEventKind::DryRunReady);
        assert_eq!(decoded[1].kind, AuditEventKind::MutationStarted);
        assert_eq!(decoded[2].kind, AuditEventKind::ChangeApplied);
        assert_eq!(decoded[2].rollback_entry.as_ref().unwrap().value.as_deref(), Some("enabled"));
        assert_eq!(decoded[3].kind, AuditEventKind::Completed);
    }

    #[test]
    fn recent_audit_reader_returns_newest_events_with_a_bounded_limit() {
        use super::{append_jsonl_event, read_recent_audit_entries, AuditEvent};
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "winpulse-audit-{}-{}.jsonl",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));

        let mut file = fs::File::create(&path).expect("create temporary JSONL file");
        for index in 0..3 {
            let event = AuditEvent {
                schema_version: 1,
                timestamp_unix_ms: index,
                plan_id: format!("plan-{index}"),
                profile: InstallProfile::Stock,
                kind: super::AuditEventKind::Completed,
                diff: None,
                change: None,
                rollback_entry: None,
                message: None,
            };
            append_jsonl_event(&mut file, &event).expect("append event");
        }
        drop(file);

        let recent = read_recent_audit_entries(&path, 2).expect("read recent events");
        assert_eq!(
            recent.iter().map(|event| event.plan_id.as_str()).collect::<Vec<_>>(),
            vec!["plan-1", "plan-2"]
        );
        fs::remove_file(path).expect("remove temporary JSONL file");
    }

    #[test]
    fn recent_audit_reader_rejects_corrupt_complete_records() {
        use super::read_recent_audit_entries;
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "winpulse-audit-corrupt-{}-{}.jsonl",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, b"{not-json}\n").expect("write invalid complete JSONL record");
        let result = read_recent_audit_entries(&path, 10);
        fs::remove_file(path).expect("remove temporary JSONL file");

        assert_eq!(
            result.expect_err("corrupt event must not be hidden").kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn recent_audit_reader_rejects_a_valid_record_without_final_newline() {
        use super::read_recent_audit_entries;
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "winpulse-audit-unterminated-{}-{}.jsonl",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        let event = AuditEvent {
            schema_version: 1,
            timestamp_unix_ms: 1,
            plan_id: "unterminated-record".to_owned(),
            profile: InstallProfile::Stock,
            kind: AuditEventKind::Completed,
            diff: None,
            change: None,
            rollback_entry: None,
            message: None,
        };
        let bytes = serde_json::to_vec(&event).expect("serialize valid audit event");
        fs::write(&path, bytes).expect("write valid JSON without JSONL terminator");
        let result = read_recent_audit_entries(&path, 10);
        fs::remove_file(path).expect("remove temporary JSONL file");

        assert_eq!(
            result.expect_err("an unterminated record must fail closed").kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn failed_later_change_rolls_back_completed_changes_in_reverse_order() {
        let mut plan = sample_plan();
        let first = plan.changes[0].clone();
        let second = PlannedChange {
            target: r"HKCU\Software\Example\Second".to_owned(),
            before: Some("old-2".to_owned()),
            after: Some("new-2".to_owned()),
            rationale: "second reversible setting".to_owned(),
        };
        let third = PlannedChange {
            target: r"HKCU\Software\Example\Third".to_owned(),
            before: Some("old-3".to_owned()),
            after: Some("new-3".to_owned()),
            rationale: "third reversible setting".to_owned(),
        };
        plan.changes = vec![first, second.clone(), third.clone()];
        plan.rollback.entries.extend([
            RollbackEntry { target: second.target.clone(), value: second.before.clone() },
            RollbackEntry { target: third.target.clone(), value: third.before.clone() },
        ]);

        let mut applied_count = 0;
        let mut rolled_back = Vec::new();
        let result = execute_with_rollback(
            &plan,
            &mut Vec::new(),
            |_| {
                applied_count += 1;
                if applied_count == 3 {
                    Err("simulated failure".to_owned())
                } else {
                    Ok(())
                }
            },
            |entry| {
                rolled_back.push(entry.target.clone());
                Ok(())
            },
        );

        assert!(matches!(result, Err(ChangeControlError::Execution { .. })));
        assert_eq!(
            rolled_back,
            vec![second.target.clone(), plan.changes[0].target.clone()]
        );
    }
}
