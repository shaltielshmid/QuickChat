# QuickChat

A minimal, frameless AI chat overlay that appears instantly with a global hotkey. Because sometimes you just need to ask something without opening a browser tab.

> **QuickChat now runs on [Rune](https://github.com/anomalyco/rune).** The Electron + React version was rewritten as a single native Rust binary: GPU-rendered, no bundled browser, much smaller and faster to start. Your settings and API key from the old version are imported automatically on first launch.

## Download

| Platform | Download |
|---|---|
| Windows (x64) | [quickchat-windows-x86_64.zip](https://github.com/shaltielshmid/QuickChat/releases/latest/download/quickchat-windows-x86_64.zip) |
| macOS (Apple Silicon) | [quickchat-macos-arm64.zip](https://github.com/shaltielshmid/QuickChat/releases/latest/download/quickchat-macos-arm64.zip) |
| Linux (x64) | [quickchat-linux-x86_64.tar.gz](https://github.com/shaltielshmid/QuickChat/releases/latest/download/quickchat-linux-x86_64.tar.gz) |

- **Windows:** unzip and run `quickchat.exe`. SmartScreen may warn since the build isn't signed: *More info → Run anyway*.
- **macOS:** unzip and move `QuickChat.app` to Applications. It isn't notarized, so clear the quarantine flag once: `xattr -dr com.apple.quarantine /Applications/QuickChat.app`.
- **Linux:** put `quickchat` on your `PATH` and `quickchat.desktop` in `~/.local/share/applications`, then start it from your app menu. On Wayland (KDE, GNOME), launching from the menu lets the desktop register the hotkey; approve it when asked.

## Demo

![QuickChat Demo](demo.gif)

## The Idea

I was tired of constantly opening ChatGPT/Claude in the browser just to ask quick questions. I wanted something that pops up instantly with a hotkey, lets me ask something, get an answer, copy it, and disappear. So I built this.

## Features

- **Global hotkey** - Press Ctrl+Shift+Space (⌘⇧Space on macOS) from anywhere
- **Frameless window** - Clean, minimal interface with no distractions
- **Always on top** - Stays visible until you dismiss it
- **Auto-hide** - Disappears when you click outside or press Escape
- **Streaming Markdown** - Answers render as they arrive, code blocks highlighted
- **Providers** - OpenAI, Anthropic, Google Gemini, xAI Grok, OpenRouter and local Ollama
- **Native & light** - A single Rust binary on [Rune](https://github.com/anomalyco/rune): GPU-rendered, no browser engine

## Build from source

1. **Install Rust** (1.99+) and, on Linux, `libxkbcommon` and `wayland` dev packages.

2. **Run it**
   ```bash
   git clone https://github.com/shaltielshmid/QuickChat.git
   cd QuickChat
   cargo run --release
   ```
   The window starts hidden: press Ctrl+Shift+Space. On Wayland, your desktop asks once to allow the shortcut. Launched from a terminal, the desktop files the shortcut under the terminal; use the `.desktop` entry, or `systemd-run --user --scope --unit=app-quickchat-$RANDOM ./target/release/quickchat`.

3. **One time only - add your API key**
   - Press `Ctrl`+`,` for settings
   - Pick a provider and paste its API key
   - Optionally choose a model and customize the system prompt

Settings live in `~/.config/quickchat/settings.json` (owner-only; `%APPDATA%` on Windows, `~/Library/Application Support` on macOS).

## Usage

- **Open**: Press Ctrl+Shift+Space
- **Ask**: Type your question and press Enter (Shift+Enter for a newline)
- **Copy**: Press Ctrl+J or click the copy button
- **Clear**: Press Ctrl+K to clear everything
- **Re-focus on TextBox**: Press Ctrl+L to refocus on the text box to modify the prompt
- **Settings**: Press Ctrl+, to open settings
- **Close**: Press Escape or click outside the window

## Releasing

Push a version tag (`git tag v1.0.0 && git push --tags`). GitHub Actions builds Windows, macOS and Linux and attaches them to the release the links above point to.

## Development

```bash
cargo test
cargo run -- --snap target/answer.png --scene answer   # headless render (also: reasoning, error, settings)
```

## Contributing

Found a bug? Want a feature? PRs welcome! This is a simple project, so keep it simple.

## Tech Stack

- Rust
- [Rune](https://github.com/anomalyco/rune) (UI) + rune-kit (Markdown)
- ureq (streaming HTTP)

---

*Fun fact: About 95% of this code was written with [Claude Code](https://claude.ai/code).*
