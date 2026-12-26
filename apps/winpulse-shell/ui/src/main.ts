const state = {
  page: "dashboard",
  telemetry: null,
  telemetryError: null,
  activation: null,
  activationError: null,
  services: null,
  servicesLoading: false,
  servicesError: null,
  servicePendingChange: null,
  serviceActionBusy: false,
  serviceActionError: null,
  serviceActionMessage: null,
  storageScan: null,
  storageLoading: false,
  storageError: null,
  bridgeReady: false,
  telemetryPollActive: false,
  activationPollActive: false,
  preferences: {
    theme: "dark",
    accent: "mint",
    density: "comfortable",
    customAccent: "#83d7bc",
    radius: 16
  },
  changeControlPlan: null,
  changeControlSnapshot: null,
  changeControlError: null,
  changeControlMalformedEntry: false,
  changeControlPlanError: null,
  changeControlPlanMalformed: false,
  changeControlLoading: false,
  changeControlPollActive: false,
  tier1Preview: null,
  tier1Audit: [],
  tier1ActionBusy: false,
  tier1ConfirmAction: null,
  tier1ActionError: null,
  tier1ActionMessage: null,
  tier1ActionApplied: false,
  commandSelection: 0,
  commandResults: []
};

const POLL_INTERVALS = { telemetry: 4000, activation: 30000 };
let telemetryTimer = null;
let activationTimer = null;

const pageMeta = {
  dashboard: {
    eyebrow: "SYSTEM OVERVIEW",
    title: "Dashboard",
    description: "A live view of the essentials. No changes are applied automatically."
  },
  tweaks: {
    eyebrow: "SAFETY & RECOVERY",
    title: "Tweaks & Rollback",
    description: "Review the change-safety contract and protected registry targets."
  },
  startup: {
    eyebrow: "BOOT & SHELL",
    title: "Startup & Services",
    description: "Inspect real SCM startup configuration, shell activation values and protected services."
  },
  cleanup: {
    eyebrow: "STORAGE",
    title: "Disk Cleanup",
    description: "Measure real temporary-file and cache directories without deleting anything."
  },
  memory: {
    eyebrow: "RESOURCE INSIGHTS",
    title: "Memory",
    description: "Track real RAM usage. No working-set or standby-list trimming is performed."
  },
  debloater: {
    eyebrow: "APP INVENTORY",
    title: "Debloater / Winget",
    description: "Build safe package-management commands without executing them from WinPulse."
  }
};

const invoke = async function (command, args) {
  const tauriInvoke = window.__TAURI__?.core?.invoke;
  if (typeof tauriInvoke !== "function") {
    throw new Error("The Tauri API is unavailable. Check app.withGlobalTauri.");
  }
  return tauriInvoke(command, args ?? {});
};

const escapeHtml = function (value) {
  return String(value ?? "").replace(/[&<>"']/g, function (character) {
    return ({
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;"
    })[character];
  });
};

const number = function (value, digits) {
  const numeric = Number(value);
  return Number.isFinite(numeric)
    ? numeric.toLocaleString(undefined, { maximumFractionDigits: digits ?? 0 })
    : "—";
};

const formatBytes = function (value) {
  let bytes = Number(value);
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit += 1;
  }
  return bytes.toLocaleString(undefined, { maximumFractionDigits: unit === 0 ? 0 : 2 }) + " " + units[unit];
};

const percent = function (value) {
  const numeric = Number(value);
  return Number.isFinite(numeric) ? Math.max(0, Math.min(100, numeric)) : 0;
};

const showToast = function (message) {
  const toast = document.getElementById("toast");
  toast.textContent = message;
  toast.classList.add("visible");
  window.clearTimeout(showToast.timer);
  showToast.timer = window.setTimeout(function () {
    toast.classList.remove("visible");
  }, 2300);
};

const setConnectionStatus = function (message, mode) {
  const footerText = document.getElementById("footer-status");
  const sideText = document.getElementById("sidebar-status");
  const footerLed = document.getElementById("footer-status-led");
  const sideLed = document.getElementById("sidebar-status-led");

  footerText.textContent = message;
  sideText.textContent = message;
  [footerLed, sideLed].forEach(function (led) {
    led.classList.remove("offline", "pending");
    if (mode) led.classList.add(mode);
  });
};

const ramPercent = function () {
  if (!state.telemetry || !state.telemetry.ram_total_mib) return 0;
  return percent((state.telemetry.ram_used_mib / state.telemetry.ram_total_mib) * 100);
};

const diskPercentFree = function () {
  if (!state.telemetry || !state.telemetry.disk_total_gib) return 0;
  return percent((state.telemetry.disk_free_gib / state.telemetry.disk_total_gib) * 100);
};

const metricCard = function (label, value, unit, symbol, foot, key, fill) {
  const progress = fill === undefined ? "" :
    '<div class="progress-track"><span class="progress-fill" data-progress="' + key + '" style="width:' + percent(fill) + '%"></span></div>';
  return '<article class="card metric-card metric-' + key + '">' +
    '<div class="card-header"><span class="card-label">' + label + '</span><span class="card-symbol">' + symbol + '</span></div>' +
    '<div class="metric-value"><strong data-value="' + key + '">' + value + '</strong><span>' + unit + '</span></div>' +
    '<div class="metric-foot">' + foot + '</div>' + progress +
    '</article>';
};

const infoBanner = function (message) {
  return '<div class="info-banner"><span class="info-icon">ⓘ</span><p>' + message + '</p></div>';
};

const renderDashboard = function () {
  const telemetry = state.telemetry;
  const cpu = telemetry ? number(telemetry.cpuPercent, 1) : "—";
  const ram = telemetry ? number(telemetry.ramUsedMib) : "—";
  const ramTotal = telemetry ? number(telemetry.ramTotalMib) : "—";
  const diskFree = telemetry ? number(telemetry.diskFreeGib, 1) : "—";
  const diskTotal = telemetry ? number(telemetry.diskTotalGib, 1) : "—";

  return '<div class="grid metric-grid">' +
    metricCard("CPU utilization", cpu, "%", "⌁", "System-wide processor usage", "cpu", telemetry ? telemetry.cpuPercent : 0) +
    metricCard("Memory in use", ram, "MiB", "◒", "Of " + ramTotal + " MiB installed", "ram", telemetry ? ramPercent() : 0) +
    metricCard("Disk space free", diskFree, "GiB", "▤", "Across " + diskTotal + " GiB mounted", "disk", telemetry ? diskPercentFree() : 0) +
    metricCard("Installed RAM", ramTotal, "MiB", "▧", "Physical memory capacity", "ram-total") +
    '</div>' +
    '<div class="grid section-grid">' +
      '<section class="card">' +
        '<h2 class="section-title">System health</h2>' +
        '<p class="section-subtitle">Signals are collected by the WinPulse core worker.</p>' +
        '<div class="health-row"><div><strong>Telemetry collector</strong><small>CPU, RAM and mounted-volume inventory</small></div><span class="pill ' + (telemetry ? "success" : "warning") + '">' + (telemetry ? "Connected" : "Waiting") + '</span></div>' +
        '<div class="health-row"><div><strong>Install profile</strong><small>New installations start with no changes applied</small></div><span class="pill">Stock</span></div>' +
        '<div class="health-row"><div><strong>Protected registry targets</strong><small>IFEO and Winlogon are Tier 3 blocked</small></div><span class="pill danger">Blocked</span></div>' +
      '</section>' +
      '<section class="card">' +
        '<h2 class="section-title">Collection status</h2>' +
        '<div class="stat-list">' +
          '<div class="stat-item"><span>Telemetry</span><strong>' + (telemetry ? "Live" : "Not available") + '</strong></div>' +
          '<div class="stat-item"><span>Refresh interval</span><strong>4 seconds</strong></div>' +
          '<div class="stat-item"><span>Last update</span><strong>' + (telemetry ? new Date(telemetry.capturedAtUnixMs).toLocaleTimeString() : "—") + '</strong></div>' +
          '<div class="stat-item"><span>Profile</span><strong>Stock</strong></div>' +
        '</div>' +
      '</section>' +
    '</div>' +
    (state.telemetryError
      ? '<div class="info-banner telemetry-error"><span class="info-icon">!</span><p><strong>Telemetry unavailable.</strong> ' + escapeHtml(state.telemetryError) + '</p><button class="button button-secondary" id="telemetry-retry" type="button">Retry</button></div>'
      : infoBanner("<strong>Read-only by design.</strong> This shell gathers telemetry and inspects activation state; it does not modify Windows settings or registry values."));
};

