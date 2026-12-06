# Glance

A tiny menu-bar app that shows your **Claude Code** usage at a glance: session limit, weekly limit, and what you've spent per model. It also greets you when you open your laptop.

~3 MB. Built with [Tauri](https://tauri.app). Everything runs on your machine.

![Glance: greeting pill and usage popover](docs/demo.gif)

> **Unofficial.** Glance is an independent project and is not affiliated with or endorsed by Anthropic.

## What it does

- **Greeting pill:** a notch-style pill drops from the top of your screen when Glance starts and every time you unlock your Mac. It shows "Good morning, *name*" plus your session and weekly usage.
- **Session and weekly limits:** real percentages and reset timers, taken from Anthropic's own usage data (not estimates).
- **Tokens and cost per model:** Today, 7 days and 30 days, with input, output and cache tokens broken out per model.
- **Stays out of the way:** lives in the menu bar, no Dock icon. Opens over fullscreen apps. Right-click for *Show greeting*, *Launch at login*, *Auto-refresh Claude login*, *Restart* and *Quit*.

## Status

| Platform | State |
|---|---|
| macOS | Working, tested on Intel. Not yet code-signed. |
| Windows | Not tested yet. |
| Linux | Not supported. |

Only **Claude Code** is supported for now. Codex support is planned.

## Install

**One command (macOS):**

```bash
npx glance-bar
```

It downloads the prebuilt app (about 1.5 MB) from the matching GitHub release, verifies its SHA-256 checksum, and starts it. It keeps running in the menu bar after the terminal closes. Right-click the gauge icon and tick **Launch at login** to have it start automatically. Quit it any time from that menu, or with `npx glance-bar quit`.

**Or download it:** grab the `.dmg` (macOS) or installer (Windows) from the [latest release](https://github.com/ashishlal2003/glance/releases/latest). The macOS builds are not code-signed, so right-click the app and choose Open the first time. Windows builds are untested.

Prefer to build it yourself? See [Build from source](#build-from-source).

## Requirements

- A **Claude Code CLI login** (run `claude` once and sign in) to see session and weekly limits. Without it, Glance still shows token and cost stats, and tells you how to log in.
- Your name in the greeting is the display name on your Claude account.

## Build from source

You need [Node.js](https://nodejs.org) and [Rust](https://rustup.rs).

```bash
git clone https://github.com/ashishlal2003/glance.git
cd glance
npm install
npx tauri dev      # run it (stops when the terminal closes)
npx tauri build    # build the real app
```

The first build takes a few minutes while Rust compiles dependencies. After that, rebuilds take seconds. `npx tauri build` produces `Glance.app` under `src-tauri/target/release/bundle/macos/`. Open it like any app, then tick **Launch at login** in the right-click menu.

## How it works, and what it touches

Glance has no server, no account and no analytics.

- **Usage and cost** come from the Claude Code logs already on your disk (`~/.claude/projects/**/*.jsonl`). Claude Code writes the same response to the logs more than once while streaming, so Glance counts each response once. Cost is calculated from per-model prices and is an **API-equivalent estimate**, not your bill (on a subscription you pay a flat fee).
- **Limits and your name** need your Claude Code login token. Glance reads it from the macOS Keychain (item `Claude Code-credentials`) and sends it to `api.anthropic.com`, to the `/api/oauth/usage` and `/api/oauth/profile` endpoints, via `curl`. The token is passed over stdin so it never appears in the process list, and it is never stored or sent anywhere else. On Windows the token location is `~/.claude/.credentials.json`; this is untested.
- **Keeping your login fresh.** Claude Code's access token lasts about 8 hours and is only renewed when the CLI makes a request. If Glance finds it expired, it asks the CLI itself to make one tiny request (`claude -p "ok" --model haiku`, a few tokens), which renews the login. Glance never touches the token itself, tries at most once every 30 minutes, and you can switch it off with *Auto-refresh Claude login* in the right-click menu. It needs the `claude` command installed; if the long-lived login behind it has expired too, run `claude login`.
- **These endpoints are undocumented.** Anthropic can change them at any time. If they stop working, Glance falls back to the "log in with the CLI" message instead of showing wrong numbers.

## Known limitations

- Cost ignores fast-mode pricing and the higher rate some models charge for very long prompts. A few newer models' cache-read prices are estimated at 10% of the input price.
- Usage from other Claude surfaces (claude.ai, the desktop app) counts toward your limits but not toward the per-model stats, which only cover Claude Code on this machine.
- The unlock greeting relies on macOS lock-screen state and is only implemented for macOS.

## Contributing

Issues and pull requests are welcome.

## License

[MIT](LICENSE)
