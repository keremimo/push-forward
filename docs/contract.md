# What community hacks rely on

Community hacks live in their own repositories. Each one has a fixed version of `core/` built in, so we cannot repair a hack when we change something here. The things on this page can grow, but they must not change and must not go away.

`make test-hacks` checks them (Docker and Go, less than a minute). It uses the finished programs, not the source code. The tests use `core` as a hack does: from Go's module server, without a `replace` line. They run twice, with `core` v0.3.0 and with v0.6.0. Run it before each release, and after each change of Push Manager, Push Catalog or the PushHack Remote Script. The tests are in `hacks/push-manager/test/contract/`.

| What | Must stay | Test |
|---|---|---|
| Folders | `/data/push-hack/hacks/<id>/`, `data/`, `logs/<id>.log`, `enabled-hacks` | `TestHackFromTheCatalog` |
| Screen files | `framebuf`, `mirror`, `midiflt` in `hacks/push-display/`, with their layout ([api-reference.md](api-reference.md)) | `TestOldHackTakesTheScreen`, `TestMirror` |
| Services | `/etc/init.d/push-hack-<id>`, its boot links, start with `-config <hack.json>` | `TestHackFromTheCatalog` |
| Ports | 7701 Push Manager, 7702 Push Catalog, 7704 the Remote Script, 7705 the web page of a plugin's window while it is open, 7711 and up for hacks. A hack keeps its port in an update | all |
| Screen and buttons | `/api/display/{status,mode,image,frame}`, `/api/midi/filter`, `/api/midi/filter/status` (with `pass_cc`) | `TestOldHackTakesTheScreen`, `TestRequestsWithoutCore`, `TestPush` |
| Apps of Home | `/api/surface` and `/api/surface/{session,status,input,leave,open}`; the events `ready`, `focus` (`input`, `device_view`), `blur` and a line each second; the header `X-Push-Hack-App`; 409 for all others | `TestAppOfHome`, `TestPadsAndFocusInfo`, `TestManagerStartsAgain` |
| Tab in the list | `shadow_ui`: `GET` of `title`, `status`, `rows`, `cursor`, `buttons`, `hint` from the hack; each press as `POST {"cc", "value"}` | `TestTabOfAHack` (the presses: `screen/list/tests.rs`) |
| Live | `/api/live/{tempo,scale,listen,play,stop}` | `TestLive` |
| Installed hacks | `/api/hacks/installed`: `id`, `name`, `port`, `web_ui`, `shadow_ui`, `surface`, `enabled` | `TestHackFromTheCatalog`, `TestAudioProbe` |
| Catalog | `catalog.json` version 2, `release.json`, the archive and `hack.json` as in [schema.md](../catalog/schema.md) | `TestHackFromTheCatalog` |
| Remote Script | Name `PushHack`, port 7704, `/tmp/push-hack.sock`, `hello` with protocol 1, the namespaces, `subscribe` | `TestRemoteScript` |
| Harmony | The message of [harmony-sync.md](harmony-sync.md) | `TestHarmony` |
| Module path | `github.com/federico-pepe/ableton-push-hack/core` in `core/go.mod` | `scripts/test/contract_test.sh` |
| Live devices | `core/livedevice/vst3/livedevice.so`, byte for byte: Sets have its number | `scripts/test/contract_test.sh` |

If a test fails, repair the program, not the test. A new thing that hacks use gets a line here and a test.

## Not tested

The container has no ALSA, no Push and no Live. So these need a look on a real Push:

- Buttons, pads, lights and the MIDI routes (`/api/midi/{ports,stream,led}`).
- An app that stands in for Push's device view.
- The audio bus (`core/audiobus`) with the service push-audio-loopback. The service is a hack of its own.
- The download of a hack from GitHub. In the test the address of `release.json` is a file.
- The commands of the Remote Script: `make test-remote-script` checks them with a made-up Live.

## Use our own version of core

`core` keeps its module path. A hack that wants something from our repository that the original does not have adds one line to its `go.mod`:

```
replace github.com/federico-pepe/ableton-push-hack/core => github.com/OWNER/REPO/core vX.Y.Z
```

OWNER/REPO is the `REPO` of `brand.env`. The `import` lines do not change. This works because the `go.mod` of our `core` names the same path. All other hacks need no change.