const renderChangeControlPanel = function () {
  const snapshot = state.changeControlSnapshot;
  const diff = snapshot && snapshot.diff;
  const audit = snapshot && Array.isArray(snapshot.recentAudit)
    ? snapshot.recentAudit
    : state.tier1Audit;
  const diffEntries = diff && Array.isArray(diff.entries) ? diff.entries : [];

  const planStatus = state.changeControlPlan
    ? '<div class="change-plan-status"><strong>Loaded Stock plan</strong><span>' +
      escapeHtml(state.changeControlPlan.id) + ' · ' +
      state.changeControlPlan.changes.length + ' planned change(s)</span></div>'
    : '<div class="empty-state"><strong>No pre-apply plan loaded</strong>Import a real ChangePlan JSON file created from a Stock pre-apply snapshot. WinPulse does not fabricate before-values or preview data.</div>';

  const planMalformedBanner = state.changeControlPlanMalformed
    ? '<div class="change-alert change-alert-malformed" role="alert"><strong>Malformed plan entry.</strong><p>' +
      escapeHtml(state.changeControlPlanError || "The selected file is not a valid WinPulse ChangePlan.") +
      '</p></div>'
    : "";

  const malformedBanner = state.changeControlMalformedEntry
    ? '<div class="change-alert change-alert-malformed" role="alert"><strong>Malformed JSONL audit entry detected.</strong><p>The backend rejected a complete audit record. No partial or guessed audit history is displayed; repair or preserve the journal before relying on it.</p></div>'
    : "";

  const errorBanner = state.changeControlError
    ? '<div class="change-alert change-alert-error" role="alert"><strong>Change-control inspection failed.</strong><p>' +
      escapeHtml(state.changeControlError) +
      '</p><button class="button button-secondary" id="change-control-retry" type="button">Retry</button></div>'
    : "";

  const diffRows = diffEntries.length
    ? diffEntries.map(function (entry) {
        const before = entry.before === null || entry.before === undefined ? "(absent)" : String(entry.before);
        const after = entry.after === null || entry.after === undefined ? "(absent)" : String(entry.after);
        return '<tr><td><code>' + escapeHtml(entry.target) + '</code></td>' +
          '<td><span class="pill">' + escapeHtml(entry.operation) + '</span></td>' +
          '<td><code>' + escapeHtml(before) + '</code></td>' +
          '<td><code>' + escapeHtml(after) + '</code></td>' +
          '<td>' + escapeHtml(entry.rationale) + '</td></tr>';
      }).join("")
    : '<tr><td class="change-table-empty" colspan="5">No diff entries were returned for this plan.</td></tr>';

  const auditRows = audit.length
    ? audit.slice().reverse().map(function (entry) {
        const timestamp = Number(entry.timestampUnixMs);
        const when = Number.isFinite(timestamp) && timestamp > 0
          ? new Date(timestamp).toLocaleString()
          : "Unknown timestamp";
        return '<li class="change-journal-item"><div class="change-journal-top"><strong>' +
          escapeHtml(entry.kind || "unknown event") + '</strong><time>' + escapeHtml(when) +
          '</time></div><code>' + escapeHtml(entry.planId || "Unknown plan") + '</code>' +
          (entry.message ? '<p>' + escapeHtml(entry.message) + '</p>' : '') +
          (entry.change && entry.change.target
            ? '<small>Target: ' + escapeHtml(entry.change.target) + '</small>'
            : '') +
          (entry.rollbackEntry && entry.rollbackEntry.target
            ? '<small>Rollback: ' + escapeHtml(entry.rollbackEntry.target) + '</small>'
            : '') +
          '</li>';
      }).join("")
    : '<li class="empty-state"><strong>No audit entries</strong>The backend returned an empty JSONL history. No transaction history is inferred.</li>';

  const diffSummary = diff
    ? '<div class="change-plan-status"><strong>Dry-run diff · ' + escapeHtml(diff.profile) +
      '</strong><span>Plan ' + escapeHtml(diff.planId) + ' · Generated ' +
      escapeHtml(new Date(Number(diff.generatedAtUnixMs)).toLocaleString()) + '</span></div>'
    : "";

  return '<section class="card change-control-panel">' +
    '<div class="card-header change-control-header"><div><h2 class="section-title">Change preview &amp; rollback journal</h2>' +
      '<p class="section-subtitle">Read-only preview from the guarded core executor. No changes are applied from this view.</p></div>' +
      '<div class="change-control-actions"><button class="button button-secondary" id="change-plan-import" type="button">Import plan JSON</button>' +
      '<button class="button button-secondary" id="change-control-refresh" type="button"' +
      (state.changeControlLoading || !state.changeControlPlan ? ' disabled' : '') + '>↻ Refresh</button></div></div>' +
    '<input id="change-plan-file" type="file" accept="application/json,.json" hidden>' +
    planStatus + planMalformedBanner + malformedBanner + errorBanner +
    (state.changeControlLoading ? '<div class="change-loading" role="status">Validating the plan and reading the recent audit journal…</div>' : '') +
    '<div class="change-preview-layout">' +
      '<section class="change-subpanel"><div class="change-subpanel-heading"><h3>Dry-run diff</h3>' +
        '<span class="pill">No writes</span></div>' + diffSummary +
        (diff ? '<div class="table-wrap change-table-wrap"><table class="data-table change-table"><thead><tr><th>Target</th><th>Operation</th><th>Before</th><th>After</th><th>Rationale</th></tr></thead><tbody>' +
          diffRows + '</tbody></table></div>'
          : '<div class="empty-state"><strong>Preview unavailable</strong>Import a valid pre-apply ChangePlan to ask the core validator for its actual before/after diff.</div>') +
      '</section>' +
      '<section class="change-subpanel"><div class="change-subpanel-heading"><h3>Recent JSONL audit</h3>' +
        '<span class="pill">' + audit.length + ' loaded</span></div>' +
        (snapshot || audit.length ? '<ol class="change-journal-list">' + auditRows + '</ol>'
          : '<div class="empty-state"><strong>Audit not queried yet</strong>The recent journal appears after a guarded Tier 1 action or a validated ChangePlan query.</div>') +
      '</section>' +
    '</div>' +
    '<p class="change-plan-footnote">Expected file: a serialized ChangePlan with a Stock profile, non-empty changes, and matching rollback entries captured before the plan timestamp. The core revalidates all safety rules, including IFEO and Winlogon denylists.</p>' +
    '</section>';
};


const renderTier1ActionControls = function () {
  const preview = state.tier1Preview;
  const entry = preview && preview.diff && Array.isArray(preview.diff.entries)
    ? preview.diff.entries[0]
    : null;
  const before = preview && preview.beforeValue !== null
    ? preview.beforeValue
    : "(value absent)";
  const after = preview && preview.afterValue !== null
    ? preview.afterValue
    : "(value absent)";

  const previewDetails = entry
    ? '<div class="change-plan-status"><strong>Show known file extensions · Tier 1</strong><span>' +
      escapeHtml(entry.target) + '</span></div>' +
      '<div class="stat-list"><div class="stat-item"><span>Captured before-value</span><strong>' +
      escapeHtml(before) + '</strong></div><div class="stat-item"><span>Proposed value</span><strong>' +
      escapeHtml(after) + '</strong></div></div>'
    : '<div class="empty-state"><strong>No action preview</strong>Capture a fresh Windows Stock snapshot to see the real current value and proposed change.</div>';

  const confirmation = state.tier1ConfirmAction
    ? '<div class="change-alert change-alert-malformed" role="alert"><strong>' +
      (state.tier1ConfirmAction === "apply" ? "Confirm this Windows setting change" : "Confirm rollback of the last Tier 1 action") +
      '</strong><p>' +
      (state.tier1ConfirmAction === "apply"
        ? "WinPulse will set the current user's Explorer HideFileExt value to 0. The backend will re-check that the current value still matches the preview and will append the pre-apply value to the audit journal."
        : "WinPulse will restore the exact HideFileExt value saved by the last completed, not-yet-rolled-back action. The backend will refuse if the current value has changed since that action.") +
      '</p><div class="change-control-actions">' +
      '<button class="button button-primary" id="tier1-confirm" type="button"' +
      (state.tier1ActionBusy ? ' disabled' : '') + '>' +
      (state.tier1ConfirmAction === "apply" ? "Confirm apply" : "Confirm rollback") +
      '</button><button class="button button-secondary" id="tier1-cancel" type="button"' +
      (state.tier1ActionBusy ? ' disabled' : '') + '>Cancel</button></div></div>'
    : "";

  const journalRecoveryNote = state.tier1ActionError &&
      /(invalid JSONL audit record|unterminated trailing record|audit JSONL journal)/i.test(state.tier1ActionError)
    ? '<p>The journal may be incomplete. Close WinPulse, preserve a copy of <code>audit/change-control.jsonl</code> outside the audit folder, restore a known-good backup, then reopen and verify HideFileExt before retrying.</p>'
    : "";

  const error = state.tier1ActionError
    ? '<div class="change-alert change-alert-error" role="alert"><strong>Tier 1 action failed.</strong><p>' +
      escapeHtml(state.tier1ActionError) + '</p>' + journalRecoveryNote + '</div>'
    : "";
  const message = state.tier1ActionMessage
    ? '<div class="info-banner" role="status"><span class="info-icon">✓</span><p>' +
      escapeHtml(state.tier1ActionMessage) + '</p></div>'
    : "";

  return '<section class="card change-control-panel">' +
    '<div class="card-header change-control-header"><div><h2 class="section-title">Tier 1 · File Explorer</h2>' +
      '<p class="section-subtitle">Show known file extensions for the current user. Preview first; applying and rollback require a separate confirmation.</p></div>' +
      '<div class="change-control-actions"><button class="button button-secondary" id="tier1-preview" type="button"' +
      (state.tier1ActionBusy ? ' disabled' : '') + '>Preview action</button>' +
      '<button class="button button-secondary" id="tier1-rollback-review" type="button"' +
      (state.tier1ActionBusy ? ' disabled' : '') + '>Rollback last action</button></div></div>' +
    previewDetails +
    (preview ? '<div class="change-control-actions"><button class="button button-primary" id="tier1-apply-review" type="button"' +
      (state.tier1ActionBusy ? ' disabled' : '') + '>Review &amp; apply</button></div>' : '') +
    (state.tier1ActionBusy ? '<div class="change-loading" role="status">Capturing and validating the Stock pre-apply snapshot…</div>' : '') +
    confirmation + error + message +
    '<p class="change-plan-footnote">Only HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced\\HideFileExt is eligible. The action cannot address IFEO, Winlogon, or arbitrary registry paths.</p>' +
    '</section>';
};

