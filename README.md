# Feline

An agentic chat client for Android. A Rust core drives the conversation and
the tools; a Kotlin/Compose UI renders it; a sandboxed Lua runtime does the
document work.

The repository is at `0.1.0` and is early. A desktop front end is in
preparation and is not published here yet.

## What it does

- Streaming chat with tool calls and a separate reasoning stream; the user can
  stop a turn without losing what was generated, or steer a running one.
- Branch from any message, retry a prompt, edit a message.
- Threads grouped into projects, with search, rename and delete.
- Auto-compaction: when the context passes a threshold the core folds older
  messages into a stored summary, sharing the prompt prefix so the provider's
  cache still holds. `/compact` asks for one manually.
- Per-request usage accounting: each record stores the input/output counts and
  the message ids that were sent, so a compaction can be audited afterwards.
- Vision: pictures are resized to JPEG before they enter the database, and are
  rendered in the transcript.
- Read-out: any message can be spoken through a configurable TTS provider.
- Themes in three series (common, medieval, sakura), each with a dim variant,
  plus selectable bundled fonts and reading sizes.

## The toolset

The model gets a small, general set of tools — a terminal, file reads and
writes, a URL fetcher, picture viewing, an on-device browser — and one **Lua**
tool that covers the rest: `docx`, `xlsx`, `pptx`, `zip`, image resize/crop,
HTTP downloads, workspace files, and driving the browser.

The intent is to stop growing a tool per file format. The Lua runtime is the
extension point: it is sandboxed to the workspace, has no network access beyond
the helpers it is given, and its reference is handed to the model with every
request, so a capability is one script away instead of one schema entry.

On compliance, plainly: everything runs on the device, under the app's own
permissions. The browser is a real WebView using the user's own session; when a
site presents a human check the user is asked to solve it, and nothing here
tries to bypass one. No web-service credentials are bundled, and credentials
used by the release scripts are read from the environment only.

## Repository layout

| Path | What it is |
| --- | --- |
| `core/` | Rust core: the turn loop, requests, streaming, compaction, SQLite store, tools, the Lua runtime |
| `ffi/` | UniFFI bridge that exposes the core to Kotlin |
| `ui-android/` | The Android app (Compose), its resources, and the embedded FFI libraries |
| `tests/request_auditor/` | A standalone mock LLM server that checks whether consecutive requests keep a stable prefix (excluded from the workspace; see its own README) |
| `scripts/` | Build and release scripts |
| `licenses/fonts/` | Notices for the bundled fonts |

## Building

Requirements:

- Rust stable (the crates use edition 2024).
- Android SDK with platform 35, build-tools 35.0.0, and NDK 27.2
  (`27.2.12479018`).
- A JDK, 17 or newer.
- The Rust targets for the ABIs you build:

  ```
  rustup target add aarch64-linux-android armv7-linux-androideabi \
      i686-linux-android x86_64-linux-android
  ```

Then, from the repository root:

```
export JAVA_HOME=/path/to/jdk
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/27.2.12479018   # optional if the NDK sits there

sh scripts/build_android.sh            # FFI libraries, then assembleDebug
sh scripts/build_android.sh assembleRelease
```

`scripts/build_ffi.sh` also regenerates the Kotlin bindings from the host build of
the FFI crate, so the UI and the shared libraries always agree. Rust artifacts
land in `build/target/`, and the debug APKs land under
`ui-android/app/build/outputs/apk/debug/`. (Gradle refuses to relocate its own
`app/build/`; it is ignored, and only the files the updater publishes are copied
out of it.) There is no root workspace: build each crate with
`--manifest-path`, e.g. `cargo build --manifest-path ffi/Cargo.toml`.

Release builds are signed inside Gradle and copied into `build/android/dist/`
under the names the updater expects:

```
FELINE_KEYSTORE=/path/to/release.keystore FELINE_KEYSTORE_PASS=… \
FELINE_KEY_ALIAS=feline sh scripts/build_release_apk.sh
```

### Release signing

Release APKs must be signed with this project's own key, and nothing else: the
build stops with an error when `FELINE_KEYSTORE` is not set or no password can be
found. There is deliberately no fallback to the debug keystore. Android
identifies an app by its signing certificate, so a differently signed build is a
different app: it cannot upgrade the installed copy, and the in-app updater
refuses it for the same reason.

Generate the key once — `keytool` prompts for the passwords, so they stay out of
your shell history — and keep it out of the repository, backed up together with
that password:

```
keytool -genkeypair -v -storetype PKCS12 \
    -keystore ~/.android/feline-release.keystore \
    -alias feline -keyalg RSA -keysize 4096 -validity 36500 \
    -dname "CN=Feline, O=felineio.top, C=CN"
```

The password is read from `FELINE_KEYSTORE_PASS`, from the one-line file named
by `FELINE_KEYSTORE_PASS_FILE`, or asked for in the terminal; it never has to
appear on a command line. `FELINE_KEY_ALIAS` defaults to `feline`, and
`FELINE_KEY_PASS` to the same password, which is what a PKCS12 key wants. Losing
the key or its password ends the ability to update an installed copy.

Builds installed while they were still debug-signed (the earlier `0.1.0`
builds) are replaced once by uninstalling and installing the release-signed
APK. Their data survives through *Settings → Export database* before the
uninstall and *Settings → Import database* afterwards.

#### Signing on a runner

`.github/workflows/release_android.yml` builds the four ABI libraries and the signed
APKs on a GitHub runner, by hand (`workflow_dispatch`) only. It ends by creating
a GitHub Release tagged `v<VERSION>` with the APKs and the dry-run `update.json`
as assets — that Release is the page other people download from — and also
attaches the same files as a 7-day run artifact for debugging. It signs with the
same key, read from repository secrets; GitHub decrypts them inside the runner,
so this does hand the private key to the runner for the length of the job, and
the job deletes it afterwards.

| Secret | Value |
| --- | --- |
| `FELINE_KEYSTORE_B64` | `base64 -w0 feline-release.keystore` |
| `FELINE_KEYSTORE_PASS` | the keystore password |
| `FELINE_KEY_ALIAS` | `feline` |
| `FELINE_KEY_PASS` | optional; equals the store password for PKCS12 |

Add them under *Settings → Secrets and variables → Actions*. A missing
`FELINE_KEYSTORE_B64` fails the job before anything is built.

`sh scripts/publish_android.sh` writes `build/android/dist/update.json` from the
APKs on disk (a dry run); adding `--upload` puts them on Cloudflare R2, using
`R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` and `R2_BUCKET` from
the environment.

## Testing

```
cargo test --manifest-path core/Cargo.toml
```

The request auditor is a separate crate, on purpose:

```
cd tests/request_auditor && cargo run
```

`.github/workflows/ci.yml` runs these checks on every push and pull request:
`cargo fmt --check` for both crates, `cargo clippy` and `cargo test` for `core`,
`cargo check` for `ffi`, and `:app:compileReleaseKotlin`. It uses no secrets and
packages nothing. `release_android.yml` is the only workflow that signs, it runs only
when dispatched, and it is described under *Release signing*.

## Data and privacy

Chat history, pictures, presets and settings live in a SQLite database in the
app's private directory; the workspace directory holds the files tools create.
There is no telemetry. Data leaves the device only through the API calls to the
provider you configure and the pages your tools request.

## Fonts

The app bundles EB Garamond, Patrick Hand and UnifrakturMaguntia. Their
notices and full licence texts are in `licenses/fonts/`.

## Licence

The code is MIT licensed; see `LICENSE.txt`. The bundled fonts carry their own
licences, as listed above.
