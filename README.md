<div align="center">
  <img src="apps/desktop/data/keyriven.svg" width="68" alt="">
  <h1>Keyriven</h1>
  <p><strong>Everything within reach.</strong><br>
  Launch apps, find files, and run commands from your keyboard.</p>
</div>

## Download

| Platform | Alpha 5 | Installation |
| :--- | :--- | :--- |
| **macOS** · Apple Silicon & Intel | [DMG][mac] | Drag Keyriven to Applications. |
| **Windows** · x64 | [ZIP][win] | Extract the folder and open `Keyriven.exe`. |
| **Linux** · x86-64 | [DEB][deb] · [AppImage][app] | Install the DEB on Ubuntu or make the AppImage executable. |

The Mac and Windows builds are unsigned previews. [Release notes and checksums][releases]

## Try it

Open Keyriven and type. Use <kbd>↑</kbd> <kbd>↓</kbd> to navigate, <kbd>Enter</kbd> to select, and <kbd>Esc</kbd> to close.

- `firefox` — Open an installed app.
- `/ report` — Find a file by name.
- `= 125 * 8` — Calculate and copy the result.

On **macOS**, type `monitor` to [check your Linux computer over SSH](docs/monitor.md).<br>
On **Linux**, run `> whoami` after confirmation or [connect your own AI provider](docs/desktop.md#byok-ai--queries).

---

[Linux guide](docs/desktop.md) · [macOS and Windows guide](docs/ports.md) · [MCP tools](docs/engine.md) · [MIT License](LICENSE)

[mac]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.5/Keyriven-0.1.0-alpha.5-macos-universal-unsigned.dmg
[win]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.5/Keyriven-0.1.0-alpha.5-windows-x64-unsigned.zip
[deb]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.5/keyriven_0.1.0-alpha.5_amd64.deb
[app]: https://github.com/prakhar-1005/keyriven/releases/download/v0.1.0-alpha.5/keyriven-0.1.0-alpha.5-x86_64.AppImage
[releases]: https://github.com/prakhar-1005/keyriven/releases/tag/v0.1.0-alpha.5
