#!/bin/sh
# Install the `meta` binary from GitHub releases.
#   curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh
#   ... | sh -s -- --version v0.1.0 --to /usr/local/bin
set -eu

REPO="karamage/meta-lang"
VERSION="latest"
TO="${INSTALL_DIR:-${HOME}/.local/bin}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version) VERSION="$2"; shift 2 ;;
    --to) TO="$2"; shift 2 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

os=$(uname -s)
arch=$(uname -m)
case "$os-$arch" in
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-gnu ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  Darwin-arm64) target=aarch64-apple-darwin ;;
  *)
    echo "no prebuilt binary for $os-$arch; install from source instead:" >&2
    echo "  cargo install --locked --git https://github.com/$REPO meta-lang" >&2
    exit 1
    ;;
esac

if [ "$VERSION" = "latest" ]; then
  base_url="https://github.com/$REPO/releases/latest/download"
else
  base_url="https://github.com/$REPO/releases/download/$VERSION"
fi
url="$base_url/meta-$target.tar.gz"
sha_url="$url.sha256"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "downloading $url"
curl -fsSL "$url" -o "$tmp/meta.tar.gz"
if curl -fsSL "$sha_url" -o "$tmp/meta.tar.gz.sha256" 2>/dev/null; then
  expected=$(awk '{print $1}' "$tmp/meta.tar.gz.sha256")
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/meta.tar.gz" | awk '{print $1}')
  elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$tmp/meta.tar.gz" | awk '{print $1}')
  else
    actual=""
  fi
  if [ -n "$actual" ] && [ "$actual" != "$expected" ]; then
    echo "error: sha256 checksum mismatch for $url (expected $expected, got $actual)" >&2
    exit 1
  fi
fi
tar -xzf "$tmp/meta.tar.gz" -C "$tmp"
mkdir -p "$TO"
cp "$tmp/meta" "$TO/meta"
chmod 755 "$TO/meta"
echo "installed $("$TO/meta" --version) to $TO/meta"
case ":$PATH:" in
  *":$TO:"*) ;;
  *) echo "note: add $TO to your PATH" ;;
esac
