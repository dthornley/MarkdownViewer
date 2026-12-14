#!/bin/bash
# Builds a signed + notarized release and publishes it to GitHub Releases, including the
# files the in-app updater reads (the signed .app.tar.gz and latest.json).
#
#   ./scripts/release.sh            uses the version in package.json
#   ./scripts/release.sh 1.1.0      bumps package.json and Cargo.toml to 1.1.0 first
#   WINDOWS=1 ./scripts/release.sh  also cross-compiles and publishes the Windows installers
#                                   (needs the setup in scripts/dist-windows.sh)
#
# Needs: the Apple signing setup from scripts/dist.sh, `gh` logged in, and the updater private
# key at TAURI_SIGNING_PRIVATE_KEY_PATH (default ~/.tauri/markdownviewer.key). Create the key once
# with `npx tauri signer generate -w ~/.tauri/markdownviewer.key` and put the matching .pub in
# src-tauri/tauri.conf.json (plugins.updater.pubkey). Back the key up: without it no future
# release can be installed by the updater.
# Release notes come from RELEASE_NOTES.md if present, otherwise from the commits since the last tag.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:$PATH"

KEY="${TAURI_SIGNING_PRIVATE_KEY_PATH:-$HOME/.tauri/markdownviewer.key}"
[[ -f "$KEY" ]] || { echo "updater signing key not found at $KEY (see the comment at the top of this script)" >&2; exit 1; }
gh auth status >/dev/null 2>&1 || { echo "gh is not logged in" >&2; exit 1; }
REPO=$(gh repo view --json nameWithOwner --jq .nameWithOwner)

if [[ -n "${1:-}" ]]; then
  npm version "$1" --no-git-tag-version >/dev/null
  # Only the [package] table's version line (BSD sed has no GNU-style "0,/re/" address).
  sed -i '' -E "/^\[package\]/,/^\[/ s/^version = \".*\"/version = \"$1\"/" src-tauri/Cargo.toml
  grep -q "^version = \"$1\"" src-tauri/Cargo.toml || { echo "could not set the version in src-tauri/Cargo.toml" >&2; exit 1; }
  (cd src-tauri && cargo update -q -p markdown-viewer)   # keep Cargo.lock in step
fi
VERSION=$(node -p "require('./package.json').version")
TAG="v$VERSION"
ARCH=$(uname -m | sed 's/x86_64/x64/')
case "$ARCH" in arm64) TARGET=darwin-aarch64 ;; x64) TARGET=darwin-x86_64 ;; *) echo "unknown arch $ARCH" >&2; exit 1 ;; esac
export TARGET   # read by the latest.json step below

if git rev-parse "$TAG" >/dev/null 2>&1; then echo "tag $TAG already exists" >&2; exit 1; fi
# The push at the end must be a fast-forward, so refuse to start a long build from a stale branch.
git fetch -q origin
BRANCH=$(git rev-parse --abbrev-ref HEAD)
if [[ -n "$(git rev-list "HEAD..origin/$BRANCH" 2>/dev/null)" ]]; then
  echo "$BRANCH is behind origin/$BRANCH; pull first" >&2; exit 1
fi
if [[ -n "$(git status --porcelain)" ]]; then git add -A; git commit -q -m "v$VERSION"; fi

echo "==> Building $TAG (signed + notarized)..."
npm run dist --silent

APP="release/Markdown Viewer.app"
DMG="release/Markdown-Viewer-$VERSION-$ARCH.dmg"
ZIP="release/Markdown-Viewer-$VERSION-$ARCH.zip"
TAR="release/Markdown-Viewer-$VERSION-$ARCH.app.tar.gz"
for f in "$APP" "$DMG" "$ZIP"; do [[ -e "$f" ]] || { echo "missing $f" >&2; exit 1; }; done

echo "==> Signing the update archive..."
# The archive must hold the notarized, stapled app, so it is made here rather than by `tauri build`.
# COPYFILE_DISABLE stops BSD tar adding AppleDouble (._*) entries, which the updater cannot unpack.
COPYFILE_DISABLE=1 tar -czf "$TAR" -C release "Markdown Viewer.app"
python3 -c 'import sys,tarfile; sys.exit(any("/._" in n or n.startswith("._") for n in tarfile.open(sys.argv[1]).getnames()))' "$TAR" || { echo "update archive contains AppleDouble entries" >&2; exit 1; }
npx tauri signer sign -f "$KEY" -p "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" "$TAR" >/dev/null
[[ -f "$TAR.sig" ]] || { echo "signing produced no $TAR.sig" >&2; exit 1; }

# Windows: the updater downloads and runs the installer itself, so that is the file to sign.
WIN_ASSETS=()
if [[ "${WINDOWS:-}" == 1 ]]; then
  echo "==> Building the Windows installers..."
  ./scripts/dist-windows.sh
  for a in x64 arm64; do
    exe="release/Markdown-Viewer-$VERSION-$a-setup.exe"
    npx tauri signer sign -f "$KEY" -p "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" "$exe" >/dev/null
    [[ -f "$exe.sig" ]] || { echo "signing produced no $exe.sig" >&2; exit 1; }
    WIN_ASSETS+=("$exe" "$exe.sig")
  done
fi

if [[ -f RELEASE_NOTES.md ]]; then
  NOTES=$(cat RELEASE_NOTES.md)
else
  LAST=$(git describe --tags --abbrev=0 2>/dev/null || true)
  NOTES=$(git log --pretty='- %s' ${LAST:+$LAST..}HEAD | grep -v '^- v[0-9]' || true)
fi

node -e '
const fs = require("fs");
const [version, notes, sig, base, tar] = process.argv.slice(1);
const entry = (file) => ({ signature: fs.readFileSync(`release/${file}.sig`, "utf8").trim(), url: `${base}/${file}` });
const platforms = { [process.env.TARGET]: { signature: fs.readFileSync(sig, "utf8").trim(), url: `${base}/${tar}` } };
for (const [target, arch] of [["windows-x86_64", "x64"], ["windows-aarch64", "arm64"]]) {
  const file = `Markdown-Viewer-${version}-${arch}-setup.exe`;
  if (fs.existsSync(`release/${file}.sig`)) platforms[target] = entry(file);
}
fs.writeFileSync("release/latest.json", JSON.stringify({ version, notes, pub_date: new Date().toISOString(), platforms }, null, 2) + "\n");
' "$VERSION" "$NOTES" "$TAR.sig" "https://github.com/$REPO/releases/download/$TAG" "$(basename "$TAR")"

echo "==> Tagging and pushing..."
git tag -a "$TAG" -m "$TAG"
git push -q origin HEAD
git push -q origin "$TAG"

echo "==> Creating GitHub release $TAG..."
gh release create "$TAG" "$DMG" "$ZIP" "$TAR" "$TAR.sig" ${WIN_ASSETS[@]+"${WIN_ASSETS[@]}"} release/latest.json --title "Markdown Viewer $VERSION" --notes "$NOTES"
echo "==> Done: $(gh release view "$TAG" --json url --jq .url)"
