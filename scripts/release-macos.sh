#!/usr/bin/env bash
# Build AI Notetaker.app and its .dmg, with optional Developer ID signing and notarization
# driven entirely by environment variables. No credentials are ever hardcoded.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

usage() {
  cat <<'EOF'
Usage: scripts/release-macos.sh [--dry-run] [--help]

Builds the macOS app bundle (.app) and disk image (.dmg) for AI Notetaker.

Options:
  --dry-run   Run pre-flight checks and print signing/notarization readiness plus the
              planned steps. Builds, signs, and notarizes nothing.
  --help      Show this help and exit.

Environment:
  APPLE_SIGNING_IDENTITY          Developer ID Application identity for signing. When set,
                                  Tauri is invoked with bundle.macOS.signingIdentity = null
                                  so it uses this environment variable instead of the local
                                  ad-hoc default ("-"). Also used to verify the .app and sign
                                  the .dmg if Tauri did not already sign it.
  APPLE_NOTARY_PROFILE            Keychain profile for `notarytool --keychain-profile`
                                  (preferred when set).
  APPLE_ID, APPLE_TEAM_ID,        Apple ID notarization credentials, used only when
  APPLE_APP_SPECIFIC_PASSWORD     APPLE_NOTARY_PROFILE is unset and all three are set.

When no notarization credentials are set, Developer ID signing/notarization is skipped and
the local ad-hoc signed build is kept. For TCC-preserving local installs, use
./scripts/sign-local.sh (see --help) so Microphone, System Audio, and Calendar grants
survive rebuilds at /Applications/AI Notetaker.app.
EOF
}

DRY_RUN=0
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h)
      usage
      exit 0
      ;;
    --dry-run)
      DRY_RUN=1
      ;;
    *)
      echo "release-macos.sh: unknown option: $1" >&2
      echo "Run 'scripts/release-macos.sh --help' for usage." >&2
      exit 64
      ;;
  esac
  shift
done

say() {
  printf '%s\n' "$*"
}

section() {
  printf '\n== %s ==\n' "$*"
}

fail() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

print_cmd() {
  local out="  \$"
  local arg
  for arg in "$@"; do
    case "$arg" in
      ''|*[[:space:]]*|*'"'*|*"'"*|*'$'*|*'`'*|*'\'*)
        out="$out '$(printf '%s' "$arg" | sed "s/'/'\\\\''/g")'"
        ;;
      *)
        out="$out $arg"
        ;;
    esac
  done
  printf '%s\n' "$out"
}

# Same lookup logic as scripts/sign-local.sh: classify an identity from the two
# `security find-identity` outputs.
# Args: identity_name, all_identities_output (no -v), valid_identities_output (-v).
# Prints one tab-separated line:
#   valid<TAB><match> | untrusted<TAB><match> | missing
classify_signing_identity() {
  local identity="$1"
  local all_output="$2"
  local valid_output="$3"
  local quoted="\"$identity\""
  local valid_line all_line

  # -v lists only identities that are trusted/valid for code signing.
  valid_line="$(printf '%s\n' "$valid_output" | grep -F "$quoted" | head -n 1 || true)"
  if [ -n "$valid_line" ]; then
    printf 'valid\t%s\n' "$valid_line"
    return 0
  fi

  # Without -v, an untrusted self-signed certificate is still listed.
  all_line="$(printf '%s\n' "$all_output" | grep -F "$quoted" | head -n 1 || true)"
  if [ -n "$all_line" ]; then
    printf 'untrusted\t%s\n' "$all_line"
    return 0
  fi

  printf 'missing\n'
}

cd "$REPO_ROOT"

# Put the workspace-local Rust toolchain on PATH and keep builds memory-friendly.
# shellcheck source=scripts/env.sh
source scripts/env.sh
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

section "Pre-flight checks"

require_cmd() {
  local cmd="$1"
  local hint="$2"
  if ! command -v "$cmd" >/dev/null 2>&1; then
    fail "$cmd was not found on PATH. $hint"
  fi
}

require_cmd node "Install Node.js (which includes npm) and re-run."
require_cmd npm "Install Node.js (which includes npm) and re-run."
require_cmd cargo "Run 'source scripts/env.sh' from the repository root, or install the Rust toolchain."
require_cmd swiftc "Install the Xcode Command Line Tools with: xcode-select --install"

