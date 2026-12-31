#!/usr/bin/env sh
# Build the Android FFI shared libraries for all ABIs, refresh the Kotlin bindings,
# and copy the stripped libraries into the app's jniLibs.
set -e

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# Nothing here may name a machine: the SDK and NDK come from the environment so
# a CI runner and a workstation use the same script.
: "${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
NDK="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.2.12479018}"
if [ ! -d "$NDK" ]; then
	echo "NDK not found at $NDK; install NDK 27.2 or set ANDROID_NDK_HOME" >&2
	exit 1
fi
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin"
API=26

# Refresh the generated Kotlin bindings from a host build first so UI code and
# the shared libraries always speak the same FFI surface.
cargo build -q --manifest-path ffi/Cargo.toml --lib
# uniffi-bindgen runs `cargo metadata` in the current directory, so it has to run
# from inside the crate; there is no root workspace to answer for it.
(
	cd ffi
	cargo run -q --bin uniffi-bindgen -- generate \
		../build/target/debug/libfeline_ffi.so --language kotlin \
		--out-dir ../ui-android/app/src/main/java --no-format
)

build() {
	target="$1"
	cc_prefix="$2"
	abi="$3"
	linker="$TOOLCHAIN/${cc_prefix}${API}-clang"
	upper="$(echo "$target" | tr 'a-z-' 'A-Z_')"
	lower="$(echo "$target" | tr '-' '_')"

	env \
		"CARGO_TARGET_${upper}_LINKER=$linker" \
		"CARGO_TARGET_${upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
		"CC_${lower}=$linker" \
		"AR_${lower}=$TOOLCHAIN/llvm-ar" \
		"RANLIB_${lower}=$TOOLCHAIN/llvm-ranlib" \
		cargo build --manifest-path ffi/Cargo.toml --release --target "$target"

	so="build/target/$target/release/libfeline_ffi.so"
	dest="ui-android/app/src/main/jniLibs/$abi/libfeline_ffi.so"
	# Git cannot track an empty directory, so a fresh clone has no jniLibs at all.
	mkdir -p "$(dirname "$dest")"
	cp "$so" "$dest"
	"$TOOLCHAIN/llvm-strip" --strip-unneeded "$dest"
}

build aarch64-linux-android aarch64-linux-android arm64-v8a
build armv7-linux-androideabi armv7a-linux-androideabi armeabi-v7a
build i686-linux-android i686-linux-android x86
build x86_64-linux-android x86_64-linux-android x86_64

echo "Built and stripped FFI libraries for all ABIs."
