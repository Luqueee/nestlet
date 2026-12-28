#!/bin/sh
# Installs nestlet and nestletd from a GitHub release.
#   curl -fsSL https://github.com/tinfra-dev/nestlet/releases/latest/download/install.sh | sh
# NESTLET_VERSION=0.2.0 picks a release (default: the latest), NESTLET_INSTALL_DIR the target
# (default ~/.local/bin). On macOS that directory gets links: the files of each version are in
# ~/.local/share/nestlet/versions. NESTLET_DOWNLOAD_BASE replaces the release URL and exists for tests only.
set -eu

die() { echo "install.sh: $*" >&2; exit 1; }

case "$(uname -s)" in
  Linux)
    case "$(uname -m)" in
      x86_64 | amd64) target=x86_64-linux-musl ;;
      *) die "only x86-64 is supported (found $(uname -m))" ;;
    esac
    ;;
  Darwin)
    # A shell under Rosetta says x86_64 on Apple Silicon too.
    [ "$(uname -m)" = arm64 ] || [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] \
      || die "Apple Silicon is required (found an Intel Mac, $(uname -m))"
    target=aarch64-macos
    ;;
  *) die "only Linux x86-64 and macOS on Apple Silicon are supported (found $(uname -s) $(uname -m))" ;;
esac

repo=https://github.com/tinfra-dev/nestlet/releases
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

name=nestlet-$version-$target.tar.gz
echo "downloading nestlet $version"
if ! fetch "$base/$name" "$tmp/$name"; then
  # Releases from before macOS support have no archive for it, which is not a network failure.
  if [ "$target" = aarch64-macos ] && [ "$(curl -sL -o /dev/null -w '%{http_code}' "$base/$name")" = 404 ]; then
    die "release $version has no macOS build ($base/$name does not exist); nothing installed"
  fi
  die "cannot download $base/$name"
fi
fetch "$base/$name.sha256" "$tmp/$name.sha256" || die "cannot download $base/$name.sha256"
want=$(cut -d ' ' -f 1 "$tmp/$name.sha256")
[ "$(sha256 "$tmp/$name")" = "$want" ] || die "$name does not match its SHA-256 ($want); nothing installed"

if [ "$target" = aarch64-macos ]; then
  versions=${XDG_DATA_HOME:-${HOME:?HOME is not set}/.local/share}/nestlet/versions
  mkdir -p "$versions"
  versions=$(cd "$versions" && pwd -P)
  # Beside its final place, so that it moves there in one step. `old` is the version it replaces.
  new=$(mktemp -d "$versions/.new.XXXXXX")
  old=$new.old
  trap 'rm -rf "$tmp" "$new"
    if [ -d "$old" ] && [ ! -d "$versions/$version" ]; then mv "$old" "$versions/$version"; fi
    rm -rf "$old"' EXIT
  trap 'exit 1' HUP INT TERM
  tar -xzf "$tmp/$name" -C "$new"
  chmod 755 "$new"
  bin=$new/bin
else
  tar -xzf "$tmp/$name" -C "$tmp" bin/nestlet bin/nestletd
  bin=$tmp/bin
fi

# Generate every requested script before changing any installed files.
for shell in bash zsh fish; do
  if command -v "$shell" >/dev/null 2>&1; then
    "$bin/nestlet" completion "$shell" > "$tmp/$shell" || die "cannot generate $shell completion; nothing installed"
  fi
done

mkdir -p "$dir"
if [ "$target" = aarch64-macos ]; then
  linked=$(readlink "$dir/nestletd" || true)
  if [ -d "$versions/$version" ]; then mv "$versions/$version" "$old"; fi
  mv "$new" "$versions/$version"
  for b in nestlet nestletd; do
    ln -sf "$versions/$version/bin/$b" "$dir/$b.new" && mv -f "$dir/$b.new" "$dir/$b"
  done
  # Keep the version that was in use and delete the others. Without a previous version, delete nothing.
  previous=${linked%/bin/nestletd}
  if [ "${previous%/*}" = "$versions" ] && [ "$previous" != "$versions/$version" ]; then
    for v in "$versions"/*; do
      case "$v" in "$previous" | "$versions/$version") continue ;; esac
      if [ -f "$v/bin/nestletd" ] && [ ! -L "$v" ]; then rm -rf "$v"; fi
    done
  fi
else
  for b in nestlet nestletd; do
    cp "$bin/$b" "$dir/$b.new" && chmod 755 "$dir/$b.new" && mv -f "$dir/$b.new" "$dir/$b"
  done
fi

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
if [ "$target" = aarch64-macos ]; then
  echo "run: nestlet daemon install"
else
  echo "run: nestlet daemon install (or nestlet daemon install --user)"
fi