const renderTweaks = function () {
  return '<div class="grid three-column">' +
    '<article class="card risk-card"><span class="pill success">Tier 1</span><h3>Tier1Safe</h3><p>Low-risk, reversible changes. Each operation still requires an explicit review and a recovery point.</p></article>' +
    '<article class="card risk-card review"><span class="pill warning">Tier 2</span><h3>Tier2Review</h3><p>Changes that may affect user workflows or installed applications require additional review.</p></article>' +
    '<article class="card risk-card blocked"><span class="pill danger">Tier 3</span><h3>Tier3Blocked</h3><p>Protected system-critical targets are not eligible for optimization or automatic modification.</p></article>' +
    '</div>' +
    '<div class="grid section-grid">' +
      '<section class="card">' +
        '<h2 class="section-title">Protected targets</h2>' +
        '<p class="section-subtitle">The core hard-blocks these registry paths regardless of selected profile.</p>' +
        '<div class="key-value"><span>Image File Execution Options</span><code>HKLM\\…\\Image File Execution Options</code></div>' +
        '<div class="key-value"><span>Windows logon configuration</span><code>HKLM\\…\\Winlogon</code></div>' +
        '<div class="key-value"><span>Default install profile</span><code>InstallProfile::Stock</code></div>' +
      '</section>' +
      '<section class="card">' +
        '<h2 class="section-title">Mutation boundary</h2>' +
        '<div class="health-row"><div><strong>Tier 1 adapter</strong><small>Per-user Explorer file-extension preference</small></div><span class="pill success">Reversible</span></div>' +
        '<div class="health-row"><div><strong>Pre-apply snapshot</strong><small>Required before an adapter can execute</small></div><span class="pill warning">Mandatory</span></div>' +
        '<div class="health-row"><div><strong>Tier 3 targets</strong><small>IFEO and Winlogon remain hard-blocked</small></div><span class="pill danger">Blocked</span></div>' +
      '</section>' +
    '</div>' +
    renderTier1ActionControls() +
    renderChangeControlPanel() +
    infoBanner("<strong>Safety boundary.</strong> This view only validates and displays a real plan and its journal. Applying or rolling back a change still requires the guarded core adapter and its pre-apply Stock snapshot.");
};

function isMalformedChangeControlError(message) {
  return /(invalid JSONL audit record|invalid data|malformed (?:audit|diff|snapshot) entry|expected value at line|missing field|unknown variant|trailing characters|malformed snapshot response)/i.test(message);
}

function validateImportedChangePlan(candidate) {
  const isObject = function (value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  };
  if (!isObject(candidate)) throw new Error("The JSON root must be a ChangePlan object.");
  if (typeof candidate.id !== "string" || !candidate.id.trim()) throw new Error("ChangePlan.id must be a non-empty string.");
  if (candidate.profile !== "stock") throw new Error("ChangePlan.profile must be stock.");
  if (!Number.isSafeInteger(candidate.createdAtUnixMs) || candidate.createdAtUnixMs <= 0) {
    throw new Error("ChangePlan.createdAtUnixMs must be a positive integer timestamp.");
  }
  if (!Array.isArray(candidate.changes) || candidate.changes.length === 0) {
    throw new Error("ChangePlan.changes must contain at least one planned change.");
  }
  if (!isObject(candidate.rollback) || candidate.rollback.profile !== "stock") {
    throw new Error("ChangePlan.rollback must contain a Stock rollback snapshot.");
  }
  if (!Number.isSafeInteger(candidate.rollback.capturedAtUnixMs) ||
      candidate.rollback.capturedAtUnixMs <= 0 ||
      candidate.rollback.capturedAtUnixMs >= candidate.createdAtUnixMs) {
    throw new Error("The Stock rollback snapshot must have a valid timestamp before the plan.");
  }
  if (!Array.isArray(candidate.rollback.entries) || candidate.rollback.entries.length === 0) {
    throw new Error("The Stock rollback snapshot must include captured target values.");
  }
  candidate.changes.forEach(function (change, index) {
    if (!isObject(change) || typeof change.target !== "string" || !change.target.trim() ||
        typeof change.rationale !== "string" ||
        !(change.before === null || typeof change.before === "string") ||
        !(change.after === null || typeof change.after === "string")) {
      throw new Error("ChangePlan.changes[" + index + "] is malformed.");
    }
  });
  candidate.rollback.entries.forEach(function (entry, index) {
    if (!isObject(entry) || typeof entry.target !== "string" || !entry.target.trim() ||
        !(entry.value === null || typeof entry.value === "string")) {
      throw new Error("ChangePlan.rollback.entries[" + index + "] is malformed.");
    }
  });
  return candidate;
}

async function importChangePlanFile(file) {
  if (!file) return;
  state.changeControlPlanError = null;
  state.changeControlPlanMalformed = false;
  state.changeControlError = null;
  state.changeControlMalformedEntry = false;
  try {
    const parsed = JSON.parse(await file.text());
    state.changeControlPlan = validateImportedChangePlan(parsed);
    state.changeControlSnapshot = null;
    renderPage();
    await refreshChangeControl();
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    state.changeControlPlanError = message;
    state.changeControlPlanMalformed = true;
    state.changeControlSnapshot = null;
    if (state.page === "tweaks") renderPage();
  }
}

async function refreshChangeControl() {
  if (!state.changeControlPlan || state.changeControlPollActive) return;
  state.changeControlPollActive = true;
  state.changeControlLoading = true;
  state.changeControlError = null;
  state.changeControlMalformedEntry = false;
  if (state.page === "tweaks") renderPage();

  try {
    const result = await invoke("get_change_control_snapshot", {
      plan: state.changeControlPlan,
      recentLimit: 20
    });
    const isRecord = function (value) {
      return value !== null && typeof value === "object" && !Array.isArray(value);
    };
    if (!isRecord(result) || !isRecord(result.diff) ||
        typeof result.diff.planId !== "string" ||
        result.diff.profile !== "stock" ||
        !Number.isSafeInteger(result.diff.generatedAtUnixMs) ||
        !Array.isArray(result.diff.entries) ||
        !Array.isArray(result.recentAudit)) {
      throw new Error("The change-control command returned a malformed snapshot response.");
    }
    result.diff.entries.forEach(function (entry, index) {
      if (!isRecord(entry) || typeof entry.target !== "string" ||
          !["create", "update", "delete", "unchanged"].includes(entry.operation) ||
          !(entry.before === null || typeof entry.before === "string") ||
          !(entry.after === null || typeof entry.after === "string") ||
          typeof entry.rationale !== "string") {
        throw new Error("Malformed diff entry at index " + index + ".");
      }
    });
    const auditKinds = [
      "dry_run_ready", "mutation_started", "change_applied", "mutation_failed",
      "rollback_started", "rollback_applied", "rollback_failed", "completed"
    ];
    result.recentAudit.forEach(function (entry, index) {
      if (!isRecord(entry) || entry.schemaVersion !== 1 ||
          !Number.isSafeInteger(entry.timestampUnixMs) ||
          typeof entry.planId !== "string" || entry.profile !== "stock" ||
          !auditKinds.includes(entry.kind) ||
          !(entry.diff == null || isRecord(entry.diff)) ||
          !(entry.change == null || (isRecord(entry.change) && typeof entry.change.target === "string")) ||
          !(entry.rollbackEntry == null || (isRecord(entry.rollbackEntry) && typeof entry.rollbackEntry.target === "string")) ||
          !(entry.message == null || typeof entry.message === "string")) {
        throw new Error("Malformed audit entry at index " + index + ".");
      }
    });
    state.changeControlSnapshot = result;
    state.changeControlError = null;
    state.changeControlMalformedEntry = false;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    state.changeControlError = message;
    state.changeControlMalformedEntry = isMalformedChangeControlError(message);
    state.changeControlSnapshot = null;
  } finally {
    state.changeControlLoading = false;
    state.changeControlPollActive = false;
    if (state.page === "tweaks") renderPage();
  }
}


