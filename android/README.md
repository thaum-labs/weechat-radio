# WeeChat Radio for Android

Early groundwork. The app runs against a **simulated radio** until Phase 0
(real Bluetooth audio and PTT to a VR-N76) is done on a real phone.

| Folder | What it is |
| --- | --- |
| `app/` | The app: Kotlin, Jetpack Compose, Material 3, built to the designs in `docs/design/android/material/`. Four tabs (Chat, Mail, Map, Radio), Settings behind the gear, setup in four steps. |
| `app/.../ui/theme/Theme.kt` | Material 3 palette seeded from #7d9bff, dark first plus light (follows the phone), Roboto Mono for callsigns and frequencies, and the fixed radio colours (TX orange, meter zones, waterfall). |
| `app/.../radio/` | `Radio` (what the screens need), `SimulatedRadio` (the fake one used for now, with the designs' sample data) and `ListeningService` (background listening notification). |
| `app/.../core/Core.kt` | The calls into the wcr core (bands, presets, airtime, grid). |
| `core/` | The wcr core as an Android library (Rust, UniFFI). Its own Cargo workspace, so desktop CI never builds it. |
| `build-native.sh` | Builds `libwcr_mobile.so`, its Kotlin bindings, and modem73 (as `libmodem73.so`) with the NDK. |

## Screenshots

`./gradlew testDebugUnitTest` draws every design screen, dark and light, into
`app/build/screens/` (CI uploads them as `android-screens`). The map shows a
plain grid there, since tests have no network for map tiles.

## Build

CI does it all: the `android` workflow uploads the release APK on every run
that touches `android/` (Actions > android > the run > Artifacts).

Locally, with the Android SDK and NDK installed:

    rustup target add aarch64-linux-android
    cargo install cargo-ndk
    ANDROID_NDK_HOME=/path/to/ndk ./build-native.sh
    ./gradlew assembleDebug

The APK is `app/build/outputs/apk/debug/app-debug.apk`. It only contains
64-bit ARM code, so it runs on a phone, not on an x86 emulator (there the
app still opens, the core just reports "not loaded").

## Signing

Two keys, two downloads on each android workflow run:

- `weechat-radio-android`: the APK for trying out on a phone, signed with the
  test key in this folder (`test-key.jks`, password `android`). It is public
  on purpose: every computer and CI runner signs test builds the same way, so
  each one installs over the last. Local `./gradlew` builds use it too.
- `weechat-radio-android-release`: the APK for the website and the app bundle
  (`app-release.aab`) for Google Play, signed with the release key from four
  repository secrets: `ANDROID_KEYSTORE_BASE64` (the .jks file, base64),
  `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`.
  Without them that step fails and says so; it never uses the test key.

The release key signs every public copy, so a phone that installed it from
the website takes later website copies as updates. When the app goes on
Google Play, give Play this same key as the app signing key (Play App
Signing, "use existing key"), so website installs also update from Play.
Moving a phone from a test build to a release build needs one uninstall.
Never commit the release key. Losing it means existing installs cannot be updated.

## Update check

Copies signed with the release key look at the GitHub releases when the app
opens and every 6 hours (`AppUpdate.kt`), like the desktop app. When a newer
release has an APK, the tabs show "Update available" and Settings > About an
Update button, which opens the APK in the browser; opening the download
brings up Android's installer. Test versions (rc) are offered only to a phone
that already runs one. No check in test-key builds (a release would not
install over them) or when Google Play installed the app (Play updates it).

## Store listing

`store/` holds the Google Play icon, feature graphic, screenshots and the
description drafts (see `store/README.md`).