[ -f "$REPO_ROOT/src-tauri/entitlements.plist" ] || fail "Missing src-tauri/entitlements.plist."
[ -f "$REPO_ROOT/src-tauri/icons/icon.icns" ] || fail "Missing src-tauri/icons/icon.icns. Regenerate the icon set before releasing."
[ -d "$REPO_ROOT/node_modules" ] || fail "node_modules is missing. Install dependencies with: npm ci (or npm install)."
[ -x "$REPO_ROOT/node_modules/.bin/tauri" ] || fail "Local Tauri CLI not found at node_modules/.bin/tauri. Install dependencies with: npm ci."

EVICTED_FILE="$(find node_modules -flags +dataless 2>/dev/null | head -n 1 || true)"
if [ -n "$EVICTED_FILE" ]; then
  fail "node_modules contains iCloud-dataless (evicted) files, e.g.:
  $EVICTED_FILE
Restore them before building:
  brctl download \"$REPO_ROOT/node_modules\"
  # or reinstall cleanly: rm -rf node_modules && npm ci
Keeping the checkout outside iCloud Drive (or using a *.nosync folder) avoids eviction."
fi

say "  ok: node $(node --version)"
say "  ok: npm $(npm --version)"
say "  ok: cargo $(cargo --version | awk '{print $2}')"
say "  ok: swiftc ($(command -v swiftc))"
say "  ok: src-tauri/entitlements.plist"
say "  ok: src-tauri/icons/icon.icns"
say "  ok: node_modules present, local Tauri CLI present, no iCloud-dataless files"