async function previewTier1Action() {
  if (state.tier1ActionBusy) return;
  state.tier1ActionBusy = true;
  state.tier1ActionError = null;
  state.tier1ActionMessage = null;
  state.tier1ConfirmAction = null;
  state.tier1Preview = null;
  if (state.page === "tweaks") renderPage();

  try {
    const result = await invoke("preview_tier1_action");
    if (!result || typeof result.planId !== "string" || !result.diff ||
        !Array.isArray(result.diff.entries) || result.diff.entries.length !== 1 ||
        result.diff.profile !== "stock" ||
        !(result.beforeValue === null || typeof result.beforeValue === "string") ||
        !(result.afterValue === null || typeof result.afterValue === "string")) {
      throw new Error("The Tier 1 preview command returned a malformed response.");
    }
    state.tier1Preview = result;
  } catch (error) {
    state.tier1ActionError = error instanceof Error ? error.message : String(error);
  } finally {
    state.tier1ActionBusy = false;
    if (state.page === "tweaks") renderPage();
  }
}

async function confirmTier1Action() {
  const action = state.tier1ConfirmAction;
  if (!action || state.tier1ActionBusy) return;
  if (action === "apply" && !state.tier1Preview) return;

  state.tier1ActionBusy = true;
  state.tier1ActionError = null;
  state.tier1ActionMessage = null;
  if (state.page === "tweaks") renderPage();

  try {
    const result = action === "apply"
      ? await invoke("apply_tier1_action", { expectedBefore: state.tier1Preview.beforeValue })
      : await invoke("rollback_last_action");
    if (!result || !result.report || !result.report.diff ||
        !Array.isArray(result.report.appliedTargets) || !Array.isArray(result.recentAudit)) {
      throw new Error("The Tier 1 action command returned a malformed result.");
    }
    state.tier1Audit = result.recentAudit;
    state.changeControlSnapshot = null;
    state.tier1ActionApplied = result.action === "applied" && result.report.appliedTargets.length > 0;
    state.tier1ActionMessage = result.action === "rolled_back"
      ? "The most recent eligible Tier 1 action was rolled back and recorded in the JSONL journal."
      : (result.report.appliedTargets.length
        ? "File Explorer will now show known file extensions. The pre-apply value is saved in the audit journal."
        : "File extensions were already shown. No registry write was needed.");
    state.tier1Preview = null;
    state.tier1ConfirmAction = null;
  } catch (error) {
    state.tier1ActionError = error instanceof Error ? error.message : String(error);
  } finally {
    state.tier1ActionBusy = false;
    if (state.page === "tweaks") renderPage();
  }
}

function bindTier1ActionControls() {
  const previewButton = document.getElementById("tier1-preview");
  const applyReviewButton = document.getElementById("tier1-apply-review");
  const rollbackReviewButton = document.getElementById("tier1-rollback-review");
  const confirmButton = document.getElementById("tier1-confirm");
  const cancelButton = document.getElementById("tier1-cancel");

  if (previewButton) previewButton.addEventListener("click", previewTier1Action);
  if (applyReviewButton) {
    applyReviewButton.addEventListener("click", function () {
      state.tier1ConfirmAction = "apply";
      state.tier1ActionError = null;
      renderPage();
    });
  }
  if (rollbackReviewButton) {
    rollbackReviewButton.addEventListener("click", function () {
      state.tier1ConfirmAction = "rollback";
      state.tier1ActionError = null;
      renderPage();
    });
  }
  if (confirmButton) confirmButton.addEventListener("click", confirmTier1Action);
  if (cancelButton) {
    cancelButton.addEventListener("click", function () {
      state.tier1ConfirmAction = null;
      renderPage();
    });
  }
}

const renderActivationValues = function () {
  const activation = state.activation;
  if (state.activationError) {
    return '<div class="empty-state"><strong>Activation inspection failed</strong>' + escapeHtml(state.activationError) + '</div>';
  }
  if (!activation) {
    return '<div class="empty-state"><strong>Waiting for inspection</strong>Windows activation values will appear after the worker completes.</div>';
  }
  if (!activation.isWindows) {
    return '<div class="empty-state"><strong>Windows-only inspection</strong>The current platform does not expose the Windows registry.</div>';
  }

  const subkeys = Array.isArray(activation.ifeoSubkeys) ? activation.ifeoSubkeys : [];
  const ifeoContent = subkeys.length
    ? '<ul class="list-clean">' + subkeys.map(function (key) { return '<li><code>' + escapeHtml(key) + '</code></li>'; }).join("") + '</ul>'
    : '<div class="empty-state"><strong>No IFEO subkeys reported</strong>The read-only registry query returned no child keys, or access was unavailable.</div>';

  return '<div class="stat-list">' +
    '<div class="key-value"><span>Winlogon Shell</span><code>' + escapeHtml(activation.winlogonShell || "Unavailable") + '</code></div>' +
    '<div class="key-value"><span>Winlogon Userinit</span><code>' + escapeHtml(activation.winlogonUserinit || "Unavailable") + '</code></div>' +
    '<div class="key-value"><span>IFEO entries reported</span><code>' + subkeys.length + '</code></div>' +
    '<div class="key-value"><span>Snapshot captured</span><code>' + new Date(activation.capturedAtUnixMs).toLocaleTimeString() + '</code></div>' +
    '</div><h3 class="section-title" style="margin-top:20px">IFEO child keys</h3>' + ifeoContent;
};

const renderServiceInventory = function () {
  if (state.servicesError) {
    return '<div class="error-banner"><strong>Service inventory unavailable</strong><span>' +
      escapeHtml(state.servicesError) + '</span><button class="button button-secondary" id="services-retry" type="button">Retry</button></div>';
  }
  if (state.servicesLoading && !state.services) {
    return '<div class="empty-state"><strong>Querying Service Control Manager</strong>Reading real Win32 service status and startup configuration.</div>';
  }
  if (!state.services) {
    return '<div class="empty-state"><strong>Service inventory not loaded</strong>Use Scan services to query the Windows Service Control Manager.</div>';
  }
  const records = Array.isArray(state.services.services) ? state.services.services : [];
  if (!records.length) {
    return '<div class="empty-state"><strong>No Win32 services were returned</strong>The provider returned an empty inventory for this host.</div>';
  }

  const rows = records.map(function (service) {
    const mode = service.startupMode || "";
    const canChange = service.canChangeStartup === true && service.isCritical !== true &&
      ["automatic", "manual", "disabled"].includes(mode) && !state.serviceActionBusy;
    const statusClass = String(service.state).toLowerCase() === "running" ? "pill success" : "pill";
    const modeText = service.isDelayedAutoStart ? "Automatic (Delayed)" : (mode ? mode.replace("_", " ") : "Unsupported / inaccessible");
    const control = canChange
      ? '<select class="service-mode-select" data-service-name="' + escapeHtml(service.name) +
        '" aria-label="Startup mode for ' + escapeHtml(service.displayName) + '">' +
        '<option value="automatic"' + (mode === "automatic" ? " selected" : "") + '>Automatic</option>' +
        '<option value="manual"' + (mode === "manual" ? " selected" : "") + '>Manual</option>' +
        '<option value="disabled"' + (mode === "disabled" ? " selected" : "") + '>Disabled</option></select>'
      : '<span class="pill ' + (service.isCritical ? "danger" : "warning") + '">' +
        (service.isCritical ? "Protected" : service.isDelayedAutoStart ? "Delayed start · Read-only" : mode ? "Read-only" : "Not configurable") + '</span>';
    return '<tr><td><strong>' + escapeHtml(service.displayName || service.name) + '</strong><small class="table-secondary">' +
      escapeHtml(service.name) + '</small></td><td><span class="pill ' + statusClass + '">' +
      escapeHtml(service.state) + '</span></td><td><span class="startup-mode-label">' + escapeHtml(modeText) +
      '</span></td><td>' + (service.isCritical ? '<span class="pill danger">Tier 3 blocked</span>' : control) +
      '</td></tr>';
  }).join("");

  const captured = state.services.capturedAtUnixMs
    ? new Date(state.services.capturedAtUnixMs).toLocaleTimeString()
    : "—";
  const dialog = state.servicePendingChange
    ? '<dialog class="service-confirm-dialog" id="service-confirm-dialog" aria-labelledby="service-confirm-title">' +
      '<div class="dialog-eyebrow">SERVICE CONFIGURATION</div>' +
      '<h2 id="service-confirm-title">Confirm startup-mode change</h2>' +
      '<p>You are changing the startup configuration for <strong>' +
      escapeHtml(state.servicePendingChange.displayName) + '</strong> (' +
      '<code>' + escapeHtml(state.servicePendingChange.name) + '</code>).</p>' +
      '<div class="dialog-change-row"><span>Current mode</span><strong>' +
      escapeHtml(state.servicePendingChange.beforeMode) + '</strong></div>' +
      '<div class="dialog-change-row"><span>Requested mode</span><strong>' +
      escapeHtml(state.servicePendingChange.requestedMode) + '</strong></div>' +
      '<p class="dialog-warning">WinPulse will not stop or start the service. The change is written through the Stock snapshot and JSONL rollback journal. Administrative access may be required.</p>' +
      '<div class="dialog-actions"><button class="button button-secondary" id="service-cancel" type="button">Cancel</button>' +
      '<button class="button button-primary" id="service-confirm" type="button"' +
      (state.serviceActionBusy ? ' disabled' : '') + '>' +
      (state.serviceActionBusy ? "Applying…" : "Confirm change") + '</button></div></dialog>'
    : "";
  const actionBanner = state.serviceActionError
    ? '<div class="error-banner"><strong>Service startup change failed</strong><span>' +
      escapeHtml(state.serviceActionError) +
      '</span><small>Any change already applied by the transaction was sent through guarded rollback. Refresh the live inventory and verify the resulting startup mode before retrying.</small></div>'
    : (state.serviceActionMessage
      ? '<div class="success-banner"><strong>Service configuration updated</strong><span>' +
        escapeHtml(state.serviceActionMessage) + '</span></div>'
      : "");

  return '<div class="service-inventory">' +
    '<div class="service-inventory-toolbar"><div><strong>' + records.length +
      ' services discovered</strong><small>Snapshot: ' + escapeHtml(captured) +
      ' · startup configuration only</small></div><button class="button button-secondary" id="services-refresh" type="button"' +
      (state.servicesLoading ? ' disabled' : '') + '>' +
      (state.servicesLoading ? "Scanning…" : "↻ Scan services") + '</button></div>' +
    actionBanner +
    (state.servicesLoading ? '<p class="scan-inline-status">Refreshing live Service Control Manager data…</p>' : '') +
    '<div class="table-wrap"><table class="data-table service-table"><thead><tr>' +
      '<th>Service</th><th>State</th><th>Startup</th><th>Control</th></tr></thead><tbody>' +
      rows + '</tbody></table></div>' +
    '<p class="section-subtitle service-footnote">Protected Windows services are hard-blocked in core validation. Delayed-start services, drivers, and services without a readable supported Win32 startup type remain read-only. Changing a startup mode does not stop or start a running service.</p>' +
    dialog + '</div>';
};

