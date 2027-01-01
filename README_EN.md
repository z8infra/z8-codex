# Z8 Codex

Z8 Codex is an account, provider, and launch manager for the official Codex desktop app. It uses the official desktop app as the session host while managing Z8 accounts, API keys, provider settings, usage information, and launch workflows locally. Optional Codex UI enhancements are also available.

<p align="center">
  <img src="apps/codex-plus-manager/src/assets/z8-logo.png" alt="Z8 Codex icon" width="120">
</p>

<p align="center">
  <a href="#install-z8-codex">Download and install</a> ·
  <a href="https://z8.hk/">Z8 website</a> ·
  <a href="https://github.com/BigPizzaV3/CodexPlusPlus">Upstream project</a> ·
  <a href="LICENSE">AGPL-3.0-only</a>
</p>

## Project Origin and License

This project is a derivative work based on [BigPizzaV3/CodexPlusPlus](https://github.com/BigPizzaV3/CodexPlusPlus) and is distributed under the GNU Affero General Public License v3.0 (SPDX: `AGPL-3.0-only`). Z8 Codex adds Z8 branding, account workflows, provider configuration, usage display, desktop installation, and launch management on top of the upstream project.

When distributing this project, retain [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), and provide the corresponding source code as required by AGPL-3.0-only. The source tree and commit history identify the applicable modifications.

Z8 Codex is not affiliated with, endorsed by, or officially authorized by OpenAI, ChatGPT, or Codex. OpenAI, ChatGPT, Codex, and related marks belong to their respective owners.

## Feature Overview

### Z8 Account

- Sign in, register, sign out, and manage account status.
- Manage multiple API keys and write the selected key to the Z8 provider.
- View available balance, daily requests, token usage, and cumulative spend as returned by the service.
- Redeem credits and open the official Z8 recharge page.

### Providers and Models

- Configure pure API, official-login-plus-API, and aggregate providers.
- Support Responses API and Chat Completions protocols.
- Configure Base URL, API key, model lists, test models, context windows, and auto-compact limits.
- Run provider health checks and model tests, with failover, round-robin, and weighted routing.

### Codex Desktop Management

- Detect the local Codex desktop app and save its path.
- Download or select a local Codex desktop mirror.
- Start, restart, and diagnose Codex while preventing duplicate launches of the same instance.
- Synchronize account and provider settings with the local Codex configuration.

### Optional Enhancements

- Session scanning, bulk deletion, Markdown export, and token usage history.
- Plugins, Skills, MCP, model whitelists, paste fixes, and forced Chinese UI.
- Conversation width, scroll restoration, thread IDs, service tiers, and Goals.
- Logs, health checks, configuration backups, and diagnostics.

Enhancements can be disabled independently. With enhancements disabled, Z8 Codex remains an account, provider, and launch manager.

## Installation and First Use

### Install the Official Codex Desktop App

Z8 Codex requires the official Codex desktop app to be installed locally before it can start a session. Open “Installation & Maintenance” in the manager to check the application path and version. If it is not installed, use a Z8 mirror or an official distribution channel, then run detection again.

### Install Z8 Codex

[Download the latest release from the project on GitHub](https://github.com/z8infra/z8-codex/releases/latest)

- **Windows x64** — Choose the file ending in `windows-x64-setup.exe`.
- **Mac** — Open the Apple menu → **About This Mac**. Choose `macos-arm64.dmg` for an Apple M-series chip or `macos-x64.dmg` for an Intel processor.

#### First launch on Mac

1. Verify your download against the matching filename under **文件校验** on the release page. Open Terminal, type `shasum -a 256` followed by a space, drag the downloaded DMG or ZIP into Terminal and press Return. Compare all 64 characters.
2. Open the DMG or extract the ZIP. Drag **both** Z8 Codex and Z8 Codex 管理工具 into **Applications**.
3. Open **Finder → Applications** and double-click **Z8 Codex 管理工具** (Manager). If it opens, continue to setup.

#### If Apple cannot verify the app

This open-source build has not been notarized by Apple. Continue only if you trust the source and app and the checksum matches.

1. Click **Done** to keep the app. Avoid “Move to Trash”.
2. Go to the Apple menu → **System Settings → Privacy & Security** and scroll down to Security.
3. Check the blocked app's name, click **Open Anyway**, authenticate if prompted and click **Open**.
4. If Z8 Codex shows the same warning, repeat for that app separately. Keep system protections enabled.

> Stop if the source is uncertain, the checksum differs or macOS reports damage, malware or harm to your computer. [Read Apple's explanation of the alerts](https://support.apple.com/en-us/102445).

#### Get started

After installation, open “Z8 Codex Manager” and:

1. Sign in or create a Z8 account.
2. Select an API key and confirm that the Z8 provider is reachable.
3. Check account usage and the local Codex desktop app path.
4. Click “Start Codex” to open a session.

The first launch may take longer on lower-spec devices. The launch button remains locked while a launch task is in progress so repeated clicks do not open multiple Codex instances.

## Local Data

Z8 Codex stores configuration, cache, logs, and backups in the local user directories. Common locations include:

- Codex configuration: `~/.codex/config.toml`
- Codex login state: `~/.codex/auth.json`
- Codex database: prefers `~/.codex/sqlite/*.db`, with a fallback to `~/.codex/state_5.sqlite`
- Z8 Codex state and logs: `~/.codex-session-delete/`
- Provider sync backups: `~/.codex/backups_state/provider-sync`

API keys and login information are sensitive. Do not publish configuration files, logs, screenshots, or exported diagnostics in public channels.

## Build from Source

### Common Requirements

- Node.js 22 or a compatible version
- npm
- Rust stable toolchain
- Git

### Windows

Install NSIS, then run:

```powershell
npm ci --prefix apps/codex-plus-manager
npm run vite:build --prefix apps/codex-plus-manager
cargo build --release --locked --target x86_64-pc-windows-msvc
```

The installer script is `scripts/installer/windows/CodexPlusPlus.nsi`. For ARM64, use the `aarch64-pc-windows-msvc` Rust target and the `arm64` installer argument.

### macOS

Build macOS packages on a native macOS environment with Xcode Command Line Tools. The packager requires `codesign`, `hdiutil`, `lipo`, `sips`, and `iconutil`:

```bash
npm ci --prefix apps/codex-plus-manager
npm run vite:build --prefix apps/codex-plus-manager
cargo build --release --locked --target x86_64-apple-darwin
BINARY_DIR="$PWD/target/x86_64-apple-darwin/release" \
  bash scripts/installer/macos/package-dmg.sh "" x64
```

For Apple Silicon, use `aarch64-apple-darwin` and the `arm64` argument. The script reads the default version from Cargo.toml and uses ad hoc signing without Apple notarization.

## FAQ

### The Start Codex button does nothing

Confirm the Codex desktop app path in “Installation & Maintenance”, close any running Codex instance, and try again. The manager checks existing processes, launch state, and the debug port before starting a new instance.

### Requests fail after switching providers

Run a health check and model test on the provider detail page. Confirm that the protocol, Base URL, API key, and test model match. Responses API and Chat Completions settings must not be mixed.

### Can't find Open Anyway?

Try opening the blocked app again from Applications, click Done and return to Privacy & Security right away. On macOS 12, look under System Preferences → Security & Privacy → General. For a managed Mac, contact your administrator.

## Related Files

- [Upstream CodexPlusPlus](https://github.com/BigPizzaV3/CodexPlusPlus)
- [GNU AGPL v3.0 License](LICENSE)
- [Third-party notices](THIRD_PARTY_NOTICES.md)
- [Z8 website](https://z8.hk/)
