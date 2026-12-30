#!/usr/bin/env sh
# Build the Android FFI libraries, then run the given Gradle tasks (default:
# assembleDebug) so the APK always embeds the current core.
set -e

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

sh scripts/build_ffi.sh

# Gradle needs a JDK 17+ and the Android SDK; both come from the caller, so this
# script never names a machine.
: "${JAVA_HOME:?set JAVA_HOME to a JDK 21}"
: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
export JAVA_HOME ANDROID_HOME

if [ "$#" -eq 0 ]; then
	set -- assembleDebug
fi

cd ui-android
./gradlew "$@"