const renderStartup = function () {
  return '<div class="grid section-grid">' +
    '<section class="card"><div class="card-header"><h2 class="section-title">Shell activation snapshot</h2><button class="button button-secondary" id="activation-refresh" type="button">↻ Scan again</button></div>' +
      '<p class="section-subtitle">Read-only values queried from Winlogon and the IFEO root key.</p>' +
      renderActivationValues() +
    '</section>' +
    '<section class="card">' +
      '<h2 class="section-title">Startup safety boundary</h2>' +
      '<div class="health-row"><div><strong>Winlogon values</strong><small>Current shell and user-init command</small></div><span class="pill">Read-only</span></div>' +
      '<div class="health-row"><div><strong>IFEO subkeys</strong><small>Names only; no recursive value dump</small></div><span class="pill danger">Tier 3 blocked</span></div>' +
      '<div class="health-row"><div><strong>Critical services</strong><small>Defender, RPC, logon and core networking protections</small></div><span class="pill danger">Tier 3 blocked</span></div>' +
      '<p class="section-subtitle" style="margin:13px 0 0">Service edits capture a live Stock rollback value and append to the shared JSONL change journal. No service is stopped or started.</p>' +
    '</section>' +
    '</div>' +
    '<section class="card service-card"><div class="card-header"><h2 class="section-title">Windows services</h2><span class="pill">Live SCM inventory</span></div>' +
    '<p class="section-subtitle">Real Service Control Manager data. Startup-mode changes are explicit, reversible configuration changes; they may require an elevated WinPulse session.</p>' +
    renderServiceInventory() + '</section>' +
    infoBanner("<strong>Safety boundary.</strong> Winlogon and IFEO remain read-only. Critical services and drivers are not eligible for startup-mode changes."); 
};

const renderCleanup = function () {
  const telemetry = state.telemetry;
  const free = telemetry ? number(telemetry.diskFreeGib, 2) : "—";
  const total = telemetry ? number(telemetry.diskTotalGib, 2) : "—";
  const used = telemetry ? number(Math.max(0, telemetry.diskTotalGib - telemetry.diskFreeGib), 2) : "—";
  const freePercent = diskPercentFree();

  return '<div class="grid two-column">' +
    '<section class="card">' +
      '<div class="card-header"><h2 class="section-title">Mounted storage overview</h2><span class="pill">Volume telemetry</span></div>' +
      '<div class="metric-value"><strong data-value="disk-cleanup-free">' + free + '</strong><span>GiB free</span></div>' +
      '<div class="progress-track"><span class="progress-fill" data-progress="disk-cleanup" style="width:' + freePercent + '%"></span></div>' +
      '<div class="stat-list" style="margin-top:16px">' +
        '<div class="stat-item"><span>Total capacity</span><strong data-value="disk-cleanup-total">' + total + ' GiB</strong></div>' +
        '<div class="stat-item"><span>Used capacity</span><strong data-value="disk-cleanup-used">' + used + ' GiB</strong></div>' +
        '<div class="stat-item"><span>Free capacity</span><strong data-value="disk-cleanup-free-row">' + free + ' GiB</strong></div>' +
      '</div>' +
    '</section>' +
    '<section class="card">' +
      '<h2 class="section-title">Scan temporary files &amp; caches</h2>' +
      '<p class="section-subtitle">Measures logical file lengths in known user and Windows temp/cache folders; this is not allocated-cluster or reclaimable-space accounting. The scan is bounded and read-only.</p>' +
      '<button class="button button-primary" id="storage-scan" type="button"' + (state.storageLoading ? ' disabled' : '') + '>' +
        (state.storageLoading ? "Scanning folders…" : "⌕ Scan directories &amp; cache") + '</button>' +
      '<div class="health-row"><div><strong>Files are only measured</strong><small>No file content is opened or deleted</small></div><span class="pill success">Dry run</span></div>' +
      '<div class="health-row"><div><strong>Reparse points are skipped</strong><small>Symbolic links and junctions are not followed</small></div><span class="pill">Bounded</span></div>' +
    '</section>' +
    '</div>' +
    '<section class="card storage-results-card"><div class="card-header"><h2 class="section-title">Directory size breakdown</h2><span class="pill">Read-only result</span></div>' +
    (state.storageLoading ? '<div class="empty-state"><strong>Scanning approved locations…</strong>Walking at most 50,000 entries per location and eight directory levels.</div>' : '') +
    renderStorageBreakdown() + '</section>' +
    infoBanner("<strong>Analysis only.</strong> The scan calculates file sizes and reports inaccessible or skipped locations. No cleanup, deletion, recycle-bin emptying or temp-file removal is performed.");
};

const renderStorageBreakdown = function () {
  if (state.storageError) {
    return '<div class="error-banner"><strong>Storage scan failed</strong><span>' +
      escapeHtml(state.storageError) + '</span><button class="button button-secondary" id="storage-retry" type="button">Retry scan</button></div>';
  }
  if (!state.storageScan) {
    return '<div class="empty-state"><strong>No directory scan has run</strong>Scan user temporary folders and known Windows cache locations to measure logical file lengths, not allocated disk clusters. This is a dry run.</div>';
  }

  const result = state.storageScan;
  const roots = Array.isArray(result.roots) ? result.roots : [];
  const rootRows = roots.map(function (root) {
    return '<tr><td><strong>' + escapeHtml(root.category) + '</strong><small class="table-secondary">' +
      escapeHtml(root.path) + '</small></td><td><strong>' + formatBytes(root.bytes) +
      '</strong></td><td>' + number(root.filesScanned) + '</td><td>' +
      number(root.directoriesScanned) + '</td><td>' +
      (root.truncated ? '<span class="pill warning">Partial</span>' : '<span class="pill success">Complete</span>') +
      '</td></tr>';
  }).join("");
  const warnings = Array.isArray(result.warnings) ? result.warnings : [];
  const warningBlock = warnings.length
    ? '<div class="warning-banner"><strong>Some locations could not be fully inspected</strong><ul class="warning-list">' +
      warnings.slice(0, 12).map(function (warning) { return '<li>' + escapeHtml(warning) + '</li>'; }).join("") +
      (warnings.length > 12 ? '<li>…and ' + (warnings.length - 12) + ' additional warnings.</li>' : '') +
      '</ul></div>'
    : "";
  const captured = result.capturedAtUnixMs
    ? new Date(result.capturedAtUnixMs).toLocaleTimeString()
    : "—";
  return '<div class="storage-summary-grid">' +
    '<div class="storage-summary"><small>Measured data</small><strong>' + formatBytes(result.totalBytes) + '</strong></div>' +
    '<div class="storage-summary"><small>Files inspected</small><strong>' + number(result.filesScanned) + '</strong></div>' +
    '<div class="storage-summary"><small>Directories inspected</small><strong>' + number(result.directoriesScanned) + '</strong></div>' +
    '<div class="storage-summary"><small>Captured</small><strong>' + escapeHtml(captured) + '</strong></div>' +
    '</div>' +
    (result.truncated ? '<div class="warning-banner"><strong>Scan was bounded and is incomplete.</strong> The scan hit its depth or entry safety limit; values shown are a lower-bound measurement.</div>' : '') +
    '<div class="table-wrap"><table class="data-table storage-table"><thead><tr><th>Location</th><th>Size</th><th>Files</th><th>Directories</th><th>Coverage</th></tr></thead><tbody>' +
      (rootRows || '<tr><td colspan="5">No available cache or temporary folders were found.</td></tr>') +
      '</tbody></table></div>' + warningBlock;
};

