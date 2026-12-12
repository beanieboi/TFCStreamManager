# GTK4 from the system, else from the Nix dev shell (flake.nix).
cargo := if `pkg-config --exists gtk4 2>/dev/null && echo yes || echo no` == "yes" { "cargo" } else { "nix develop -c cargo" }

default: run

# Run the app (debug build)
run *args:
    {{cargo}} run -- {{args}}

# Run the app (release build)
run-release *args:
    {{cargo}} run --release -- {{args}}

# Run with debug logging
debug *args:
    RUST_LOG=tfc_stream_manager=debug {{cargo}} run -- {{args}}

build:
    {{cargo}} build --release

test:
    {{cargo}} test

fmt:
    {{cargo}} fmt --all

lint:
    {{cargo}} fmt --all -- --check
    {{cargo}} clippy --all-targets -- -D warnings

# Run the same checks as CI
ci: lint test

# Build the pacman package on an Arch machine (packaging/*.pkg.tar.zst)
package:
    cd packaging && makepkg -f

# Release a version: bump Cargo.toml, commit, tag vVERSION and push. CI builds the package.
release version:
    #!/usr/bin/env sh
    set -eu
    case "{{version}}" in *.*.*) ;; *) echo "version like 1.3.0" >&2; exit 1 ;; esac
    [ "$(git rev-parse --abbrev-ref HEAD)" = main ] || { echo "not on main" >&2; exit 1; }
    [ -z "$(git status --porcelain)" ] || { echo "working tree not clean" >&2; exit 1; }
    sed -i.bak 's/^version = ".*"$/version = "{{version}}"/' Cargo.toml && rm Cargo.toml.bak
    cargo metadata --format-version 1 >/dev/null
    git commit -am "Release {{version}}"
    git tag "v{{version}}"
    git push origin main "v{{version}}"
