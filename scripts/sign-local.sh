#!/usr/bin/env bash
# Sign a local AI Notetaker.app build with a stable local identity so macOS TCC grants
# (Microphone, System Audio, Calendar) survive rebuilds.
#
# This script is strictly non-destructive: it NEVER creates, imports, or trusts certificates,
# and NEVER writes to any Keychain. It only reads the Keychain identity list with
# `security find-identity -v -p codesigning`.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
ENTITLEMENTS="$REPO_ROOT/src-tauri/entitlements.plist"
SIGNING_IDENTITY="${SIGNING_IDENTITY:-AI Notetaker Local Dev}"

usage() {
  cat <<EOF
Usage: scripts/sign-local.sh [--check] [--help] [PATH_TO_APP]

Sign a local build of AI Notetaker with a stable local code-signing identity so macOS
Microphone, System Audio, and Calendar permissions (TCC) survive rebuilds.

Options:
  --check   Check that the signing identity exists in the login Keychain, then exit 0.
            Does not sign anything and never modifies the Keychain.
  --help    Show this help and exit.

Arguments:
  PATH_TO_APP   Optional path to the .app bundle to sign. Defaults to:
                \${CARGO_TARGET_DIR:-\$REPO_ROOT/src-tauri/target.nosync}/release/bundle/macos/AI Notetaker.app
                falling back to \$REPO_ROOT/src-tauri/target/release/bundle/macos/AI Notetaker.app

Environment:
  SIGNING_IDENTITY   Code-signing identity name (default: "AI Notetaker Local Dev").

If the identity is missing, this script prints the exact Keychain Access steps to create it
once and exits with status 2. It never creates certificates or changes Keychain settings.
EOF
}

CHECK_ONLY=0
APP_ARG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h)
      usage
      exit 0
      ;;
    --check)
      CHECK_ONLY=1
      ;;
    -*)
      echo "sign-local.sh: unknown option: $1" >&2
      echo "Run 'scripts/sign-local.sh --help' for usage." >&2
      exit 64
      ;;
    *)
      if [ -n "$APP_ARG" ]; then
        echo "sign-local.sh: only one .app path may be given" >&2
        exit 64
      fi
      APP_ARG="$1"
      ;;
  esac
  shift
done

# Read-only Keychain lookup. This is the only Keychain interaction in the script.
IDENTITIES="$(security find-identity -v -p codesigning 2>/dev/null || true)"
IDENTITY_LINE="$(printf '%s\n' "$IDENTITIES" | grep -F "\"$SIGNING_IDENTITY\"" | head -n 1 || true)"

if [ -z "$IDENTITY_LINE" ]; then
  cat >&2 <<EOF
Error: code-signing identity "$SIGNING_IDENTITY" was not found in your Keychain.

This script will not modify your Keychain. Create the identity by hand, once, in Keychain Access:

  1. Open Keychain Access (/System/Applications/Utilities/Keychain Access.app).
  2. Menu: Keychain Access → Certificate Assistant → Create a Certificate…
  3. Name: $SIGNING_IDENTITY
     (for the default identity use "AI Notetaker Local Dev"; or your custom SIGNING_IDENTITY)
  4. Identity Type: Self Signed Root
     Certificate Type: Code Signing
     Keychain: login
  5. Click Create, then re-run scripts/sign-local.sh.

Nothing was changed. After creating the certificate, verify it with:
  scripts/sign-local.sh --check
EOF
  exit 2
fi

if [ "$CHECK_ONLY" -eq 1 ]; then
  echo "Found signing identity in Keychain:"
  echo "  $IDENTITY_LINE"
  echo "No files were signed (--check)."
  exit 0
fi

# Resolve the .app bundle to sign.
DEFAULT_PRIMARY="${CARGO_TARGET_DIR:-$REPO_ROOT/src-tauri/target.nosync}/release/bundle/macos/AI Notetaker.app"
DEFAULT_FALLBACK="$REPO_ROOT/src-tauri/target/release/bundle/macos/AI Notetaker.app"
if [ -n "$APP_ARG" ]; then
  APP_PATH="$APP_ARG"
elif [ -d "$DEFAULT_PRIMARY" ]; then
  APP_PATH="$DEFAULT_PRIMARY"
elif [ -d "$DEFAULT_FALLBACK" ]; then
  APP_PATH="$DEFAULT_FALLBACK"
else
  APP_PATH="$DEFAULT_PRIMARY"
fi

if [ ! -d "$APP_PATH" ]; then
  echo "Error: app bundle not found: $APP_PATH" >&2
  echo "Build it first, for example: ./scripts/release-macos.sh" >&2
  exit 1
fi

if [ ! -f "$ENTITLEMENTS" ]; then
  echo "Error: entitlements plist not found: $ENTITLEMENTS" >&2
  exit 1
fi

echo "Signing identity:  $SIGNING_IDENTITY"
echo "App bundle:        $APP_PATH"
echo "Entitlements:      $ENTITLEMENTS"

codesign --force --deep --options runtime --entitlements "$ENTITLEMENTS" --sign "$SIGNING_IDENTITY" "$APP_PATH"
codesign --verify --deep --strict --verbose=2 "$APP_PATH"

cat <<EOF

Signature verified.

Install to /Applications with:

  rm -rf "/Applications/AI Notetaker.app"
  cp -R "$APP_PATH" "/Applications/AI Notetaker.app"
  open "/Applications/AI Notetaker.app"

(If /Applications is not writable by your user, prefix the rm and cp commands with sudo.)

Keeping the same signing identity ("$SIGNING_IDENTITY") and installing at the same path,
/Applications/AI Notetaker.app, preserves macOS Microphone, System Audio, and Calendar
TCC grants across rebuilds. It also keeps the MCP --mcp-stdio executable path stable at
/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker.
EOF