const renderMemory = function () {
  const telemetry = state.telemetry;
  const used = telemetry ? number(telemetry.ramUsedMib) : "—";
  const total = telemetry ? number(telemetry.ramTotalMib) : "—";
  const ratio = ramPercent();

  return '<div class="grid two-column">' +
    '<section class="card">' +
      '<div class="card-header"><h2 class="section-title">Physical memory</h2><span class="pill">Live telemetry</span></div>' +
      '<div class="metric-value"><strong data-value="memory-used">' + used + '</strong><span>MiB used</span></div>' +
      '<div class="progress-track"><span class="progress-fill" data-progress="memory" style="width:' + ratio + '%"></span></div>' +
      '<div class="stat-list" style="margin-top:17px">' +
        '<div class="stat-item"><span>Installed RAM</span><strong data-value="memory-total">' + total + ' MiB</strong></div>' +
        '<div class="stat-item"><span>Usage</span><strong data-value="memory-percent">' + (telemetry ? number(ratio, 1) + "%" : "—") + '</strong></div>' +
      '</div>' +
    '</section>' +
    '<section class="card">' +
      '<h2 class="section-title">Memory management policy</h2>' +
      '<div class="health-row"><div><strong>Working-set trimming</strong><small>Not invoked</small></div><span class="pill success">Safe</span></div>' +
      '<div class="health-row"><div><strong>Standby-list clearing</strong><small>Not invoked</small></div><span class="pill success">Safe</span></div>' +
      '<div class="health-row"><div><strong>Memory telemetry</strong><small>Read-only system counters</small></div><span class="pill">Enabled</span></div>' +
      '<p class="section-subtitle" style="margin:13px 0 0">Windows manages cache and standby memory. WinPulse reports physical usage without forcing cache eviction.</p>' +
    '</section>' +
    '</div>' +
    infoBanner("<strong>Reporting, not trimming.</strong> This backend deliberately exposes no memory-cleaning command. A high percentage alone is not proof that standby memory should be cleared.");
};

const renderDebloater = function () {
  return '<div class="grid section-grid">' +
    '<section class="card">' +
      '<h2 class="section-title">Winget command builder</h2>' +
      '<p class="section-subtitle">Create a command for review and copy it to your clipboard. WinPulse does not execute package commands.</p>' +
      '<label class="field-label" for="package-id">Package identifier</label>' +
      '<input class="text-input" id="package-id" type="text" placeholder="Example: Microsoft.PowerToys" autocomplete="off" spellcheck="false">' +
      '<div class="input-row">' +
        '<button class="button button-secondary" id="winget-list" type="button">Copy winget list</button>' +
        '<button class="button button-primary" id="winget-uninstall" type="button">Build uninstall command</button>' +
      '</div>' +
      '<div class="code-box" style="margin-top:16px"><code id="winget-command">winget list</code><button class="button button-secondary" id="copy-command" type="button">Copy</button></div>' +
    '</section>' +
    '<section class="card">' +
      '<h2 class="section-title">Package safety checklist</h2>' +
      '<ul class="list-clean">' +
        '<li>Review the exact package ID and publisher before uninstalling.</li>' +
        '<li>Check dependencies and whether the package is required by Windows.</li>' +
        '<li>Prefer Windows Settings for system components and protected apps.</li>' +
        '<li>Use a restore point or a product-specific recovery method before removal.</li>' +
      '</ul>' +
      '<div class="health-row" style="margin-top:12px"><div><strong>Winget detection</strong><small>No process execution is exposed by this backend</small></div><span class="pill warning">Not queried</span></div>' +
    '</section>' +
    '</div>' +
    infoBanner("<strong>Nothing is uninstalled.</strong> The builder copies a command only. Package inventory, package removal and Windows component debloating are outside the current read-only IPC contract.");
};

const renderPage = function () {
  const meta = pageMeta[state.page];
  document.getElementById("page-eyebrow").textContent = meta.eyebrow;
  document.getElementById("page-title").textContent = meta.title;
  document.getElementById("page-description").textContent = meta.description;

  const body = {
    dashboard: renderDashboard,
    tweaks: renderTweaks,
    startup: renderStartup,
    cleanup: renderCleanup,
    memory: renderMemory,
    debloater: renderDebloater
  }[state.page]();

  document.getElementById("page-body").innerHTML = body;
  bindPageControls();
};

const updateLiveValues = function () {
  if (state.telemetry) {
    const values = {
      cpu: number(state.telemetry.cpuPercent, 1),
      ram: number(state.telemetry.ramUsedMib),
      "ram-total": number(state.telemetry.ramTotalMib),
      disk: number(state.telemetry.diskFreeGib, 1),
      "disk-cleanup-free": number(state.telemetry.diskFreeGib, 2),
      "disk-cleanup-total": number(state.telemetry.diskTotalGib, 2) + " GiB",
      "disk-cleanup-used": number(Math.max(0, state.telemetry.diskTotalGib - state.telemetry.diskFreeGib), 2) + " GiB",
      "disk-cleanup-free-row": number(state.telemetry.diskFreeGib, 2) + " GiB",
      "memory-used": number(state.telemetry.ramUsedMib),
      "memory-total": number(state.telemetry.ramTotalMib) + " MiB",
      "memory-percent": number(ramPercent(), 1) + "%"
    };

    Object.keys(values).forEach(function (key) {
      document.querySelectorAll('[data-value="' + key + '"]').forEach(function (element) {
        element.textContent = values[key];
      });
    });

    const fills = {
      cpu: state.telemetry.cpuPercent,
      ram: ramPercent(),
      disk: diskPercentFree(),
      "disk-cleanup": diskPercentFree(),
      memory: ramPercent()
    };
    Object.keys(fills).forEach(function (key) {
      document.querySelectorAll('[data-progress="' + key + '"]').forEach(function (element) {
        element.style.width = percent(fills[key]) + "%";
      });
    });
  }
};

function scheduleTelemetryPoll() {
  window.clearTimeout(telemetryTimer);
  telemetryTimer = window.setTimeout(refreshTelemetry, POLL_INTERVALS.telemetry);
}

function scheduleActivationPoll() {
  window.clearTimeout(activationTimer);
  if (state.page !== "startup") return;
  activationTimer = window.setTimeout(refreshActivation, POLL_INTERVALS.activation);
}

function stopActivationPolling() {
  window.clearTimeout(activationTimer);
  activationTimer = null;
}

async function refreshTelemetry() {
  if (state.telemetryPollActive) {
    scheduleTelemetryPoll();
    return;
  }
  state.telemetryPollActive = true;

  try {
    const hadTelemetry = state.telemetry !== null;
    const hadError = state.telemetryError !== null;
    state.telemetry = await invoke("get_telemetry");
    state.telemetryError = null;
    state.bridgeReady = true;
    setConnectionStatus("System telemetry connected", "");

    if (state.page === "dashboard" && (!hadTelemetry || hadError)) renderPage();
    else updateLiveValues();
  } catch (error) {
    const previousError = state.telemetryError;
    state.telemetryError = error instanceof Error ? error.message : String(error);
    state.bridgeReady = false;
    setConnectionStatus("Telemetry unavailable", "offline");
    if (state.page === "dashboard" && previousError !== state.telemetryError) renderPage();
  } finally {
    state.telemetryPollActive = false;
    scheduleTelemetryPoll();
  }
}

async function refreshServices() {
  if (state.servicesLoading) return;
  state.servicesLoading = true;
  state.servicesError = null;
  if (state.page === "startup") renderPage();

  try {
    const result = await invoke("list_services_and_startup");
    if (!result || !Array.isArray(result.services) ||
        !Number.isSafeInteger(result.capturedAtUnixMs) ||
        result.services.some(function (service) {
          return !service || typeof service.name !== "string" ||
            typeof service.displayName !== "string" || typeof service.state !== "string" ||
            !(service.startupMode === null || ["automatic", "manual", "disabled"].includes(service.startupMode)) ||
            typeof service.isDelayedAutoStart !== "boolean" || typeof service.isCritical !== "boolean" || typeof service.canChangeStartup !== "boolean";
        })) {
      throw new Error("The Service Control Manager returned a malformed inventory response.");
    }
    state.services = result;
  } catch (error) {
    state.servicesError = error instanceof Error ? error.message : String(error);
  } finally {
    state.servicesLoading = false;
    if (state.page === "startup") renderPage();
  }
}

