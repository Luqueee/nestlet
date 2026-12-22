#!/bin/sh
# Installs nestlet and nestletd from a GitHub release.
#   curl -fsSL https://github.com/Luqueee/nestlet/releases/latest/download/install.sh | sh
# NESTLET_VERSION=0.2.0 picks a release (default: the latest), NESTLET_INSTALL_DIR the target
# (default ~/.local/bin). NESTLET_DOWNLOAD_BASE replaces the release URL and exists for tests only.
set -eu

die() { echo "install.sh: $*" >&2; exit 1; }

[ "$(uname -s)" = Linux ] || die "only Linux is supported (found $(uname -s))"
case "$(uname -m)" in
  x86_64 | amd64) ;;
  *) die "only x86-64 is supported (found $(uname -m))" ;;
esac

repo=https://github.com/Luqueee/nestlet/releases
version=${NESTLET_VERSION:-}
version=${version#v}
if [ -n "${NESTLET_DOWNLOAD_BASE:-}" ]; then
  base=$NESTLET_DOWNLOAD_BASE
elif [ -n "$version" ]; then
  base=$repo/download/v$version
else
  base=$repo/latest/download
fi
base=${base%/}

if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL --retry 3 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -q -O "$2" "$1"; }
else
  die "curl or wget is required"
fi
if command -v sha256sum >/dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
  sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
  die "sha256sum or shasum is required"
fi

dir=${NESTLET_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

# The asset names carry the version, so without one ask where /releases/latest redirects to.
if [ -z "$version" ] && [ -z "${NESTLET_DOWNLOAD_BASE:-}" ]; then
  if command -v curl >/dev/null 2>&1; then
    url=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$repo/latest")
  else
    url=$(wget -q --max-redirect=0 -S -O /dev/null "$repo/latest" 2>&1 | sed -n 's/^ *Location: *//p' | tr -d '\r')
  fi
  version=${url##*/v}
  [ -n "$version" ] && [ "$version" != "$url" ] || die "cannot tell the latest release"
  base=$repo/download/v$version
fi
[ -n "$version" ] || die "NESTLET_VERSION is required with NESTLET_DOWNLOAD_BASE"

name=nestlet-$version-x86_64-linux-musl.tar.gz
echo "downloading nestlet $version"
fetch "$base/$name" "$tmp/$name" || die "cannot download $base/$name"
fetch "$base/$name.sha256" "$tmp/$name.sha256" || die "cannot download $base/$name.sha256"
want=$(cut -d ' ' -f 1 "$tmp/$name.sha256")
[ "$(sha256 "$tmp/$name")" = "$want" ] || die "$name does not match its SHA-256 ($want); nothing installed"

tar -xzf "$tmp/$name" -C "$tmp" bin/nestlet bin/nestletd

# Generate every requested script before changing any installed files.
for shell in bash zsh fish; do
  if command -v "$shell" >/dev/null 2>&1; then
    "$tmp/bin/nestlet" completion "$shell" > "$tmp/$shell" || die "cannot generate $shell completion; nothing installed"
  fi
done

mkdir -p "$dir"
for b in nestlet nestletd; do
  cp "$tmp/bin/$b" "$dir/$b.new" && chmod 755 "$dir/$b.new" && mv -f "$dir/$b.new" "$dir/$b"
done

data=${XDG_DATA_HOME:-${HOME:?HOME is not set}/.local/share}/nestlet
config=${XDG_CONFIG_HOME:-${HOME:?HOME is not set}/.config}
for shell in bash zsh fish; do
  [ -f "$tmp/$shell" ] || continue
  if [ "$shell" = fish ]; then
    mkdir -p "$config/fish/completions"
    cp "$tmp/fish" "$config/fish/completions/nestlet.fish"
    continue
  fi
  mkdir -p "$data"
  cp "$tmp/$shell" "$data/completion.$shell"
  # Quote the path as shell data, including any literal single quotes.
  quoted=$(printf '%s' "$data/completion.$shell" | sed "s/'/'\\\\''/g")
  if [ "$shell" = bash ]; then
    rc=$HOME/.bashrc
    line="[ -r '$quoted' ] && . '$quoted' # nestlet completion"
  else
    rc=${ZDOTDIR:-$HOME}/.zshrc
    line="(( \$+functions[compdef] )) || { autoload -Uz compinit && compinit; }; [ -r '$quoted' ] && . '$quoted' # nestlet completion"
  fi
  mkdir -p "$(dirname "$rc")"
  if [ -f "$rc" ] && grep -Fq '# nestlet completion' "$rc"; then
    NESTLET_COMPLETION_LINE=$line awk 'index($0, "# nestlet completion") { print ENVIRON["NESTLET_COMPLETION_LINE"]; next } { print }' "$rc" > "$tmp/rc"
    cat "$tmp/rc" > "$rc"
  else
    printf '\n%s\n' "$line" >> "$rc"
  fi
done
echo "installed nestlet and nestletd in $dir"
echo "open a new shell session to activate installed completions"
case ":$PATH:" in
  *":$dir:"*) ;;
  *) echo "warning: $dir is not on PATH; add it, e.g. export PATH=\"$dir:\$PATH\"" >&2 ;;
esac
echo "run: nestlet daemon install (or nestlet daemon install --user)"
