# Windows WebView2 / Tauri smoke check

Run this checklist against a Windows debug build on a supported Windows 10/11
machine with the Microsoft Edge WebView2 Evergreen Runtime installed. Start
WinPulse from the repository using the existing Windows build setup; do not
run the checks against a browser-only preview.

## 1. Tauri bridge and live telemetry

- Launch WinPulse and confirm the main window opens without a blank WebView.
- Confirm the footer changes from Connecting to System telemetry connected.
- Confirm CPU, memory and mounted-disk cards populate with real values and
  refresh on approximately the four-second cadence.
- Use Refresh while a poll is in progress; confirm requests do not stack.
- Confirm a failed telemetry request displays an error and Retry starts a new
  request; a later successful poll clears the error.

## 2. Read-only shell activation inspection

- Open Startup & Services and confirm a scan returns a captured timestamp,
  Winlogon Shell/Userinit values where readable, and IFEO child-key names.
- Click Scan again and confirm the view refreshes.
- Confirm the UI labels this operation read-only. Do not change registry data.
- On a non-Windows host, the result must identify Windows-only inspection
  instead of presenting fabricated registry values.

## 3. Dry-run change preview and recent JSONL audit

- In WebView2 DevTools for a debug build, call the registered read-only
  get_change_control_snapshot command with a valid Stock plan. Example:

  ```javascript
  const preview = await window.__TAURI__.core.invoke(
    "get_change_control_snapshot",
    {
      plan: {
        id: "webview-smoke",
        profile: "stock",
        createdAtUnixMs: Date.now(),
        changes: [{
          target: "HKCU\\\\Software\\\\WinPulse\\\\Smoke",
          before: "before",
          after: "after",
          rationale: "Read-only IPC preview smoke test"
        }],
        rollback: {
          profile: "stock",
          capturedAtUnixMs: Date.now() - 1000,
          entries: [{
            target: "HKCU\\\\Software\\\\WinPulse\\\\Smoke",
            value: "before"
          }]
        }
      },
      recentLimit: 20
    }
  );
  console.log(preview.diff, preview.recentAudit);
  ```

- Confirm the preview contains the before/after diff and the audit list is
  empty when no audit file exists, or contains recent parsed JSONL entries
  from WinPulse app-data audit/change-control.jsonl.
- Change the sample target to an IFEO or Winlogon path. Confirm the command
  rejects the plan and returns an error; no mutation is attempted.
- Confirm the command does not accept a caller-supplied audit path.

## 4. Physical Tier 1 registry apply / rollback (Windows only)

Run this on a disposable Windows test account, in the same non-elevated user
session as WinPulse. First record the current HKCU value:

\`\`\`powershell
reg.exe query "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced" /v HideFileExt
\`\`\`

Record the exact \`REG_DWORD\` value (\`0x0\` or \`0x1\`); “unable to find the
specified registry key or value” means the value is absent, not zero.

- In Tweaks & Rollback, select **Preview action** (\`preview_tier1_action\`).
  Confirm the returned \`beforeValue\` matches the recorded HKCU state and
  \`afterValue\` is \`"0"\`. Query HKCU again and confirm preview made no change.
- Select **Review & apply**, then explicitly **Confirm apply**
  (\`apply_tier1_action\`, with \`expectedBefore\` from the preview). Query HKCU:
  it must now be \`REG_DWORD 0x0\`. Confirm the UI reports success and the
  audit contains the completed plan and saved rollback value.
- Select **Rollback last action**, then explicitly confirm
  (\`rollback_last_action\`). Query HKCU again. It must exactly match the
  original state: \`0x0\`, \`0x1\`, or absent. Confirm the rollback is audited;
  a second rollback must be rejected as having no eligible unrolled action.

**Partial-journal recovery (fail-closed check):** After a successful apply and
rollback, close WinPulse. Set \`$journalPath\` to the resolved WinPulse app-data
file path and make a backup outside the audit directory before injecting
damage:

\`\`\`powershell
$journalPath = '<resolved WinPulse app-data directory>\audit\change-control.jsonl'
$backupPath = Join-Path $env:TEMP 'winpulse-change-control.jsonl.backup'
Copy-Item -LiteralPath $journalPath -Destination $backupPath -Force
[System.IO.File]::AppendAllText($journalPath, '{"partial":')
\`\`\`

Restart WinPulse and attempt a confirmed apply and a rollback. Both must show
a journal-read error (the unterminated trailing record); neither may change
the HKCU value. Close WinPulse, restore the untouched backup, and relaunch:

\`\`\`powershell
Copy-Item -LiteralPath $backupPath -Destination $journalPath -Force
\`\`\`

Confirm preview/apply/rollback work again and verify the final HKCU value
matches the pre-test value. The journal is intentionally not auto-repaired:
preserve the damaged file for diagnosis and restore a known-good backup.

## 5. Theme JSON import/export

- Switch between Dark and Nordic and verify the surface/text contrast changes.
- Choose a preset accent, then choose Custom and set a custom color.
- Adjust card radius and toggle Compact density; confirm the layout updates.
- Click Export JSON and confirm winpulse-theme.json downloads.
- Change settings, import the exported JSON, and confirm the original theme,
  accent, radius and density are restored.
- Import malformed JSON or an unsupported schema version. Confirm WinPulse
  reports an error and retains the current settings.

## 6. Ctrl+K command palette

- Press Ctrl+K from each tab and confirm the command palette opens.
- Search for a tab name and a keyword (for example memory or winlogon).
- Use Up/Down to change selection, Enter to run, and Escape to close.
- Click outside the dialog to close it. Confirm commands navigate to the
  expected tab or run only their advertised read-only/theme action.

## Pass criteria

All checks complete without a renderer crash, unhandled promise rejection,
stuck loading state, or unexpected Windows state change. Record Windows
edition/build, WebView2 Runtime version, app commit, and pass/fail notes with
any reproduction steps. This is a manual smoke checklist, not an automated
WebView2 UI test.