# Resolve target directory (matches src-tauri/.cargo/config.toml unless CARGO_TARGET_DIR is set).
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  case "$CARGO_TARGET_DIR" in
    /*) TARGET_DIR="$CARGO_TARGET_DIR" ;;
    *) TARGET_DIR="$REPO_ROOT/src-tauri/$CARGO_TARGET_DIR" ;;
  esac
else
  TARGET_DIR="$REPO_ROOT/src-tauri/target.nosync"
fi

APP_PATH="$TARGET_DIR/release/bundle/macos/AI Notetaker.app"
DMG_DIR="$TARGET_DIR/release/bundle/dmg"

SIGN_IDENTITY="${APPLE_SIGNING_IDENTITY:-}"
NOTARY_PROFILE="${APPLE_NOTARY_PROFILE:-}"
APPLE_ID_VALUE="${APPLE_ID:-}"
TEAM_ID_VALUE="${APPLE_TEAM_ID:-}"
APPLE_PW_VALUE="${APPLE_APP_SPECIFIC_PASSWORD:-}"

BUILD_CMD=(npx tauri build --bundles app,dmg)
if [ -n "$SIGN_IDENTITY" ]; then
  BUILD_CMD+=(--config '{"bundle":{"macOS":{"signingIdentity":null}}}')
fi

if [ -n "$NOTARY_PROFILE" ]; then
  NOTARY_MODE="profile"
elif [ -n "$APPLE_ID_VALUE" ] && [ -n "$TEAM_ID_VALUE" ] && [ -n "$APPLE_PW_VALUE" ]; then
  NOTARY_MODE="apple-id"
elif [ -n "$APPLE_ID_VALUE" ] || [ -n "$TEAM_ID_VALUE" ] || [ -n "$APPLE_PW_VALUE" ]; then
  NOTARY_MODE="incomplete"
else
  NOTARY_MODE="none"
fi

section "Signing and notarization readiness"

if [ -n "$SIGN_IDENTITY" ]; then
  say "  Signing:      Developer ID via APPLE_SIGNING_IDENTITY=\"$SIGN_IDENTITY\""
  say "                (Tauri gets --config '{\"bundle\":{\"macOS\":{\"signingIdentity\":null}}}')"
  KEYCHAIN_ALL="$(security find-identity -p codesigning 2>/dev/null || true)"
  KEYCHAIN_VALID="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  IDENTITY_CLASSIFICATION="$(classify_signing_identity "$SIGN_IDENTITY" "$KEYCHAIN_ALL" "$KEYCHAIN_VALID")"
  IDENTITY_STATE="$(printf '%s\n' "$IDENTITY_CLASSIFICATION" | cut -f1)"
  case "$IDENTITY_STATE" in
    valid)
      say "                identity found in Keychain and trusted for code signing"
      ;;
    untrusted)
      say "  Warning:      identity \"$SIGN_IDENTITY\" is listed in Keychain but is NOT trusted for code signing."
      say "                Trust it in Keychain Access: double-click the certificate → Trust → Code Signing: Always Trust"
      ;;
    *)
      say "  Warning:      identity \"$SIGN_IDENTITY\" was not found in Keychain; codesign will fail."
      ;;
  esac
else
  say "  Signing:      local ad-hoc (signingIdentity \"-\" from tauri.conf.json)"
fi

case "$NOTARY_MODE" in
  profile)
    say "  Notarization: APPLE_NOTARY_PROFILE=\"$NOTARY_PROFILE\" (notarytool keychain profile)"
    ;;
  apple-id)
    say "  Notarization: Apple ID credentials (APPLE_ID=\"$APPLE_ID_VALUE\", APPLE_TEAM_ID=\"$TEAM_ID_VALUE\", APPLE_APP_SPECIFIC_PASSWORD set/hidden)"
    ;;
  incomplete)
    say "  Notarization: incomplete Apple ID credentials; need all of APPLE_ID, APPLE_TEAM_ID, APPLE_APP_SPECIFIC_PASSWORD (or APPLE_NOTARY_PROFILE)"
    ;;
  none)
    say "  Notarization: disabled (no APPLE_NOTARY_PROFILE or Apple ID credentials set)"
    ;;
esac

if [ "$NOTARY_MODE" != "none" ] && [ -z "$SIGN_IDENTITY" ]; then
  say "  Warning:      notarization requires a Developer ID-signed app; set APPLE_SIGNING_IDENTITY too."
fi

if [ "$DRY_RUN" -eq 1 ]; then
  section "Planned steps (--dry-run: nothing was built, signed, or notarized)"
  STEP=1
  say "  $STEP. Build .app and .dmg:"
  print_cmd "${BUILD_CMD[@]}"
  STEP=$((STEP + 1))

  if [ -n "$SIGN_IDENTITY" ]; then
    say "  $STEP. Verify signed .app:"
    print_cmd codesign --verify --deep --strict --verbose=2 "$APP_PATH"
    STEP=$((STEP + 1))
    say "  $STEP. Sign the built .dmg with APPLE_SIGNING_IDENTITY if Tauri did not already sign it:"
    print_cmd codesign --force --sign "$SIGN_IDENTITY" "$DMG_DIR/<built>.dmg"
    STEP=$((STEP + 1))
  else
    say "  $STEP. Keep the ad-hoc signed .app from tauri.conf.json (no Developer ID signing)."
    STEP=$((STEP + 1))
  fi

  case "$NOTARY_MODE" in
    profile)
      say "  $STEP. Notarize and staple the .dmg:"
      print_cmd xcrun notarytool submit "$DMG_DIR/<built>.dmg" --keychain-profile "$NOTARY_PROFILE" --wait
      print_cmd xcrun stapler staple "$DMG_DIR/<built>.dmg"
      STEP=$((STEP + 1))
      ;;
    apple-id)
      say "  $STEP. Notarize and staple the .dmg (password read from APPLE_APP_SPECIFIC_PASSWORD):"
      print_cmd xcrun notarytool submit "$DMG_DIR/<built>.dmg" --apple-id "$APPLE_ID_VALUE" --team-id "$TEAM_ID_VALUE" --password '$APPLE_APP_SPECIFIC_PASSWORD' --wait
      print_cmd xcrun stapler staple "$DMG_DIR/<built>.dmg"
      STEP=$((STEP + 1))
      ;;
    incomplete)
      say "  $STEP. Notarization skipped: incomplete Apple ID credentials."
      say "     Set all of APPLE_ID, APPLE_TEAM_ID, APPLE_APP_SPECIFIC_PASSWORD, or APPLE_NOTARY_PROFILE."
      say "     For a TCC-preserving local install, run: ./scripts/sign-local.sh"
      STEP=$((STEP + 1))
      ;;
    none)
      say "  $STEP. Developer ID signing/notarization skipped: no credentials set."
      say "     For a TCC-preserving local install, run: ./scripts/sign-local.sh"
      STEP=$((STEP + 1))
      ;;
  esac

  say "  $STEP. Report .app and .dmg sizes in MiB and SHA-256 checksums for the .dmg and the"
  say "     main executable inside .app."
  say ""
  say "Expected artifacts:"
  say "  .app: $APP_PATH"
  say "  .dmg: $DMG_DIR/*.dmg"
  exit 0
fi

section "Building .app and .dmg"
print_cmd "${BUILD_CMD[@]}"
"${BUILD_CMD[@]}"

[ -d "$APP_PATH" ] || fail "Build finished but the app bundle was not found at: $APP_PATH"
DMG_PATH="$(find "$DMG_DIR" -maxdepth 1 -type f -name '*.dmg' -print 2>/dev/null | sort | tail -n 1 || true)"
[ -n "$DMG_PATH" ] || fail "Build finished but no .dmg was found in: $DMG_DIR"
say "  .app: $APP_PATH"
say "  .dmg: $DMG_PATH"

if [ -n "$SIGN_IDENTITY" ]; then
  section "Verifying signed .app and signing .dmg if needed"
  codesign --verify --deep --strict --verbose=2 "$APP_PATH"
  say "  .app signature verified."
  if codesign --verify --strict "$DMG_PATH" >/dev/null 2>&1; then
    say "  .dmg is already signed; verifying."
    codesign --verify --strict --verbose=2 "$DMG_PATH"
  else
    say "  Signing .dmg with \"$SIGN_IDENTITY\"..."
    codesign --force --sign "$SIGN_IDENTITY" "$DMG_PATH"
    codesign --verify --strict --verbose=2 "$DMG_PATH"
  fi
else
  section "Signing"
  say "  APPLE_SIGNING_IDENTITY is not set; keeping the local ad-hoc signed .app from tauri.conf.json."
fi

section "Notarization"
case "$NOTARY_MODE" in
  profile)
    xcrun notarytool submit "$DMG_PATH" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$DMG_PATH"
    ;;
  apple-id)
    xcrun notarytool submit "$DMG_PATH" --apple-id "$APPLE_ID_VALUE" --team-id "$TEAM_ID_VALUE" --password "$APPLE_PW_VALUE" --wait
    xcrun stapler staple "$DMG_PATH"
    ;;
  incomplete)
    say "  Developer ID signing/notarization skipped: incomplete Apple ID credentials."
    say "  Set all of APPLE_ID, APPLE_TEAM_ID, APPLE_APP_SPECIFIC_PASSWORD, or APPLE_NOTARY_PROFILE."
    say "  For a TCC-preserving local install, run: ./scripts/sign-local.sh"
    ;;
  none)
    say "  Developer ID signing/notarization skipped: no APPLE_NOTARY_PROFILE or Apple ID credentials set."
    say "  For a TCC-preserving local install, run: ./scripts/sign-local.sh"
    say "  then install the signed app at /Applications/AI Notetaker.app."
    ;;
esac

section "Artifacts"
APP_KIB="$(du -sk "$APP_PATH" | awk '{print $1}')"
DMG_BYTES="$(stat -f '%z' "$DMG_PATH")"

EXEC_NAME="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$APP_PATH/Contents/Info.plist" 2>/dev/null || true)"
if [ -z "$EXEC_NAME" ]; then
  EXEC_NAME="ai-notetaker"
fi
EXEC_PATH="$APP_PATH/Contents/MacOS/$EXEC_NAME"
[ -f "$EXEC_PATH" ] || fail "Main executable not found inside app bundle: $EXEC_PATH"

say "  .app:      $APP_PATH"
awk -v kib="$APP_KIB" 'BEGIN { printf "  .app size: %.2f MiB\n", kib / 1024 }'
say "  .dmg:      $DMG_PATH"
awk -v bytes="$DMG_BYTES" 'BEGIN { printf "  .dmg size: %.2f MiB\n", bytes / 1048576 }'
say "  executable: $EXEC_PATH"
say ""
say "SHA-256 checksums:"
shasum -a 256 "$DMG_PATH"
shasum -a 256 "$EXEC_PATH"
