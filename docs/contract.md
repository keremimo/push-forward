# What community hacks rely on

Community hacks live in their own repositories. Many are in Go, and have a fixed version of `core` built in: the shared code of the original project, which is no longer in this repository. So we cannot repair a hack when we change something here. The things on this page can grow, but they must not change and must not go away.

`make test-hacks` checks them (Docker, half a minute). It uses the finished programs, not the source code. It needs no Go: the requests of `core` were recorded, byte by byte, and the test sends them again (`rec/core.txt`). `core` v0.3.0 and v0.6.0 send the same. The answers must have the types that `core` reads. Run it before each release, and after each change of Push Manager, Push Catalog or the PushHack Remote Script. The tests are in `hacks/push-manager/test/contract/`.

| What | Must stay | Test |
|---|---|---|
| Folders | `/data/push-hack/hacks/<id>/`, `data/`, `logs/<id>.log`, `enabled-hacks` | `hack_from_the_catalog` |
| Screen files | `framebuf`, `mirror`, `midiflt` in `hacks/push-display/`, with their layout ([api-reference.md](api-reference.md)) | `old_hack_takes_the_screen`, `mirror` |
| Services | `/etc/init.d/push-hack-<id>`, its boot links, start with `-config <hack.json>` | `hack_from_the_catalog` |
| Ports | 7701 Push Manager, 7702 Push Catalog, 7704 the Remote Script, 7705 the web page of a plugin's window while it is open, 7711 and up for hacks. A hack keeps its port in an update | all |
| Screen and buttons | `/api/display/{status,mode,image,frame}`, `/api/midi/filter`, `/api/midi/filter/status` (with `pass_cc`) | `old_hack_takes_the_screen`, `requests_without_core` |
| Apps of Home | `/api/surface` and `/api/surface/{session,status,input,leave,open}`; the events `ready`, `focus` (`input`, `device_view`), `blur` and a line each second; the header `X-Push-Hack-App`; 409 for all others | `app_of_home`, `pads_and_focus_info`, `manager_starts_again` |
| An app for a plugin's window | `surface.plugin_view` in `hack.json` (no card in Home); the session's `region`; the `focus` fields `plugin_view` and `region`; `/api/window/{open,tell,rest}` with their fields, and 409 while the app does not show a plugin's window | `app_for_a_plugins_window`, `cargo test -p push-app window` |
| Tab in the list | `shadow_ui`: `GET` of `title`, `status`, `rows`, `cursor`, `buttons`, `hint` from the hack; each press as `POST {"cc", "value"}` | `tab_of_a_hack` (the presses: `screen/list/tests.rs`) |
| Live | `/api/live/{tempo,scale,listen,play,stop}` | `live` |
| Installed hacks | `/api/hacks/installed`: `id`, `name`, `port`, `web_ui`, `shadow_ui`, `surface`, `enabled` | `hack_from_the_catalog`, `port_of_a_service` |
| Catalog | `catalog.json` version 2, `release.json`, the archive and `hack.json` as in [schema.md](../catalog/schema.md) | `hack_from_the_catalog` |
| Remote Script | Name `PushHack`, port 7704, `/tmp/push-hack.sock`, `hello` with protocol 1, the namespaces, `subscribe` | `remote_script` |
| Harmony | The message of [harmony-sync.md](harmony-sync.md) | `cargo test -p push-app harmony`, with recordings of `core` |
| Live devices | `crates/push-device/plugin/livedevice.so`, byte for byte: Sets have its number | `scripts/test/contract_test.sh` |

If a test fails, repair the program, not the test. A new thing that hacks use gets a line here and a test.

## Not tested

The container has no ALSA, no Push and no Live. So these need a look on a real Push:

- Buttons, pads, lights and the MIDI routes (`/api/midi/{ports,stream,led}`).
- An app that stands in for Push's device view.
- An app that shows a plugin's own window: the press of Device View, the window, its picture, and the part of the pads.
- The audio bus ([audio-bus.md](audio-bus.md)) with the service push-audio-loopback. The service is a hack of its own.
- The download of a hack from GitHub. In the test the address of `release.json` is a file.
- The commands of the Remote Script: `make test-remote-script` checks them with a made-up Live.

## Hacks that are written in Go

They go on as they are: they get `github.com/federico-pepe/ableton-push-hack/core` from the original project, not from here. A new add-on for this software is written in Rust: see [adding-a-hack.md](adding-a-hack.md).
