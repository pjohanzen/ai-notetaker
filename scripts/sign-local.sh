#!/usr/bin/env bash
# Sign a local AI Notetaker.app build with a stable local identity so macOS TCC grants
# (Microphone, System Audio, Calendar) survive rebuilds.
#
# This script is strictly non-destructive: it NEVER creates, imports, or trusts certificates,
# and NEVER writes to any Keychain. It only reads the Keychain identity lists with
# `security find-identity -p codesigning` and `security find-identity -v -p codesigning`.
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
  --check   Check that the signing identity exists and is trusted for code signing, then
            exit 0. Does not sign anything and never modifies the Keychain.
  --help    Show this help and exit.

Arguments:
  PATH_TO_APP   Optional path to the .app bundle to sign. Defaults to:
                \${CARGO_TARGET_DIR:-\$REPO_ROOT/src-tauri/target.nosync}/release/bundle/macos/AI Notetaker.app
                falling back to \$REPO_ROOT/src-tauri/target/release/bundle/macos/AI Notetaker.app

Environment:
  SIGNING_IDENTITY   Code-signing identity name (default: "AI Notetaker Local Dev").

If the identity is missing or not trusted, this script prints the exact Keychain Access
steps to create/trust it and exits with status 2. It never creates certificates or
changes Keychain trust settings.
EOF
}

# Classify an identity from the two `security find-identity` outputs.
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

# Resolve the identity from the two Keychain outputs. On success prints the matched
# identity line. If listed but untrusted, or missing, prints manual instructions to stderr
# and exits 2 without touching the Keychain.
# Args: identity_name, all_identities_output (no -v), valid_identities_output (-v).
resolve_signing_identity() {
  local identity="$1"
  local all_output="$2"
  local valid_output="$3"
  local classification state line

  classification="$(classify_signing_identity "$identity" "$all_output" "$valid_output")"
  state="$(printf '%s\n' "$classification" | cut -f1)"
  line="$(printf '%s\n' "$classification" | cut -f2-)"

  case "$state" in
    valid)
      printf '%s\n' "$line"
      return 0
      ;;
    untrusted)
      cat >&2 <<EOF
Error: code-signing identity "$identity" is listed in your Keychain but is not trusted for code signing.

A self-signed certificate is listed but is not valid for signing until you trust it by hand.
This script never changes Keychain trust settings.

Trust it once in Keychain Access:
  1. Open Keychain Access (/System/Applications/Utilities/Keychain Access.app).
  2. Double-click the "$identity" certificate.
  3. Open Trust → set "Code Signing" to "Always Trust"
     (Keychain Access → double-click the certificate → Trust → Code Signing: Always Trust).
     Enter your admin password if prompted.
  4. Re-run scripts/sign-local.sh --check, then scripts/sign-local.sh.

Listed identity (not trusted):
  $line

Nothing was changed.
EOF
      exit 2
      ;;
    *)
      cat >&2 <<EOF
Error: code-signing identity "$identity" was not found in your Keychain.

This script will not modify your Keychain. Create the identity by hand, once, in Keychain Access:

  1. Open Keychain Access (/System/Applications/Utilities/Keychain Access.app).
  2. Menu: Keychain Access → Certificate Assistant → Create a Certificate…
  3. Name: $identity
     (for the default identity use "AI Notetaker Local Dev"; or your custom SIGNING_IDENTITY)
  4. Identity Type: Self Signed Root
     Certificate Type: Code Signing
     Keychain: login
  5. Click Create, then double-click the new certificate in Keychain Access and open Trust.
     Set "Code Signing" to "Always Trust"
     (Keychain Access → double-click the certificate → Trust → Code Signing: Always Trust).
     Enter your admin password if prompted.
  6. Re-run scripts/sign-local.sh.

Nothing was changed. After creating and trusting the certificate, verify it with:
  scripts/sign-local.sh --check
EOF
      exit 2
      ;;
  esac
}

main() {
  local CHECK_ONLY=0
  local APP_ARG=""
  local all_identities valid_identities identity_line
  local default_primary default_fallback app_path
  local arg

  while [ $# -gt 0 ]; do
    arg="$1"
    case "$arg" in
      --help|-h)
        usage
        exit 0
        ;;
      --check)
        CHECK_ONLY=1
        ;;
      -*)
        echo "sign-local.sh: unknown option: $arg" >&2
        echo "Run 'scripts/sign-local.sh --help' for usage." >&2
        exit 64
        ;;
      *)
        if [ -n "$APP_ARG" ]; then
          echo "sign-local.sh: only one .app path may be given" >&2
          exit 64
        fi
        APP_ARG="$arg"
        ;;
    esac
    shift
  done

  # Read-only Keychain lookups. These are the only Keychain interactions in the script.
  all_identities="$(security find-identity -p codesigning 2>/dev/null || true)"
  valid_identities="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  identity_line="$(resolve_signing_identity "$SIGNING_IDENTITY" "$all_identities" "$valid_identities")"

  if [ "$CHECK_ONLY" -eq 1 ]; then
    echo "Found trusted signing identity in Keychain:"
    echo "  $identity_line"
    echo "No files were signed (--check)."
    exit 0
  fi

  # Resolve the .app bundle to sign.
  default_primary="${CARGO_TARGET_DIR:-$REPO_ROOT/src-tauri/target.nosync}/release/bundle/macos/AI Notetaker.app"
  default_fallback="$REPO_ROOT/src-tauri/target/release/bundle/macos/AI Notetaker.app"
  if [ -n "$APP_ARG" ]; then
    app_path="$APP_ARG"
  elif [ -d "$default_primary" ]; then
    app_path="$default_primary"
  elif [ -d "$default_fallback" ]; then
    app_path="$default_fallback"
  else
    app_path="$default_primary"
  fi

  if [ ! -d "$app_path" ]; then
    echo "Error: app bundle not found: $app_path" >&2
    echo "Build it first, for example: ./scripts/release-macos.sh" >&2
    exit 1
  fi

  if [ ! -f "$ENTITLEMENTS" ]; then
    echo "Error: entitlements plist not found: $ENTITLEMENTS" >&2
    exit 1
  fi

  echo "Signing identity:  $SIGNING_IDENTITY"
  echo "App bundle:        $app_path"
  echo "Entitlements:      $ENTITLEMENTS"

  codesign --force --deep --options runtime --entitlements "$ENTITLEMENTS" --sign "$SIGNING_IDENTITY" "$app_path"
  codesign --verify --deep --strict --verbose=2 "$app_path"

  cat <<EOF

Signature verified.

Install to /Applications with:

  rm -rf "/Applications/AI Notetaker.app"
  cp -R "$app_path" "/Applications/AI Notetaker.app"
  open "/Applications/AI Notetaker.app"

(If /Applications is not writable by your user, prefix the rm and cp commands with sudo.)

Keeping the same signing identity ("$SIGNING_IDENTITY") and installing at the same path,
/Applications/AI Notetaker.app, preserves macOS Microphone, System Audio, and Calendar
TCC grants across rebuilds. It also keeps the MCP --mcp-stdio executable path stable at
/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker.
EOF
}

# Allow sourcing this script for testing the lookup functions without running main.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
