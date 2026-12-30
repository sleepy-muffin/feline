#!/usr/bin/env sh
# One-click release build for Feline: assemble the ABI-split release APKs and
# collect them in build/android/dist/ under the names the updater publishes:
#   feline-<version>-arm64_v8a.apk, feline-<version>-armeabi_v7a.apk,
#   feline-<version>-x86.apk, feline-<version>-x86_64.apk,
#   feline-<version>-universal.apk
#
# Signing happens inside Gradle (see app/build.gradle.kts), so the APKs in
# app/build/outputs and the copies here are the same signed bytes. This script
# only gathers them and refuses to finish if any copy fails verification.
#
# The release key is required and there is no fallback to the debug keystore: an
# APK signed by a different key cannot upgrade an installed copy, so a
# debug-signed "release" would cost the user their data at the next real release.
# The same FELINE_* variables drive Gradle's signing config and this build.
#
# The keystore password comes from FELINE_KEYSTORE_PASS, or from the one-line
# file named by FELINE_KEYSTORE_PASS_FILE, or from the terminal when one is
# attached. It is never written into the repository nor passed on a command line.
# See "Release signing" in README.md.
#
# FELINE_SKIP_FFI=1 skips the FFI build below, for a caller that already built
# the libraries (the release workflow does, so its two steps never rebuild).
set -e

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

: "${FELINE_KEYSTORE:?set FELINE_KEYSTORE to the release keystore (README: Release signing)}"
FELINE_KEY_ALIAS="${FELINE_KEY_ALIAS:-feline}"

if [ -z "${FELINE_KEYSTORE_PASS:-}" ] && [ -n "${FELINE_KEYSTORE_PASS_FILE:-}" ]; then
	if [ ! -r "$FELINE_KEYSTORE_PASS_FILE" ]; then
		echo "FELINE_KEYSTORE_PASS_FILE is not readable: $FELINE_KEYSTORE_PASS_FILE" >&2
		exit 1
	fi
	# The first line is the password; a trailing newline is not part of it.
	IFS= read -r FELINE_KEYSTORE_PASS < "$FELINE_KEYSTORE_PASS_FILE" || :
fi

if [ -z "${FELINE_KEYSTORE_PASS:-}" ] && [ -t 0 ]; then
	printf 'Keystore password for %s: ' "$FELINE_KEYSTORE" >&2
	saved="$(stty -g 2>/dev/null)" || saved=
	if [ -n "$saved" ]; then stty -echo 2>/dev/null || :; fi
	IFS= read -r FELINE_KEYSTORE_PASS || FELINE_KEYSTORE_PASS=
	if [ -n "$saved" ]; then stty "$saved" 2>/dev/null || :; fi
	printf '\n' >&2
fi

if [ -z "${FELINE_KEYSTORE_PASS:-}" ]; then
	echo "no keystore password: set FELINE_KEYSTORE_PASS or FELINE_KEYSTORE_PASS_FILE, or run this from a terminal" >&2
	exit 1
fi
if [ ! -f "$FELINE_KEYSTORE" ]; then
	echo "release keystore not found: $FELINE_KEYSTORE" >&2
	echo "create it with the keytool command in README \"Release signing\"" >&2
	exit 1
fi
# A PKCS12 key uses the store password for the key as well.
FELINE_KEY_PASS="${FELINE_KEY_PASS:-$FELINE_KEYSTORE_PASS}"
export FELINE_KEYSTORE FELINE_KEYSTORE_PASS FELINE_KEY_ALIAS FELINE_KEY_PASS

if [ "${FELINE_SKIP_FFI:-0}" != 1 ]; then
	sh scripts/build_ffi.sh
fi

: "${JAVA_HOME:?set JAVA_HOME to a JDK 21}"
: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
export JAVA_HOME ANDROID_HOME

OUT="ui-android/app/build/outputs/apk/release"
DIST="build/android/dist"
APKSIGNER="${APKSIGNER:-$ANDROID_HOME/build-tools/35.0.0/apksigner}"
if [ ! -x "$APKSIGNER" ]; then
	echo "apksigner not found at $APKSIGNER; set APKSIGNER" >&2
	exit 1
fi

# lintVital is slow and not part of a checked build, so skip it for the release
# assemble; signing itself lives in ui-android/app/build.gradle.kts.
(cd ui-android && ./gradlew :app:assembleRelease \
	-x lintVitalAnalyzeRelease -x lintVitalReportRelease -x lintVitalRelease)

rm -rf "$DIST"
mkdir -p "$DIST"

for apk in "$OUT"/feline-*.apk; do
	name="$(basename "$apk")"
	cp "$apk" "$DIST/$name"
	"$APKSIGNER" verify "$DIST/$name" >/dev/null
	echo "Signed: $DIST/$name"
done

echo "Release APKs in $DIST:"
ls -lh "$DIST"/*.apk
