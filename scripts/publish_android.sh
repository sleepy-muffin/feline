#!/usr/bin/env sh
# Generates the update manifest for the signed APKs in build/android/dist/ and, with
# --upload, publishes them to Cloudflare R2.
#
#   sh scripts/publish_android.sh             # dry run, writes build/android/dist/update.json
#   sh scripts/publish_android.sh --upload    # publishes to R2
#   sh scripts/publish_android.sh --upload --notes "" # with chosen release notes
#
# R2 credentials are read from the environment only (see publish_android.py).
# The manifest is always regenerated from the APKs actually on disk, so its
# sizes and checksums can never drift from the files the app downloads.
set -e

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

DIST="build/android/dist"
if [ ! -d "$DIST" ] || [ -z "$(ls "$DIST"/*.apk 2>/dev/null)" ]; then
	echo "no signed APKs in $DIST/; run scripts/build_release_apk.sh first" >&2
	exit 1
fi

exec python3 scripts/publish_android.py "$@"
