const state = {
  page: "dashboard",
  telemetry: null,
  telemetryError: null,
  activation: null,
  activationError: null,
  bridgeReady: false,
  telemetryPollActive: false,
  activationPollActive: false,
  preferences: {
    theme: "dark",
    accent: "mint",
    density: "comfortable"
  }
};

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
    description: "Inspect Windows shell activation values and protected IFEO entries."
  },
  cleanup: {
    eyebrow: "STORAGE",
    title: "Disk Cleanup",
    description: "Review mounted-volume capacity before planning a cleanup."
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

const invoke = async function (command) {
  const tauriInvoke = window.__TAURI__?.core?.invoke;
  if (typeof tauriInvoke !== "function") {
    throw new Error("The Tauri API is unavailable. Check app.withGlobalTauri.");
  }
  return tauriInvoke(command);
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
  return '<article class="card">' +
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
    (state.telemetryError ? infoBanner("<strong>Telemetry unavailable.</strong> " + escapeHtml(state.telemetryError)) : infoBanner("<strong>Read-only by design.</strong> This shell gathers telemetry and inspects activation state; it does not modify Windows settings or registry values."));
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
        '<h2 class="section-title">Change journal</h2>' +
        '<div class="empty-state"><strong>No WinPulse changes have been applied.</strong>The current backend exposes read-only inspection commands only. Apply and rollback operations are not registered, so no fictional transaction history is shown.</div>' +
      '</section>' +
    '</div>' +
    infoBanner("<strong>Safety boundary.</strong> This screen documents the core risk contract. It does not offer switches that would appear to apply changes without a real transaction and rollback backend.");
};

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
    '</div><h3 class="section-title" style="margin-top:20px">IFEO child keys</h3>' + ifeoContent;
};

const renderStartup = function () {
  return '<div class="grid section-grid">' +
    '<section class="card"><div class="card-header"><h2 class="section-title">Shell activation snapshot</h2><button class="button button-secondary" id="activation-refresh" type="button">↻ Scan again</button></div>' +
      '<p class="section-subtitle">Read-only values queried from Winlogon and the IFEO root key.</p>' +
      renderActivationValues() +
    '</section>' +
    '<section class="card">' +
      '<h2 class="section-title">Startup &amp; services boundary</h2>' +
      '<div class="health-row"><div><strong>Winlogon values</strong><small>Current shell and user-init command</small></div><span class="pill">Read-only</span></div>' +
      '<div class="health-row"><div><strong>IFEO subkeys</strong><small>Names only; no recursive value dump</small></div><span class="pill danger">Protected</span></div>' +
      '<div class="health-row"><div><strong>Service inventory</strong><small>Not queried by the current backend contract</small></div><span class="pill warning">Not exposed</span></div>' +
      '<p class="section-subtitle" style="margin:13px 0 0">No startup items or services are enabled, disabled, stopped or changed by this inspection.</p>' +
    '</section>' +
    '</div>' +
    infoBanner("<strong>Safe inspection only.</strong> The registry query runs on a background worker. WinPulse does not write to Winlogon or IFEO.");
};