async function confirmServiceStartupChange() {
  const pending = state.servicePendingChange;
  if (!pending || state.serviceActionBusy) return;

  state.serviceActionBusy = true;
  state.serviceActionError = null;
  state.serviceActionMessage = null;
  if (state.page === "startup") renderPage();

  try {
    const result = await invoke("set_service_startup_mode", {
      serviceName: pending.name,
      startupMode: pending.requestedMode
    });
    if (!result || result.action !== "service_startup_updated" || !result.report ||
        !result.report.diff || result.report.diff.profile !== "stock" ||
        !Array.isArray(result.report.appliedTargets) ||
        !Array.isArray(result.recentAudit)) {
      throw new Error("The service startup command returned a malformed transaction result.");
    }
    state.serviceActionMessage = result.report.appliedTargets.length
      ? pending.displayName + " startup mode is now " + pending.requestedMode +
        ". The previous mode is saved in the Stock rollback journal."
      : pending.displayName + " was already configured as " + pending.requestedMode + "; no service configuration write was needed.";
    state.servicePendingChange = null;
  } catch (error) {
    state.serviceActionError = error instanceof Error ? error.message : String(error);
    state.servicePendingChange = null;
  } finally {
    state.serviceActionBusy = false;
    await refreshServices();
    if (state.page === "startup") renderPage();
  }
}

async function scanStorageBreakdown() {
  if (state.storageLoading) return;
  state.storageLoading = true;
  state.storageError = null;
  if (state.page === "cleanup") renderPage();

  try {
    const result = await invoke("scan_storage_breakdown");
    if (!result || result.dryRun !== true || !Array.isArray(result.roots) ||
        !Number.isSafeInteger(result.capturedAtUnixMs) ||
        !Number.isSafeInteger(result.totalBytes) ||
        !Number.isSafeInteger(result.filesScanned) ||
        !Number.isSafeInteger(result.directoriesScanned) ||
        typeof result.truncated !== "boolean" ||
        result.roots.some(function (root) {
          return !root || typeof root.category !== "string" || typeof root.path !== "string" ||
            !Number.isSafeInteger(root.bytes) || !Number.isSafeInteger(root.filesScanned) ||
            !Number.isSafeInteger(root.directoriesScanned) || typeof root.truncated !== "boolean" ||
            !Array.isArray(root.warnings);
        })) {
      throw new Error("The storage provider returned a malformed dry-run breakdown.");
    }
    state.storageScan = result;
  } catch (error) {
    state.storageError = error instanceof Error ? error.message : String(error);
  } finally {
    state.storageLoading = false;
    if (state.page === "cleanup") renderPage();
  }
}

async function refreshActivation() {
  if (state.page !== "startup") return;
  if (state.activationPollActive) {
    scheduleActivationPoll();
    return;
  }
  state.activationPollActive = true;

  try {
    state.activation = await invoke("get_activation_snapshot");
    state.activationError = null;
    state.bridgeReady = true;
    if (state.page === "startup") renderPage();
  } catch (error) {
    state.activationError = error instanceof Error ? error.message : String(error);
    if (state.page === "startup") renderPage();
  } finally {
    state.activationPollActive = false;
    scheduleActivationPoll();
  }
}

function bindServiceControls() {
  const refreshButton = document.getElementById("services-refresh");
  const retryButton = document.getElementById("services-retry");
  const confirmButton = document.getElementById("service-confirm");
  const cancelButton = document.getElementById("service-cancel");
  const dialog = document.getElementById("service-confirm-dialog");

  if (refreshButton) refreshButton.addEventListener("click", refreshServices);
  if (retryButton) retryButton.addEventListener("click", refreshServices);
  document.querySelectorAll(".service-mode-select").forEach(function (select) {
    select.addEventListener("change", function () {
      const service = (state.services?.services || []).find(function (entry) {
        return entry.name === select.dataset.serviceName;
      });
      const requestedMode = select.value;
      if (!service || !service.canChangeStartup || service.isCritical ||
          requestedMode === service.startupMode ||
          !["automatic", "manual", "disabled"].includes(requestedMode)) {
        renderPage();
        return;
      }
      state.servicePendingChange = {
        name: service.name,
        displayName: service.displayName,
        beforeMode: service.startupMode,
        requestedMode
      };
      renderPage();
    });
  });
  if (dialog && typeof dialog.showModal === "function" && !dialog.open) dialog.showModal();
  if (confirmButton) confirmButton.addEventListener("click", confirmServiceStartupChange);
  if (cancelButton) {
    cancelButton.addEventListener("click", function () {
      state.servicePendingChange = null;
      renderPage();
    });
  }
  if (dialog) {
    dialog.addEventListener("close", function () {
      if (state.servicePendingChange && !state.serviceActionBusy) {
        state.servicePendingChange = null;
        if (state.page === "startup") renderPage();
      }
    });
  }
}

function bindStorageControls() {
  const scanButton = document.getElementById("storage-scan");
  const retryButton = document.getElementById("storage-retry");
  if (scanButton) scanButton.addEventListener("click", scanStorageBreakdown);
  if (retryButton) retryButton.addEventListener("click", scanStorageBreakdown);
}

function bindPageControls() {
  bindTier1ActionControls();
  bindServiceControls();
  bindStorageControls();
  const refreshActivationButton = document.getElementById("activation-refresh");
  if (refreshActivationButton) refreshActivationButton.addEventListener("click", refreshActivation);

  const telemetryRetryButton = document.getElementById("telemetry-retry");
  if (telemetryRetryButton) telemetryRetryButton.addEventListener("click", refreshTelemetry);

  const changePlanImportButton = document.getElementById("change-plan-import");
  const changePlanFile = document.getElementById("change-plan-file");
  const changeControlRefreshButton = document.getElementById("change-control-refresh");
  const changeControlRetryButton = document.getElementById("change-control-retry");
  if (changePlanImportButton && changePlanFile) {
    changePlanImportButton.addEventListener("click", function () { changePlanFile.click(); });
    changePlanFile.addEventListener("change", function (event) {
      const file = event.target.files && event.target.files[0];
      importChangePlanFile(file);
      event.target.value = "";
    });
  }
  if (changeControlRefreshButton) {
    changeControlRefreshButton.addEventListener("click", refreshChangeControl);
  }
  if (changeControlRetryButton) {
    changeControlRetryButton.addEventListener("click", refreshChangeControl);
  }

  const listButton = document.getElementById("winget-list");
  const uninstallButton = document.getElementById("winget-uninstall");
  const copyButton = document.getElementById("copy-command");
  const commandOutput = document.getElementById("winget-command");
  const packageInput = document.getElementById("package-id");

  if (listButton && commandOutput) {
    listButton.addEventListener("click", function () {
      commandOutput.textContent = "winget list";
      copyText("winget list", "winget list copied");
    });
  }
  if (uninstallButton && commandOutput && packageInput) {
    uninstallButton.addEventListener("click", function () {
      const packageId = packageInput.value.trim();
      if (!/^[A-Za-z0-9][A-Za-z0-9._-]{1,127}$/.test(packageId)) {
        showToast("Enter a valid package ID first.");
        packageInput.focus();
        return;
      }
      const command = 'winget uninstall --id "' + packageId + '"';
      commandOutput.textContent = command;
    });
  }
  if (copyButton && commandOutput) {
    copyButton.addEventListener("click", function () {
      copyText(commandOutput.textContent, "Command copied to clipboard");
    });
  }
}

async function copyText(value, successMessage) {
  try {
    await navigator.clipboard.writeText(value);
    showToast(successMessage);
  } catch (_) {
    showToast("Clipboard access is unavailable in this window.");
  }
}

function changePage(page) {
  if (!pageMeta[page]) return;
  state.page = page;
  document.querySelectorAll(".nav-item").forEach(function (item) {
    const active = item.dataset.page === page;
    item.classList.toggle("active", active);
    if (active) item.setAttribute("aria-current", "page");
    else item.removeAttribute("aria-current");
  });
  renderPage();
  if (page === "startup") {
    refreshActivation();
    refreshServices();
  } else stopActivationPolling();
  if (page === "tweaks" && state.changeControlPlan) refreshChangeControl();
}

function normalizePreferences(candidate) {
  const value = candidate && typeof candidate === "object" ? candidate : {};
  const radius = Number(value.radius);
  return {
    theme: value.theme === "nordic" ? "nordic" : "dark",
    accent: ["mint", "blue", "violet", "amber", "custom"].includes(value.accent) ? value.accent : "mint",
    density: value.density === "compact" ? "compact" : "comfortable",
    customAccent: /^#[0-9a-fA-F]{6}$/.test(value.customAccent || "") ? value.customAccent : "#83d7bc",
    radius: Number.isFinite(radius) ? Math.max(8, Math.min(28, Math.round(radius))) : 16
  };
}

function loadPreferences() {
  try {
    state.preferences = normalizePreferences(JSON.parse(localStorage.getItem("winpulse.preferences") || "{}"));
  } catch (_) {
    state.preferences = normalizePreferences({});
  }
}

