#!/bin/bash
# Cross-compiles the Windows app on this Mac and puts its installers in release/.
#
#   ./scripts/dist-windows.sh              x64 and ARM64 installers
#   ./scripts/dist-windows.sh x64          just one (x64 or arm64)
#
# One-time setup:
#   brew install llvm lld nsis
#   rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc
#   cargo install --locked cargo-xwin
# The first build downloads the Microsoft CRT and Windows SDK through cargo-xwin, which means
# accepting their licence (https://go.microsoft.com/fwlink/?LinkId=2086102).
#
# The installers are not Authenticode signed, so Windows SmartScreen warns on first run
# ("More info" then "Run anyway"). Unlike dist.sh this adds to release/ without clearing it,
# so release.sh can run it after the macOS build.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/llvm/bin:/opt/homebrew/opt/lld/bin:$PATH"

# makensis aborts with std::bad_alloc ("Generating language tables...") when the locale's
# character set is not UTF-8, as in a shell with no LANG.
case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in *UTF-8*|*utf8*) ;; *) export LC_ALL=en_US.UTF-8 ;; esac

for tool in cargo-xwin makensis clang-cl lld-link llvm-rc; do
  command -v "$tool" >/dev/null || { echo "$tool not found; see the setup notes at the top of $0" >&2; exit 1; }
done

PRODUCT="Markdown Viewer"
VERSION=$(node -p "require('./package.json').version")
OUT="release"
mkdir -p "$OUT"

build() {
  local arch=$1 target compiler
  case "$arch" in
    x64) target=x86_64-pc-windows-msvc; compiler=clang-cl ;;
    # ring's ARM64 assembly is built with plain clang, which rejects the flags cargo-xwin's
    # default clang-cl backend passes.
    arm64) target=aarch64-pc-windows-msvc; compiler=clang ;;
    *) echo "unknown architecture $arch (x64 or arm64)" >&2; exit 1 ;;
  esac
  rustup target list --installed | grep -qx "$target" || { echo "run: rustup target add $target" >&2; exit 1; }
  echo "==> Building $PRODUCT $VERSION for Windows $arch..."
  XWIN_CROSS_COMPILER=$compiler npx tauri build --runner cargo-xwin --target "$target" --bundles nsis
  local built="src-tauri/target/$target/release/bundle/nsis/${PRODUCT}_${VERSION}_${arch}-setup.exe"
  [[ -f "$built" ]] || { echo "missing $built" >&2; exit 1; }
  cp "$built" "$OUT/${PRODUCT// /-}-$VERSION-$arch-setup.exe"   # no spaces: GitHub rewrites them in release asset names
}

if [[ $# -eq 0 ]]; then set -- x64 arm64; fi
for arch in "$@"; do build "$arch"; done
echo "==> Done:"; ls -1 "$OUT" | grep -- '-setup\.exe$'
