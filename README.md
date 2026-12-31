# Codex Switch — Codex Account Switcher for Windows

**[Download CodexSwitch.exe](https://github.com/yurchik228336/codexSwitch/releases/latest/download/CodexSwitch.exe)** · [Releases and checksums](https://github.com/yurchik228336/codexSwitch/releases) · [Инструкция на русском](docs/README.ru.md)

Codex Switch is a portable Windows x64 app for switching between your own OpenAI Codex accounts. See the remaining **5-hour and weekly limits**, compare reset times across accounts, then switch the profile used by Codex Desktop and the CLI.

**Менеджер аккаунтов Codex для Windows** с тёмной темой, экспортом и импортом профилей, уведомлениями о сбросе лимитов и автоматическим перезапуском Codex. Интерфейс на русском языке.

![Codex Switch in dark mode showing four demo accounts with remaining Codex usage limits and reset timers](docs/codex-switch-windows.png)

*Demo accounts. The desktop interface is in Russian. This is an independent project with no affiliation with OpenAI.*

## Quick start

1. Install [Codex for Windows](https://developers.openai.com/codex/app/windows/) and sign in with ChatGPT. The manager also needs [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/).
2. Download **CodexSwitch.exe** from [GitHub Releases](https://github.com/yurchik228336/codexSwitch/releases/latest) and run it. The active profile appears at the top. No Rust toolchain, Node.js or application installer is required to run the binary.
3. Choose **Добавить аккаунт** (Add account) → **Получить ссылку** (Get link) → **Копировать ссылку** (Copy link). Open the link in your preferred browser on the same PC and sign in. The manager waits up to five minutes.
4. Save your work. Choose **Переключить** (Switch) on another account and confirm. The manager asks Windows to close Codex Desktop, checks both profiles, switches the local sign-in and verifies the selected identity. Clear the checkbox to leave Codex closed.

The Windows executable is unsigned. Compare the output of `Get-FileHash .\CodexSwitch.exe -Algorithm SHA256` with the checksum on the release page.

## Reading the dashboard

| Control | What it does |
| --- | --- |
| Limit bars | Show the percentage **remaining**. Available windows depend on what Codex returns. |
| Reset timers | Show time remaining. Hover over a bar for the exact local date and time. After a deadline passes, the app waits for fresh data before showing a new balance. |
| **F5** and settings | Refresh now or select a 1, 5, 15 or 30 minute interval. The default is five minutes. Automatic refresh can be disabled. |
| Search and sort | Filter by email, workspace or alias. Sort by remaining capacity or next reset. |
| Archive icon | Export your account list to one file or preview an import. |
| Bell icon | Set Windows notifications for limit resets, increased capacity and low balances. |
| Eye icon | Hide names and email addresses on the dashboard for screen sharing. |
| **…** | Inspect additional limits, set a local alias or sign out of an inactive profile. |

## Account export and import

Select the archive icon → **Экспортировать все аккаунты**. A single `.codexswitch` file contains all recognized profiles, including pending ones, with their identifiers, email addresses, workspace names, local aliases and alert rules. **Keep the file private.** It contains plain text even when the eye icon hides names. It excludes passwords, 2FA secrets, tokens and sessions.

On the destination PC choose **Импортировать из файла**, check the counts and confirm. Existing sessions and aliases stay in place. Duplicate profiles are skipped and missing local names are filled in. Restoring alert rules is optional and replaces the local rules. New entries appear under **Ожидают входа**. Choose **Получить ссылку** for each one and sign in with the corresponding ChatGPT account and workspace. Limits become available after sign-in.

## Codex limit notifications

Click the bell to enable alerts for all, active or selected profiles. Choose 5-hour, weekly or other windows. Get a reminder 1–1,440 minutes before a scheduled reset, at reset time, when the available balance goes up, or when it reaches a threshold of 0–99%. You can also enable sound, set local quiet hours across midnight and send a test notification.

Keep Codex Switch open or minimized. Scheduled alerts use the last known reset time. Balance changes require fresh data, so enable automatic refresh or press **F5**. Quiet hours suppress alerts without replaying them later. Windows notification settings can also silence alerts.

![Windows notification settings for Codex reset reminders, low balances and quiet hours](docs/limit-alerts.png)

## How switching works

The Rust application uses the installed [Codex App Server](https://learn.chatgpt.com/docs/app-server) over standard input and output. It requests account information and rate limits without sending model prompts. Up to four profiles can refresh at once. Results appear as they arrive. Switching keeps the latest known limits and their timestamps.

- The app supports [file-based Codex authentication](https://learn.chatgpt.com/docs/auth) for ChatGPT sign-ins. It uses `CODEX_HOME` or `%USERPROFILE%\.codex`. The extra profiles and manager settings live under `switch-profiles` in that directory.
- Codex stores sensitive sign-in data in **auth.json**. The manager moves whole files locally. It adds no separate encryption. **Share the executable only.** Keep profile directories, sign-in links and authentication files private.
- Switching keeps the main Codex workspace, local history and configuration in place. It does not isolate your local files by account. If verification fails and Codex is still closed, the manager attempts to restore the previous sign-in.
- Only a uniquely identified Codex Desktop process in the current Windows session is asked to close. The manager does not force-quit the desktop app, editors or terminals. If a session is still running, finish it manually. After three minutes the switch is cancelled.

## Troubleshooting

**Open the debug log.** Reproduce the problem, then choose **Настройки → Открыть журнал**. If the window fails to open, paste `%LOCALAPPDATA%\CodexSwitch\debug.log` into File Explorer. The app records UTC time, version, thread number, operation names, retries and Windows error codes locally. It excludes emails, account identifiers, paths, login links, tokens and server responses. The log rolls over at 512 KiB and keeps one previous file, `debug.previous.log`. Nothing is uploaded automatically.

**Windows reports access denied (os error 5).** Codex Switch retries short-lived access failures when starting the App Server or moving a profile. If the message names the App Server, finish any pending Codex update and press **F5** to detect the installed CLI again. If it names a profile file, close Codex Desktop and CLI sessions, check that your Windows account can modify the Codex home and its `switch-profiles` directory, then press **F5**. Leave `auth.json` and `switch-pending` in place for recovery.

**Limits are missing.** Check that you signed in with ChatGPT and that Codex can reach the network. Press **F5**. API keys do not provide the ChatGPT quota display.

**The switch is waiting.** Check Codex for an exit prompt, quit the desktop app from its menu, and finish any remaining Codex CLI or editor sessions. Do not run a second account switcher concurrently.

**I want to preview the app without an account.** Run `.\CodexSwitch.exe --demo` from the directory containing the executable. Demo mode uses synthetic profiles and never loads your Codex accounts.

## Build and test

Use Windows x64 with stable Rust MSVC, Visual Studio C++ Build Tools, the Windows SDK and WebView2. Node.js is used only for the JavaScript tests.

```powershell
cargo test --release --locked
node tests/ui.cjs
.\build-portable.ps1
.\dist\CodexSwitch.exe --smoke-test
```

The portable build links the C runtime statically. The smoke test uses synthetic accounts in a hidden WebView2 window to exercise switching, import preview, privacy and alert settings. [Third-party notices](THIRD-PARTY-NOTICES.txt) list dependency licenses.

## Related projects

The design draws on [separate Codex homes](https://github.com/MrKGhasemi/codex-multi-account-shared-history), [verified desktop switching](https://github.com/liuzhao1225/codex-account-switcher) and [waiting for Codex to exit](https://github.com/JJLiebig/codex-account-switcher).
