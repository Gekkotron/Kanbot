#!/bin/sh
# Install kanbot from the GitHub Releases of Gekkotron/Kanbot.
#
#   curl -fsSL https://raw.githubusercontent.com/Gekkotron/Kanbot/main/install.sh | sh
#
# KANBOT_VERSION     release tag to install, e.g. v0.1.0 (default: the latest release)
# KANBOT_INSTALL_DIR where to put the binary (default: $HOME/.local/bin)
set -eu

REPO="Gekkotron/Kanbot"

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

need() { command -v "$1" >/dev/null 2>&1 || die "$1 is required"; }

detect_target() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$os" in
    Darwin) os_part="apple-darwin" ;;
    Linux) os_part="unknown-linux-gnu" ;;
    *) die "unsupported OS: $os (Kanbot ships for macOS and Linux)" ;;
  esac
  case "$arch" in
    arm64 | aarch64) arch_part="aarch64" ;;
    x86_64 | amd64) arch_part="x86_64" ;;
    *) die "unsupported architecture: $arch" ;;
  esac
  printf '%s-%s' "$arch_part" "$os_part"
}

latest_tag() {
  # The redirect of /releases/latest names the newest non-pre-release tag.
  url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest") ||
    die "cannot reach GitHub"
  tag=${url##*/}
  case "$tag" in
    v*) printf '%s' "$tag" ;;
    *) die "no release found; set KANBOT_VERSION" ;;
  esac
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  else
    die "sha256sum or shasum is required to verify the download"
  fi
}

main() {
  need curl
  need tar
  need uname

  target=$(detect_target)
  tag=${KANBOT_VERSION:-$(latest_tag)}
  dest=${KANBOT_INSTALL_DIR:-$HOME/.local/bin}
  name="kanbot-$tag-$target"
  base="https://github.com/$REPO/releases/download/$tag"

  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT INT TERM

  say "Downloading $name"
  curl -fsSL -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" ||
    die "cannot download $base/$name.tar.gz (is $tag a release with a $target build?)"
  curl -fsSL -o "$tmp/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" ||
    die "cannot download the checksum file"

  expected=$(cut -d ' ' -f 1 "$tmp/$name.tar.gz.sha256")
  actual=$(sha256_of "$tmp/$name.tar.gz")
  [ -n "$expected" ] && [ "$expected" = "$actual" ] ||
    die "checksum mismatch for $name.tar.gz (expected $expected, got $actual)"

  tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
  [ -f "$tmp/$name/kanbot" ] || die "the archive has no kanbot binary"

  mkdir -p "$dest"
  cp "$tmp/$name/kanbot" "$dest/kanbot.new"
  chmod 755 "$dest/kanbot.new"
  mv "$dest/kanbot.new" "$dest/kanbot"

  say "Installed kanbot $tag to $dest/kanbot"
  case ":$PATH:" in
    *":$dest:"*) ;;
    *) say "Add $dest to your PATH to run it." ;;
  esac
}

main "$@"