const renderCleanup = function () {
  const telemetry = state.telemetry;
  const free = telemetry ? number(telemetry.diskFreeGib, 2) : "—";
  const total = telemetry ? number(telemetry.diskTotalGib, 2) : "—";
  const used = telemetry ? number(Math.max(0, telemetry.diskTotalGib - telemetry.diskFreeGib), 2) : "—";
  const freePercent = diskPercentFree();

  return '<div class="grid two-column">' +
    '<section class="card">' +
      '<div class="card-header"><h2 class="section-title">Mounted storage overview</h2><span class="pill">Live scan</span></div>' +
      '<div class="metric-value"><strong data-value="disk-cleanup-free">' + free + '</strong><span>GiB free</span></div>' +
      '<div class="progress-track"><span class="progress-fill" data-progress="disk-cleanup" style="width:' + freePercent + '%"></span></div>' +
      '<div class="stat-list" style="margin-top:16px">' +
        '<div class="stat-item"><span>Total capacity</span><strong data-value="disk-cleanup-total">' + total + ' GiB</strong></div>' +
        '<div class="stat-item"><span>Used capacity</span><strong data-value="disk-cleanup-used">' + used + ' GiB</strong></div>' +
        '<div class="stat-item"><span>Free capacity</span><strong data-value="disk-cleanup-free-row">' + free + ' GiB</strong></div>' +
      '</div>' +
    '</section>' +
    '<section class="card">' +
      '<h2 class="section-title">Cleanup safety</h2>' +
      '<ul class="list-clean">' +
        '<li>Capacity data comes from sysinfo mounted-volume inventory.</li>' +
        '<li>Only aggregate free and total space is returned by this snapshot.</li>' +
        '<li>No file enumeration, deletion, recycle-bin emptying or temp cleanup runs.</li>' +
        '<li>Cleanup actions require a separate preview, confirmation and recovery design.</li>' +
      '</ul>' +
    '</section>' +
    '</div>' +
    infoBanner("<strong>No destructive cleanup actions are exposed.</strong> The live capacity figures help establish a baseline; this build does not delete files or claim to recover space.");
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
  if (state.page === "startup" && !state.activation) refreshActivation();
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

async function refreshTelemetry() {
  if (state.telemetryPollActive) return;
  state.telemetryPollActive = true;

  try {
    const hadTelemetry = state.telemetry !== null;
    state.telemetry = await invoke("get_telemetry");
    state.telemetryError = null;
    state.bridgeReady = true;
    setConnectionStatus("System telemetry connected", "");

    if (!hadTelemetry && state.page === "dashboard") {
      renderPage();
    } else {
      updateLiveValues();
    }
  } catch (error) {
    state.telemetryError = error instanceof Error ? error.message : String(error);
    state.bridgeReady = false;
    setConnectionStatus("Telemetry unavailable", "offline");
    if (!state.telemetry) renderPage();
  } finally {
    state.telemetryPollActive = false;
  }
}

async function refreshActivation() {
  if (state.activationPollActive) return;
  state.activationPollActive = true;

  try {
    state.activation = await invoke("get_activation_snapshot");
    state.activationError = null;
    if (state.page === "startup") renderPage();
  } catch (error) {
    state.activationError = error instanceof Error ? error.message : String(error);
    if (state.page === "startup") renderPage();
  } finally {
    state.activationPollActive = false;
  }
}

function bindPageControls() {
  const refreshActivationButton = document.getElementById("activation-refresh");
  if (refreshActivationButton) refreshActivationButton.addEventListener("click", refreshActivation);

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
  if (page === "startup") refreshActivation();
}

function loadPreferences() {
  try {
    const stored = JSON.parse(localStorage.getItem("winpulse.preferences") || "{}");
    state.preferences.theme = stored.theme === "nordic" ? "nordic" : "dark";
    state.preferences.accent = ["mint", "blue", "violet", "amber"].includes(stored.accent) ? stored.accent : "mint";
    state.preferences.density = stored.density === "compact" ? "compact" : "comfortable";
  } catch (_) {
    state.preferences = { theme: "dark", accent: "mint", density: "comfortable" };
  }
}

function applyPreferences() {
  const root = document.documentElement;
  root.dataset.theme = state.preferences.theme;
  root.dataset.accent = state.preferences.accent;
  root.dataset.density = state.preferences.density === "compact" ? "compact" : "comfortable";

  document.getElementById("theme-select").value = state.preferences.theme;
  document.getElementById("accent-select").value = state.preferences.accent;
  document.getElementById("density-toggle").checked = state.preferences.density === "compact";

  try {
    localStorage.setItem("winpulse.preferences", JSON.stringify(state.preferences));
  } catch (_) {
    // The shell remains functional when browser storage is unavailable.
  }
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
  });
  document.getElementById("theme-select").addEventListener("change", function (event) {
    state.preferences.theme = event.target.value;
    applyPreferences();
  });
  document.getElementById("accent-select").addEventListener("change", function (event) {
    state.preferences.accent = event.target.value;
    applyPreferences();
  });
  document.getElementById("density-toggle").addEventListener("change", function (event) {
    state.preferences.density = event.target.checked ? "compact" : "comfortable";
    applyPreferences();
  });
}

loadPreferences();
applyPreferences();
bindShellControls();
renderPage();
refreshTelemetry();
window.setInterval(refreshTelemetry, 4000);
