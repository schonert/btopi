# <img src="assets/icons/btopi-128.png" alt="" width="40" height="40" align="absmiddle"> btopi

btopi is a lightweight desktop app for [btop](https://github.com/aristocratos/btop). Monitor this computer and remote machines over SSH, with one tab per connection.

- Reuse your SSH aliases, keys, agent, jump hosts, and authentication prompts.
- Reorder tabs, keep background sessions connected, and reconnect after a dropped connection.
- Use btop’s own keyboard and mouse controls, or disable input forwarding for a read-only display.

![btopi showing three host tabs and a system dashboard with mock CPU, memory, network, and process data](assets/btopi-screenshot.png)

## Install

Download the archive for your system from [GitHub Releases](https://github.com/schonert/btopi/releases).

| Platform | Archive | Getting started |
| --- | --- | --- |
| macOS (Apple silicon) | `btopi-macos-arm64.zip` | Unzip and move `btopi.app` to Applications. |
| Ubuntu 24.04 (x86-64) | `btopi-linux-x86_64.tar.gz` | Extract the archive and run `./btopi` from the extracted directory. Requires an X11 or Wayland desktop. |
| Windows (x86-64) | `btopi-windows-x86_64.zip` | Extract the archive and open `btopi.exe`. Enable the [OpenSSH Client](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh_install_firstuse) for remote tabs. |

Releases include `SHA256SUMS.txt` for download verification. Windows executables are distributed without an Authenticode signature, so Windows may show a security prompt on first launch.

### macOS first launch

The macOS bundle is signed ad hoc. Gatekeeper may show **“btopi” Not Opened** because the release lacks Apple notarization.

1. Download the ZIP from the project’s GitHub release. Run `shasum -a 256 btopi-macos-arm64.zip` from the download folder and compare the result with the `btopi-macos-arm64.zip` entry in `SHA256SUMS.txt` from that same release.
2. Unzip the archive, move `btopi.app` to Applications, and open it. If Gatekeeper blocks it, click **Done**.
3. Go to **System Settings → Privacy & Security**, scroll down to **Security**, and click **Open Anyway** for btopi. Confirm when prompted. If the button has disappeared, try opening btopi again to bring it back. [Apple’s instructions](https://support.apple.com/en-us/102445)

### Linux desktop launcher

On Linux, you can add btopi to your desktop applications menu from the extracted directory. Ensure `~/.local/bin` is on your desktop session’s `PATH`.

```sh
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 btopi "$HOME/.local/bin/btopi"
install -Dm644 btopi.svg "$data_dir/icons/hicolor/scalable/apps/btopi.svg"
install -Dm644 btopi.desktop "$data_dir/applications/btopi.desktop"
```

## Open a tab

- **Remote.** Install `btop` on the machine you want to monitor and have `ssh` available on the computer running btopi. Click **+**, pick a saved SSH host or enter a hostname, and click **Connect**. OpenSSH applies your configuration, including host-key verification, and shows its prompts inside the tab.
- **Local.** Install `btop` on this computer, click **+**, and select **Show this machine** before connecting. On Windows, the local command runs directly. To monitor a WSL distribution with btop installed, enter `wsl.exe --exec btop` as the command under **Advanced**.

On macOS and Linux, local tabs start btop through your login shell by default so it can find programs installed in places such as `/opt/homebrew/bin`. Remote tabs also use the remote login shell by default. Set an absolute command path under **Advanced** if btop still cannot be found. Set `BTOPI_SSH` to the path of a different OpenSSH executable if needed.

Live tabs have bright labels. Dimmed tabs are connecting or disconnected. Drag tabs to reorder them and hover over a tab to reveal its close button. To change a connection’s settings, close it and open a new one.

### Shortcuts

Use `⌘` on macOS and `Ctrl` on Linux and Windows.

| Keys | Action |
| --- | --- |
| `⌘/Ctrl` + `T` | Open the new connection tab |
| `⌘/Ctrl` + `W` | Close the current connection |
| `⌘/Ctrl` + `1` through `9` | Select a connection by its position |
| `⌘/Ctrl` + `←` or `→` | Cycle through all tabs |
| `⌘/Ctrl` + `+`, `-`, or `0` | Increase, decrease, or reset terminal font size |

### Settings and troubleshooting

btopi saves settings and connection details in `hosts.toml`:

| Platform | Location |
| --- | --- |
| macOS | `~/Library/Application Support/btopi/hosts.toml` |
| Linux | `${XDG_CONFIG_HOME:-$HOME/.config}/btopi/hosts.toml` |
| Windows | `%APPDATA%\btopi\config\hosts.toml` |

The file can contain hostnames, usernames, and identity file paths. Close btopi before editing it by hand. Keep copies private if they contain infrastructure details.

```toml
font_size = 13.0
auto_reconnect = true
keep_warm = true
forward_input = true

[[hosts]]
id = 1
label = "Server"
target = "monitor.example.com"  # Hostname, IP address, or SSH alias
user = "ops"                    # Optional, defaults to your SSH configuration
login_shell = true

[[hosts]]
id = 2
local = true
```

- **Connection closes.** Read the SSH or btop status at the bottom of the tab. Confirm that `ssh your-host` works in a terminal and that `btop` is available on the remote host.
- **Panel borders have gaps.** Choose a `.ttf`, `.otf`, or `.ttc` font under **Settings** that includes box-drawing characters. btopi renders btop’s braille graphs directly.
- **Graphs look coarse.** Turn off **Use block graphs and 16 colours** under **Advanced**.

## Build from source

Install [Rust via rustup](https://rustup.rs/) and a native toolchain. CI uses Rust 1.98.1.

- **macOS.** Install the Xcode Command Line Tools with `xcode-select --install`.
- **Linux (Debian/Ubuntu).** Install the system build dependencies.

  ```sh
  sudo apt-get install build-essential pkg-config libwayland-dev libxkbcommon-dev \
    libx11-dev libx11-xcb-dev libxcb1-dev libegl1-mesa-dev
  ```

- **Windows.** Use the Rust MSVC toolchain and install the **Desktop development with C++** workload and a Windows SDK from [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/#build-tools-for-visual-studio).

```sh
cargo build --locked --release
cargo test --locked
```

The executable is in `target/release/`. On macOS, `./make-app.sh` builds `target/btopi.app`. To produce a release archive, run `python3 packaging/package.py <rust-target>` with Python 3.8 or newer (`py -3` on Windows). Pass `--skip-build` to package an executable already built with `cargo build --release --target <rust-target>`. Run the packaging script with `--help` to see the available targets. Archives go to `target/packages/`.

## Contributing and releases

Bug reports and pull requests are welcome. Include your operating system and whether the issue affects a local or SSH session. Remove private connection details before sharing logs or configuration. Run `cargo fmt --all --check` and `cargo test --locked` before opening a pull request.

When dependencies change, regenerate the release notices with cargo-about.

```sh
cargo install --locked cargo-about --version 0.9.3 --features cli
cargo about generate --locked --fail --output-file THIRD-PARTY-LICENSES.txt packaging/licenses.hbs
```

The [build workflow](.github/workflows/build.yml) tests and packages the three download targets. After all three builds pass on a push to `main`, GitHub Actions reads the version from `Cargo.toml`, tags the built commit (for example, `v0.1.0`), and publishes the archives and their SHA-256 checksums. Each version is published once. Pushes with the same version still run the builds. Bump `version` in `Cargo.toml` and update `Cargo.lock` when preparing the next release.

## License and disclaimer

btopi is available under the [MIT License](LICENSE). The [third-party notices](THIRD-PARTY-LICENSES.txt) cover bundled dependencies and fonts. btopi is an independent project. [btop](https://github.com/aristocratos/btop) is a separate program installed on the systems you monitor.

btopi is provided **as is**, without warranty. You assume the risk of using it. To the extent permitted by applicable law, the authors and copyright holders disclaim liability for claims, damages, or other losses arising from its use. See the [MIT License](LICENSE) for the full terms.

Use btopi only on systems you are authorized to access. When input forwarding is enabled, btop receives your keystrokes and clicks, including commands that can signal or terminate processes.
