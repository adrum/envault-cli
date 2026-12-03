#!/bin/sh
# Installs the Envault CLI from GitHub Releases:
#   curl -fsSL https://raw.githubusercontent.com/adrum/envault-cli/main/install.sh | sh
#
# ENVAULT_INSTALL_DIR  where to put the binary (default: ~/.local/bin)
# ENVAULT_VERSION      a release tag to install instead of the latest, e.g. v0.1.0
set -eu

repo="adrum/envault-cli"
install_dir="${ENVAULT_INSTALL_DIR:-$HOME/.local/bin}"

fail() { printf 'envault: %s\n' "$1" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os="apple-darwin" ;;
  Linux) os="unknown-linux-musl" ;;
  *) fail "unsupported system $(uname -s). Download a build from https://github.com/$repo/releases" ;;
esac

case "$(uname -m)" in
  arm64 | aarch64) arch="aarch64" ;;
  x86_64 | amd64) arch="x86_64" ;;
  *) fail "unsupported CPU $(uname -m)" ;;
esac

asset="envault-$arch-$os"
if [ -n "${ENVAULT_VERSION:-}" ]; then
  base="https://github.com/$repo/releases/download/$ENVAULT_VERSION"
else
  base="https://github.com/$repo/releases/latest/download"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

printf 'Downloading %s...\n' "$asset"
curl -fsSL "$base/$asset" -o "$tmp/envault" || fail "couldn't download $base/$asset"
curl -fsSL "$base/$asset.sha256" -o "$tmp/envault.sha256" || fail "couldn't download the checksum"

expected="$(cut -d ' ' -f 1 < "$tmp/envault.sha256")"
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/envault" | cut -d ' ' -f 1)"
else
  actual="$(shasum -a 256 "$tmp/envault" | cut -d ' ' -f 1)"
fi
[ "$expected" = "$actual" ] || fail "checksum mismatch (expected $expected, got $actual); nothing was installed"

mkdir -p "$install_dir"
chmod 755 "$tmp/envault"
mv "$tmp/envault" "$install_dir/envault"

printf 'Installed %s to %s\n' "$("$install_dir/envault" --version)" "$install_dir/envault"

case ":$PATH:" in
  *":$install_dir:"*) ;;
  *) printf '\n%s is not on your PATH. Add this to your shell profile:\n  export PATH="%s:$PATH"\n' "$install_dir" "$install_dir" ;;
esac
