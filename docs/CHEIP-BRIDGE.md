# Cheip Bridge (experimental)

Android apps without a second Android under them. An app is one process of
Cheip OS: its window in our compositor, its icon on our home, in the same
sandbox as the Linux apps of the Store. Nothing runs when none is open. The
Android side is [Android Translation Layer](https://gitlab.com/android_translation_layer/android_translation_layer)
(ART and the Android calls on plain Linux), from Alpine edge. The plan and the
measurements on phones are in #357.

## Try it

Settings > Android apps > Cheip Bridge. Then open an `.apk` in Files. The first
opening of an app takes about half a minute. Needs a phone on Alpine edge.
Waydroid stays where it is until Bridge can take its place.

## Where it is

| | |
|---|---|
| `shell/src/bridge.rs` | install, list, open, remove |
| `ctl_wl.rs`, `spawn_app` | the sandbox and the variables an app starts with |
| `cheip-helper bridge add` / `del` | the engine's packages, from Alpine's testing repository under a tag |
| `tools/bridge_test.sh` | opens free apps in the cloud (Actions > Bridge test) |

An app is `linux.bridge.<package>` for the shell. Its APK, name and icon are in
`~/.local/share/cheip-bridge/<package>/`, its data in
`~/.local/share/cheip-apps/linux.bridge.<package>/`. If it closes at once, the
reason is in the app's log in `/run`.

## What opens (Bridge test, 30 December 2026, x86_64 and aarch64)

| App | |
|---|---|
| F-Droid 2, NewPipe, Chess (jwtc), Privacy Friendly Dicer | open |
| Tuner (billthefarmer), Blokish, Trevin's To Do | close: a call is missing |

160 to 210 MB for each open app, 75 to 190 MB of storage with its cache. Not
tried in the shell on a phone yet: touch, the keyboard and sound are open.

## Missing

- a Back key (apps show a button of their own at the top)
- one ART cache for all apps, not one each
- a build for phones that are not on Alpine edge
- Google Play services