function accentTextColor(hex) {
  const value = hex.replace("#", "");
  const channels = [0, 2, 4].map(function (offset) {
    const channel = parseInt(value.slice(offset, offset + 2), 16) / 255;
    return channel <= 0.04045 ? channel / 12.92 : Math.pow((channel + 0.055) / 1.055, 2.4);
  });
  const luminance = (0.2126 * channels[0]) + (0.7152 * channels[1]) + (0.0722 * channels[2]);
  return luminance > 0.48 ? "#14202a" : "#ffffff";
}

function applyPreferences() {
  state.preferences = normalizePreferences(state.preferences);
  const root = document.documentElement;
  root.dataset.theme = state.preferences.theme;
  root.dataset.accent = state.preferences.accent;
  root.dataset.density = state.preferences.density;
  root.style.setProperty("--radius-custom", state.preferences.radius + "px");

  if (state.preferences.accent === "custom") {
    const custom = state.preferences.customAccent;
    root.style.setProperty("--accent", custom);
    root.style.setProperty("--accent-strong", "color-mix(in srgb, " + custom + " 82%, white)");
    root.style.setProperty("--accent-soft", "color-mix(in srgb, " + custom + " 15%, transparent)");
    root.style.setProperty("--accent-contrast", accentTextColor(custom));
  } else {
    ["--accent", "--accent-strong", "--accent-soft", "--accent-contrast"].forEach(function (token) {
      root.style.removeProperty(token);
    });
  }

  document.getElementById("theme-select").value = state.preferences.theme;
  document.getElementById("accent-select").value = state.preferences.accent;
  document.getElementById("custom-accent").value = state.preferences.customAccent;
  document.getElementById("custom-accent").disabled = state.preferences.accent !== "custom";
  document.getElementById("radius-range").value = String(state.preferences.radius);
  document.getElementById("radius-value").textContent = state.preferences.radius + "px";
  document.getElementById("density-toggle").checked = state.preferences.density === "compact";

  try {
    localStorage.setItem("winpulse.preferences", JSON.stringify(state.preferences));
  } catch (_) {
    // The shell remains functional when browser storage is unavailable.
  }
}

function exportTheme() {
  const payload = {
    schemaVersion: 1,
    product: "WinPulse",
    preferences: state.preferences
  };
  const blob = new Blob([JSON.stringify(payload, null, 2)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = "winpulse-theme.json";
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
  showToast("Theme exported as JSON.");
}

async function importThemeFile(file) {
  if (!file) return;
  try {
    const payload = JSON.parse(await file.text());
    if (!payload || payload.schemaVersion !== 1 || !payload.preferences) {
      throw new Error("Unsupported theme file. Expected WinPulse theme schema version 1.");
    }
    state.preferences = normalizePreferences(payload.preferences);
    applyPreferences();
    showToast("Theme imported successfully.");
  } catch (error) {
    showToast(error instanceof Error ? error.message : "Could not import theme JSON.");
  }
}

function getCommandItems() {
  return [
    { label: "Open Dashboard", detail: "Tab · System overview", keywords: "home overview", run: function () { changePage("dashboard"); } },
    { label: "Open Tweaks & Rollback", detail: "Tab · Safety and recovery", keywords: "changes restore backup", run: function () { changePage("tweaks"); } },
    { label: "Open Startup & Services", detail: "Tab · Shell activation inspection", keywords: "winlogon ifeo startup services", run: function () { changePage("startup"); } },
    { label: "Open Disk Cleanup", detail: "Tab · Storage overview", keywords: "disk storage cleanup", run: function () { changePage("cleanup"); } },
    { label: "Open Memory", detail: "Tab · Physical RAM telemetry", keywords: "ram usage memory", run: function () { changePage("memory"); } },
    { label: "Open Debloater / Winget", detail: "Tab · Package command builder", keywords: "apps packages uninstall", run: function () { changePage("debloater"); } },
    { label: "Refresh system telemetry", detail: "Action · Read-only CPU, RAM and disk scan", keywords: "reload scan cpu ram", run: function () { refreshTelemetry(); } },
    { label: "Inspect shell activation", detail: "Action · Read-only Winlogon and IFEO scan", keywords: "registry winlogon ifeo", run: function () { changePage("startup"); } },
    { label: "Export appearance JSON", detail: "Action · Save theme and layout settings", keywords: "theme backup export", run: exportTheme },
    { label: "Import appearance JSON", detail: "Action · Load a WinPulse theme file", keywords: "theme restore import", run: function () { document.getElementById("theme-import-file").click(); } }
  ];
}

function renderCommandResults() {
  const query = document.getElementById("command-search").value.trim().toLowerCase();
  state.commandResults = getCommandItems().filter(function (item) {
    return (item.label + " " + item.detail + " " + item.keywords).toLowerCase().includes(query);
  });
  state.commandSelection = Math.min(state.commandSelection, Math.max(0, state.commandResults.length - 1));
  const results = document.getElementById("command-results");
  if (!state.commandResults.length) {
    results.innerHTML = '<div class="command-empty">No matching tabs or actions.</div>';
    return;
  }
  results.innerHTML = state.commandResults.map(function (item, index) {
    return '<button class="command-result' + (index === state.commandSelection ? ' selected' : '') + '" type="button" role="option" aria-selected="' + (index === state.commandSelection) + '" data-command-index="' + index + '"><span>' + escapeHtml(item.label) + '</span><small>' + escapeHtml(item.detail) + '</small></button>';
  }).join("");
}

function openCommandPalette() {
  const overlay = document.getElementById("command-overlay");
  overlay.hidden = false;
  document.getElementById("command-search").value = "";
  state.commandSelection = 0;
  renderCommandResults();
  document.getElementById("command-search").focus();
}

function closeCommandPalette() {
  document.getElementById("command-overlay").hidden = true;
  document.getElementById("command-open").focus();
}

function runSelectedCommand() {
  const item = state.commandResults[state.commandSelection];
  if (!item) return;
  closeCommandPalette();
  item.run();
}

function bindCommandPalette() {
  const overlay = document.getElementById("command-overlay");
  const search = document.getElementById("command-search");
  document.getElementById("command-open").addEventListener("click", openCommandPalette);
  document.getElementById("command-results").addEventListener("click", function (event) {
    const button = event.target.closest("[data-command-index]");
    if (!button) return;
    state.commandSelection = Number(button.dataset.commandIndex);
    runSelectedCommand();
  });
  search.addEventListener("input", function () {
    state.commandSelection = 0;
    renderCommandResults();
  });
  overlay.addEventListener("click", function (event) {
    if (event.target === overlay) closeCommandPalette();
  });
  document.addEventListener("keydown", function (event) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      if (overlay.hidden) openCommandPalette();
      else closeCommandPalette();
      return;
    }
    if (overlay.hidden) return;
    if (event.key === "Escape") {
      event.preventDefault();
      closeCommandPalette();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const count = state.commandResults.length;
      if (count) {
        const delta = event.key === "ArrowDown" ? 1 : -1;
        state.commandSelection = (state.commandSelection + delta + count) % count;
        renderCommandResults();
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      runSelectedCommand();
    }
  });
}

function bindShellControls() {
  document.getElementById("navigation").addEventListener("click", function (event) {
    const button = event.target.closest("[data-page]");
    if (button) changePage(button.dataset.page);
  });
  document.querySelector("[data-page-link='dashboard']").addEventListener("click", function (event) {
    event.preventDefault();
    changePage("dashboard");
  });
  document.getElementById("refresh-now").addEventListener("click", function () {
    refreshTelemetry();
    if (state.page === "startup") refreshActivation();
    if (state.page === "tweaks" && state.changeControlPlan) refreshChangeControl();
  });
  document.getElementById("theme-select").addEventListener("change", function (event) {
    state.preferences.theme = event.target.value;
    applyPreferences();
  });
  document.getElementById("accent-select").addEventListener("change", function (event) {
    state.preferences.accent = event.target.value;
    applyPreferences();
  });
  document.getElementById("custom-accent").addEventListener("input", function (event) {
    state.preferences.accent = "custom";
    state.preferences.customAccent = event.target.value;
    applyPreferences();
  });
  document.getElementById("radius-range").addEventListener("input", function (event) {
    state.preferences.radius = Number(event.target.value);
    applyPreferences();
  });
  document.getElementById("density-toggle").addEventListener("change", function (event) {
    state.preferences.density = event.target.checked ? "compact" : "comfortable";
    applyPreferences();
  });
  document.getElementById("theme-export").addEventListener("click", exportTheme);
  document.getElementById("theme-import").addEventListener("click", function () {
    document.getElementById("theme-import-file").click();
  });
  document.getElementById("theme-import-file").addEventListener("change", function (event) {
    const file = event.target.files && event.target.files[0];
    importThemeFile(file);
    event.target.value = "";
  });
}

loadPreferences();
applyPreferences();
bindShellControls();
bindCommandPalette();
renderPage();
refreshTelemetry();
