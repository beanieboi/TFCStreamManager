# Development Guide

## Requirements

- Rust 1.88+ (edition 2024, let chains)
- GTK4 development libraries

## Building from Source

```bash
# Clone the repository
git clone https://github.com/beanieboi/TFCStreamManager-Server.git
cd TFCStreamManager-Server

# Build release version
cargo build --release

# The binary will be at target/release/tfc_stream_manager
```

### Dependencies (Nix, also on macOS)

`flake.nix` has a shell with Rust, `just`, pkg-config, GTK4 and dbus; nothing else to install:

```bash
just build    # also just test / lint / run: without GTK4 on the system, they enter the shell themselves
nix develop   # the shell itself
```

On macOS the tests and clippy run; the app itself is for Linux.

### Dependencies (Debian/Ubuntu)

```bash
sudo apt install libgtk-4-dev pkg-config libdbus-1-dev
```

### Dependencies (Fedora)

```bash
sudo dnf install gtk4-devel dbus-devel
```

### Dependencies (Arch)

```bash
sudo pacman -S gtk4 dbus
```

## Technology Stack

- **GUI:** GTK4
- **Async Runtime:** Tokio
- **Web Server:** Axum
- **HTTP Client:** Reqwest
- **Service Discovery:** mdns-sd
- **Secret Storage:** keyring (Secret Service)

## Releasing

```sh
just release 1.3.0
```

bumps the version in `Cargo.toml`, commits, tags `v1.3.0` and pushes. On the tag, CI (`.github/workflows/build.yml`) builds the pacman package in an Arch container from `packaging/PKGBUILD`, attaches it to the release and adds it to the pacman repository, the release `repo` (`tfc.db`, current package only). The tag must match `Cargo.toml`.

`packaging/` also has the desktop file and the icon; their name is the app id `com.benfritsch.TFCStreamManager`, which Plasma uses to match the window to its icon. `just package` builds the package on an Arch machine; "Run workflow" on the Build workflow builds it without releasing (artifact `pacman-package`).

## Running Tests

```bash
cargo test
```

## Code Style

```bash
cargo fmt
cargo clippy
```
