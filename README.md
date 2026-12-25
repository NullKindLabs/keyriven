<div align="center">
  <img src="apps/desktop/data/keyriven.svg" width="68" alt="">
  <h1>Keyriven</h1>
  <p><strong>Everything within reach.</strong><br>
  Launch apps, find files, and run commands from your keyboard.</p>
</div>

## Download

| Platform | Alpha 6 | Installation |
| :--- | :--- | :--- |
| **macOS** · Apple Silicon & Intel | [DMG][mac] | Drag Keyriven to Applications. |
| **Windows** · x64 | [ZIP][win] | Extract the folder and open `Keyriven.exe`. |
| **Linux** · x86-64 | [DEB][deb] · [AppImage][app] | Install the DEB on Ubuntu or make the AppImage executable. |

The Mac and Windows builds are unsigned previews. [Release notes and checksums][releases]

## Try it

Open Keyriven and type. Use <kbd>↑</kbd> <kbd>↓</kbd> to navigate, <kbd>Tab</kbd> for contextual actions on the selected result, <kbd>Enter</kbd> to select, and <kbd>Esc</kbd> to close.

- `firefox` — Open an installed app.
- `/ report` — Find a file by name.
- `= 125 * 8` — Calculate and copy the result.
- `!sig` — Preview and copy a local plain-text snippet (`{date}` expands; manage snippets in Settings/configuration).
- `Snippets` or `sn` — Open the searchable snippet command (the `!sig` shortcut still works).
- `Clipboard History` or `cb` — Open the searchable local clipboard-history command; `~ note` still searches it directly.
- `gh` — Open a quicklink by its local alias (user aliases win; favorites and aliases are stored only on this computer).
- `? explain this` — Ask your own OpenAI-compatible provider on Enter (BYOK, optional; Linux, macOS and Windows).
- `Windows`, `win`, or `:firefox` — Search and manage open windows when you opt in to [Window Management](docs/window-management.md) (focus, minimize, close, halves/quarters, maximize, center, restore, next monitor, MRU switcher).

Clipboard history is opt-in, local and text-only. Pin or delete entries and clear history (with confirmation, including pinned entries) from the <kbd>Tab</kbd> action panel or Settings; retention is configurable from 1–365 days (default 7).

On **macOS**, type `monitor` to [check your Linux computer over SSH](docs/monitor.md).<br>
On **Linux**, run `> whoami` after confirmation. On all platforms, [connect your own AI provider](docs/desktop.md#byok-ai--queries) (macOS/Windows: [platform guide](docs/ports.md#byok-ai--queries-macos-and-windows)); [OpenCode Go](docs/opencode-go.md) Chat Completions models are supported with documented client headers.

---

[Linux guide](docs/desktop.md) · [macOS and Windows guide](docs/ports.md) · [Window Management](docs/window-management.md) · [OpenCode Go](docs/opencode-go.md) · [MCP tools](docs/engine.md) · [MIT License](LICENSE)

[mac]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.7/Keyriven-0.1.0-alpha.7-macos-universal-unsigned.dmg
[win]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.7/Keyriven-0.1.0-alpha.7-windows-x64-unsigned.zip
[deb]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.7/keyriven_0.1.0-alpha.7_amd64.deb
[app]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.7/keyriven-0.1.0-alpha.7-x86_64.AppImage
[releases]: https://github.com/prakhar-1005/keyriven/releases/tag/v0.1.0-alpha.7
