#!/usr/bin/env bash
# Build NemuriXR's Linux packages (.deb, .rpm, .AppImage) the way releases are
# made: on Debian 12, so they run there and on anything newer. CI runs it in a
# `debian:12` container; to try it locally:
#
#   podman run --rm -v "$PWD":/src:Z -w /src debian:12 \
#     bash -c '.github/scripts/linux-release.sh deps && .github/scripts/linux-release.sh build'
#
#   deps   system packages, Rust, Node + pnpm (as root, in the container)
#   build  tests, then the packages into dist/ with their SHA256SUMS
set -euo pipefail
cd "$(dirname "$0")/../.."

NODE_VERSION=22.20.0
PNPM_VERSION=10

deps() {
  export DEBIAN_FRONTEND=noninteractive
  apt-get update
  apt-get install -y --no-install-recommends \
    build-essential ca-certificates curl wget file git pkg-config xz-utils xdg-utils \
    cmake python3 \
    libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
    libssl-dev libxdo-dev libdbus-1-dev
  if ! command -v rustup >/dev/null && [ ! -x "$HOME/.cargo/bin/rustup" ]; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  fi
  if ! node --version 2>/dev/null | grep -q "^v${NODE_VERSION%%.*}\."; then
    curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz" \
      | tar -xJ -C /usr/local --strip-components=1
  fi
  npm install -g "pnpm@${PNPM_VERSION}"
  curl -fsSL -o /usr/local/bin/appimagetool \
    https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x /usr/local/bin/appimagetool
}

# Tauri's AppImage needs a few fixes, so unpack it and pack it again:
# - It carries the build system's libwayland-*, and a newer Mesa can't set up
#   EGL next to them: WebKit's web process aborts, and the window stays empty
#   (invisible, being frameless). Every desktop has its own copy, so drop them.
# - Its .DirIcon is an absolute link into the build directory, so it points
#   nowhere on anyone else's machine and the AppImage shows no icon. Point it
#   at the biggest of the app's own icons instead (the 256x256 one).
# - Its Pango comes from this system but HarfBuzz is left to the host's, and
#   an older one (Ubuntu 22.04's) lacks what this Pango calls: the app dies at
#   launch. Bring this system's HarfBuzz along (about 1 MB).
# Unpacking makes every folder owner-only (and AppRun.wrapped comes as 0770):
# mounts that enforce permissions, like firejail's, then refuse to run it for
# anyone but root. Open them up before packing again.
fix_appimage() {
  local img work root icon
  img=$(realpath "$1")
  work=$(mktemp -d)
  root="$work/squashfs-root"
  (cd "$work" && "$img" --appimage-extract >/dev/null)
  rm -f "$root"/usr/lib/libwayland-*.so*
  cp -L /usr/lib/x86_64-linux-gnu/libharfbuzz.so.0 "$root/usr/lib/"
  # shellcheck disable=SC2012 # by size: the biggest file is the biggest icon
  icon=$(cd "$root" && ls -S usr/share/icons/hicolor/*/apps/*.png 2>/dev/null | head -n1)
  if [ -z "$icon" ]; then
    echo "No app icon in the AppImage for .DirIcon" >&2
    exit 1
  fi
  ln -sfn "$icon" "$root/.DirIcon"
  chmod -R go-w,a+rX "$root"
  ARCH=x86_64 appimagetool --no-appstream "$root" "$img"
  rm -rf "$work"
}

build() {
  # shellcheck disable=SC1091
  [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
  export APPIMAGE_EXTRACT_AND_RUN=1 # no FUSE in a container

  local version
  version=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' desktop/src-tauri/tauri.conf.json)
  # v1.1 for 1.1.0, v1.0.1 for 1.0.1.
  local tag=${GITHUB_REF_NAME:-}
  tag=${tag#v}
  if [ "${GITHUB_REF_TYPE:-}" = tag ] && [ "$tag" != "$version" ] && [ "$tag.0" != "$version" ]; then
    echo "Tag ${GITHUB_REF_NAME} doesn't match the app version ${version} (tauri.conf.json)" >&2
    exit 1
  fi

  # Release profile throughout: the overlay's build below reuses it.
  cargo test --release --locked --workspace
  (
    cd desktop
    pnpm install --frozen-lockfile
    pnpm check
    pnpm tauri build
    cd src-tauri
    cargo test --release --locked
  )

  rm -rf dist
  mkdir -p dist
  local bundle=desktop/src-tauri/target/release/bundle
  fix_appimage "$bundle"/appimage/*.AppImage
  cp "$bundle"/deb/*.deb "$bundle"/rpm/*.rpm "$bundle"/appimage/*.AppImage dist/
  (cd dist && sha256sum -- * >SHA256SUMS)
  ls -l dist
}

case "${1:-}" in
  deps) deps ;;
  build) build ;;
  *)
    echo "usage: $0 deps|build" >&2
    exit 2
    ;;
esac
