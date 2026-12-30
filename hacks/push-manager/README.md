# Push Manager

Web-based file browser for Ableton Push 3. Lets you browse, upload, download, rename and delete files on Push from any device on the same network (phone, laptop).

- **Port:** 7701
- **Access:** `http://push.local:7701` (on Push hotspot or local network)
- **Binary:** Rust, linux/amd64, static, `Nice=19`, `MemoryMax=64M`
- **Source:** `hacks/push-manager/daemon/` (Rust), the web page in `hacks/push-manager/src/ui/`

---

## API Endpoints

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/` | Embedded single-page UI |
| `GET` | `/api/roots` | List configured allowed root directories |
| `GET` | `/api/list?path=<dir>` | Directory listing (JSON array of `Entry`). Folders first, then by name; names that differ only in capital letters come in the order of their bytes |
| `GET` | `/api/download?path=<path>` | Download file; if path is a directory, streams a `.zip`. If something goes wrong in the middle, the connection breaks off, so the browser says that the download failed. A ZIP says "made by Unix", and gives each file the mode 0644 and the date 1 January 1980 |
| `POST` | `/api/upload?path=<dir>` | Upload file(s) into directory. Multipart form. Optional `relativePath` field preserves folder structure for directory uploads. An upload may take as long as it needs. It ends after 60 seconds without data. Nothing is saved before the whole form has arrived. 413 `The upload is too big: 512 MB at most.` (the limit is in `hack.json`), 507 `Not enough space: ...`, 409 if the drive is not plugged in or if another program made a file with this name meanwhile, 400 if the form is broken or cut. |
| `DELETE` | `/api/delete?path=<path>` | Delete file or empty directory. A link: only the link |
| `DELETE` | `/api/delete?path=<path>&recursive=true` | Delete file or directory tree. Links in it are removed, not followed. 409 if another disk is mounted in it: then nothing is deleted |
| `POST` | `/api/rename` | Rename/move. JSON body: `{"old": "/abs/path", "new": "/abs/path"}` |
| `POST` | `/api/copy` | Copy file or directory tree. JSON body: `{"src": "/abs/path", "dst": "/abs/path"}`. Both paths must be within allowed roots. Destination must not already exist. Chowns result to match destination directory owner. A link to a file in the allowed roots is copied as that file. Any other link stops the copy before anything is written. If a copy fails, nothing of it is left. 507 if there is not enough space. 409 if a file gets shorter while it is copied, or if two names in a folder are the same on the target disk (`A.wav` and `a.wav` on a FAT drive). |
| `POST` | `/api/unmount?path=<path>` | Unmount a removable drive. Path must be directly under `/run/media/`. A link there is refused (500). Unmounts the drive, then removes the udev lock file (`/tmp/.automount-<name>`) so the drive can be mounted again when it is plugged in. |
| `GET` | `/api/update/status` | Update state of this software: `installed`, `latest`, `available`, `visible` (show the bar), `dismissed`, `refused` (why a newer release is not offered, or empty), `needs_installer` (refused, because only `install.sh` can bring it; the bar shows then too), `last_check`, `next_check`, `last_error`, `auto_check`, `include_prerelease`, `apply` (an update in progress or its failure), `result` (how the last update ended). Makes no request. |
| `POST` | `/api/update/check` | Check GitHub now. Returns the new status. `429` if the last try was under a minute ago. A failed request is `200` with `last_error` set. |
| `POST` | `/api/update/apply` | Body `{"version":"0.1.11-alpha"}`. Must be the newest known release. `202` and the status; `409` if not allowed (reason in the body), also while a plugin job runs or Live restarts; `429` if an update already runs. Progress is `apply.phase` in the status. |
| `POST` | `/api/update/ack` | Forget how the last update ended. |
| `POST` | `/api/update/dismiss` | Body `{"version":"0.1.11-alpha"}`. Hides the bar for that version. |
| `GET`/`POST` | `/api/update/settings` | `{"auto_check":bool,"include_prerelease":bool}`; POST takes either or both. |
| `GET` | `/api/stats` | System stats: CPU %, memory, disk, IP addresses, battery, uptime, hotspot password |
| `GET` | `/api/vst3` | VST3 scanning: `{state, file, plugins, busy, asks, error}`. `asks`: Live asks on the Push if it should save the Set. `state` is `on`, `off` or `unknown` (the `Preferences.cfg` layout is not the expected one). `error` says why the file cannot be read, or what the last restart of Live could not do. `plugins` counts `.vst3` folders in `/data/.vst3`. |
| `POST` | `/api/vst3` | Body `{"enabled": bool}`. Sets the flag `AreSystemPathsEnabled` and restarts the Push stack (`restarting: true`). `true` also turns on Push's own **Plugins** category. If the flag has this value already, nothing happens. 409 while a restart runs, while a job of the [Plugins page](#plugins-page) runs, while a plugin or preset set is being removed, or while this software updates itself. 422 when the file is missing or its layout is wrong. **The Live session ends.** |
| `GET` | `/api/safestart` | Is our screen on, why not, and what the next start does. See [Safe start](#safe-start). |
| `POST` | `/api/safestart/prepare` | Prepare for a system update: the hacks go off now, the screen from the next start. |
| `POST` | `/api/safestart/on` | Turns the screen on again, from the next start. |
| `GET` | `/api/plugins` | The Plugins page: every row, the job, and if Live must restart. See [Plugins page](#plugins-page). |
| `POST` | `/api/plugins/install` | `{"id"}`. Starts a job that installs a plugin from a recipe with its presets, or gets what is missing. |
| `POST` | `/api/plugins/add` | Multipart. Starts a job that adds the user's own plugins and presets. |
| `POST` | `/api/plugins/cancel` | Stops the job at its next step. |
| `POST` | `/api/plugins/remove` | `{"id"}`. Marks a plugin. It goes away at the next `/api/plugins/restart`. |
| `POST` | `/api/plugins/pack/remove` | `{"plugin", "pack"}`. Removes one preset set now. |
| `POST` | `/api/plugins/leftovers` | `{"delete"}`. What an installer that did not finish, or brought no plugin, left on the Windows drive (`windows.left` in `GET /api/plugins`, only if there is something). `true`: a job deletes it. `false`: keep it, and forget the list. |
| `POST` | `/api/plugins/windows` | `{"on", "delete"}`. Turns Windows plugins on (a job) or off. |
| `POST` | `/api/plugins/restart` | Restarts Live. Plugins go in and out while it is stopped. **The Live session ends.** |
| | `/api/page/open` | One of our pages is looked at: the Wi-Fi stays awake (`daemon/src/plugins/window/awake.rs`). |
| | `/api/plugins/window` and below | A plugin's own window. See [Plugin windows](#plugin-windows). |
| `GET` | `/api/display/status` | Display hook status: `{connected, direct, mode, frame_seq, width, height}`. `connected` is also true while `direct` is on. |
| `POST` | `/api/display/direct` | JSON body `{"enabled": true\|false}`. `true` claims the screen over USB, so push-manager drives it without Push3. Every frame push-manager writes then goes to the screen, whatever `mode` is. Only works while Push3 is stopped (409 otherwise). Set `false` before you start Push3 again: the call returns after the screen is released. |
| `POST` | `/api/display/mode` | Set display mode. JSON body: `{"mode": 0\|1\|2}` (0=passthrough, 1=bar overlay, 2=custom). Entering mode 2 clears framebuf to black — no stale pixels from a previous session. |
| `POST` | `/api/display/image` | Upload image to display. Multipart form field `image` (PNG or JPEG). Scales to 960×160. Does **not** auto-set mode — caller must set mode=2 explicitly before sending frames. |
| `GET` | `/api/display/status` | Display hook status: `{connected, mode, frame_seq, width, height}` |
| `POST` | `/api/display/mode` | Set display mode. JSON body: `{"mode": 0\|1\|2}` (0=passthrough, 1=bar overlay, 2=custom). Entering mode 2 clears framebuf to black — no stale pixels from a previous session. 409 while Home or an app owns the surface, unless the call comes from the owning app (header `X-Push-Hack-App`). |
| `POST` | `/api/display/image` | Upload image to display. Multipart form field `image` (PNG or JPEG). Scales to 960×160. Does **not** auto-set mode — caller must set mode=2 explicitly before sending frames. 409 unless the caller may draw: without `X-Push-Hack-App` only while nothing of Home owns the surface, with it only while that app owns it. |
| `POST` | `/api/display/frame` | Send one raw frame, `application/octet-stream`: exactly 327680 bytes of BGR565 little-endian at the framebuffer's 1024-pixel stride (`push_draw::encode`, `Out::frame` of `push-app`). No decoding: about 1 ms a frame on device, against about 11 ms for a PNG through `/image`. Does not change the mode. The same 409 rule as `/image`: only the owner's frames reach the screen. |
| `GET` | `/api/display/screenshot` | PNG of the current framebuf (960×160). For the real screen, native Ableton UI included, use `/api/display/mirror` instead. Only reflects **push-manager-owned** frames (Shadow UI, OSD, image upload) — the native Ableton UI is never copied into shm in passthrough, so it can't be captured (use `/api/display/mirror` for that). `X-Display-Mode` response header (`0`/`1`/`2`) lets the client warn when not in takeover (frame is stale). `Content-Disposition: attachment; filename="push-screenshot.png"`. Returns 503 if the hook isn't connected. |
| `GET` | `/api/display/mirror` | A web page that shows the screen live, in every mode, with the native Ableton UI too. It draws into a `<canvas>` from `/api/display/mirror/frame`. The source is the hook's `mirror` file (see [push-display](../push-display/README.md)). Returns 503 if the hook has no mirror file: it needs the newer `push_hook.so`, loaded by a Push3 restart. |
| `GET` | `/api/display/mirror/frame` | The newest screen frame as one PNG, 1920×320: the 960×160 screen with every pixel repeated 2×2 on the Push (`mirrorScale`), so the page can show it at 960 CSS pixels wide and stay sharp on a Retina display. Its number is in `X-Mirror-Seq`. `?since=<seq>` returns `204` with no body when nothing changed. This answer comes after up to 1 second: a new picture in that time is sent at once. If the hook stopped in the middle of a frame, the answer is 503, unless somebody watched in the last 10 seconds. At most 15 new pictures a second, encoded only when the pixels changed and only when asked. Lossless, so text and colors stay exact. (An MJPEG stream was tried first and lagged in Chrome.) |
| `GET` | `/api/assets/<path>` | Proxy Push's own PNG assets from `/opt/push3/products/push3/assets/Images/`. Cached 24h. |
| `GET` | `/about` | A page with the version, the credit to the original project, the licence and the trademark line. `/about/third-party.txt` has the licences of others' code in our programs. |
| `GET` | `/api/status` | Health check + config summary. `hack_version` is the release this binary was built from (`version` is the `hack.json` field). `parts` is for older hacks: see "Two processes". |
| `GET` | `/api/midi/events?n=<N>` | Return last N MIDI events from ring buffer (default 50). JSON: `{connected, total, write_idx, events[]}` |
| `GET` | `/api/midi/stream` | SSE stream of live MIDI events. Sends `event: connected` on open, then `data: {json}` per event. |
| `POST` | `/api/midi/filter` | Set MIDI intercept (409 while Home or an app owns the surface, unless from the owning app). JSON body: `{"enabled": true\|false, "pass_cc": [85, 86]}`. `pass_cc` (CC 0-87) lists buttons that still reach Live while intercept is on; it is replaced on every enable and cleared on disable. Enabling through this API also means a hack paints the LEDs, so push-manager repaints Live's LEDs when the filter goes off. Writes to `midiflt` shm file read by push_hook.so. When enabled, the `snd_seq_event_input` hook inside Push3's process neutralizes Note On/Off, CC, Poly Pressure, Program Change, Channel Pressure, and Pitch Bend events (types 6–13) before RtMidi reads them — Live sees no input. SysEx and Active Sensing always pass through. When intercept goes off after the LEDs were cleared (Shadow UI, chord), push-manager repaints Push's button and pad LEDs by sending Shift and a pad-mode change to Push3's own MIDI input (see `docs/push3-internals.md`, "LED state after intercept OFF"). |
| `GET` | `/api/midi/filter/status` | Returns `{"enabled": true\|false, "available": bool, "pass_cc": [...]}` — current MIDI intercept state. |
| `GET` | `/api/midi/ports` | Returns array of ALSA sequencer ports: `[{client, port, name, active, writable}]`. Parses `/proc/asound/seq/clients`. Default lists **readable** ports (for input subscription); `?writable=1` lists **writable** ports (for remap output destinations). |
| `POST` | `/api/midi/subscribe` | Switch subscription target. Body: `{"client": 16, "port": 0}`. Closes current seq fd to interrupt blocked read; goroutine restarts with new target. |
| `GET` | `/api/midi/chords` | List registered hardware chord bindings: `[{name, ccs, description}]`. |
| `POST` | `/api/midi/led` | Set a button or pad LED colour. Body: `{"type":"cc","channel":0,"cc":102,"value":127}` or `{"type":"note","channel":0,"note":36,"velocity":127}`. `channel` is 0-indexed. `value`/`velocity` is a Push colour palette index (0=off). Uses ALSA seq direct delivery to 16:0 — no rawmidi, no subscription needed. Stateless — does not update LED toggle state. |
| `GET` | `/api/midi/led/states` | Returns current LED toggle state: `{"states":{"102":127,"20":0,...}}`. Keys are CC numbers as strings; values are last sent palette index. Only CCs that have been toggled appear. Active only when MIDI intercept is enabled. |
| `DELETE` | `/api/midi/led/states` | Turns off all LEDs tracked by the toggle system (sends CC value=0) and clears the state map. Returns `{"cleared": N}`. |
| `GET` | `/api/midi/palette` | Query the full 128-entry LED RGB color palette via SysEx (command `0x04`). Blocks ~1–2s while querying hardware. Returns JSON array of `{index, r, g, b, w, hex}`. `r/g/b/w` are 8-bit (0–255) packed as two 7-bit SysEx bytes; `w` is white-balance 0–1024; `hex` is `#RRGGBB`. SysEx responses also appear in the MIDI monitor decoded as `Palette[idx] R=… G=… B=…`. Requires MIDI out to be initialized (push-manager must have subscribed). |
| `GET` | `/api/midi/mapping` | List MIDI remap rules + config: `{mappings:{"<src_type>:<ch>:<num>":MidiMapping}, enabled, require_intercept, out_client, out_port}`. |
| `POST` | `/api/midi/mapping` | Upsert one remap rule. Body: `{src_type,src_ch,src_num,relative,out_type,out_ch,out_num,out_min,out_max,name?}` (`src_type`/`out_type` = `cc`\|`note`). Keyed by `<src_type>:<src_ch>:<src_num>`. Persisted to `midi.json`. |
| `DELETE` | `/api/midi/mapping[?key=cc:0:20]` | Delete one rule by key, or all rules if no `key`. |
| `POST` | `/api/midi/mapping/config` | Set remap config. Body: `{enabled, require_intercept, out_client, out_port}`. `enabled` gates all remapping; `require_intercept` restricts it to when MIDI intercept is ON; `out_client`/`out_port` is the destination writable port (from `/api/midi/ports?writable=1`). |
| `GET` | `/api/presets` | Preset index. Query params `filter` (category: `Instruments`/`Audio Effects`/`MIDI Effects`/`Drums`, empty=all) and `q` (case-insensitive name substring). Returns `{count, total, presets:[{name,path,category,is_rack}]}`. Filesystem-scanned (`daemon/src/presets.rs`); never touches Live. |
| `POST` | `/api/presets/refresh` | Rescan the preset index (after installing Packs). Returns `{ok, count}`. |
| `POST` | `/api/live/load` | Load a preset onto Live's selected track. Body `{"name":"…","category":"Instruments"}`. Sends `browser.load` to the PushHack Remote Script over `127.0.0.1:7704`. Returns `{ok}` or `{ok:false, error}`. Requires the PushHack Remote Script active in Live. With `"type":"plugin"` it loads a VST3 plugin: `name` is the plugin and the optional `preset` is one of its presets (sends `browser.load_plugin`). `{ok:true}` means Live loaded it; otherwise `error` says why. |
| `GET` | `/api/live/plugins` | Plugins Live has scanned: `{ok, plugins:[{vendor,name,presets:[…]}]}`. Sends `browser.list_plugins`. Needs the PushHack Remote Script. |
| `GET` | `/api/live/plugin-tree` | The scanned plugins grouped in folders: `{ok, tree:{name, folders:[…], plugins:[…]}, note}`. `note` is not empty when `plugin-folders.json` is not valid; the tree then groups by vendor only. |
| `GET` / `PUT` | `/api/live/plugin-folders` | Read or replace the whole folders file `/data/push-hack/plugin-folders.json`. `PUT` returns 400 for a bad folder name. |
| `POST` | `/api/live/plugin-folders/add` | `{plugin, path:["Airwindows","Reverb"]}`. Puts a plugin in a folder and makes missing folders. Safe to repeat. 400 for a bad name; 422 if the file on disk is not valid. |
| `POST` | `/api/live/plugin-folders/remove` | `{plugin, path:[…]}`. Takes a plugin out of a folder. The folder stays in the file. |
| `GET` | `/api/pluginracks` | State of the plugin racks: `{enabled, running, last:{written, removed, failed, err, errors}, last_run}`. `written` counts only new or changed files. `err` is set when nothing changed because of a problem. While Live's own list of plugins is still empty, nothing changes either, and that is no error. `errors` lists problems while the rest still ran. Off by default. |
| `POST` | `/api/pluginracks` | `{enabled: bool}`. Saves `/data/push-hack/pluginracks/settings.json`. `true` starts a sync, `false` removes every rack and default parameter list (`Default.appc`) Push Manager wrote (and nothing else). A rack that you changed and saved under the same name is yours: it stays, and the plugin's own rack is written beside it as "Name (2)". 409 while a run is going. A timer checks Live's plugin database every 3 s and syncs when it changed. |
| `POST` | `/api/pluginracks/rebuild` | Starts a sync now. 409 when the switch is off or a run is going. |
| `GET` | `/api/live/tempo` | Returns the current Live song tempo. Sends `transport.get` to the PushHack Remote Script and returns `{ok:true, bpm:124.0}`. Requires the PushHack Remote Script active in Live. Returns `{ok:false, error}` if the Remote Script is unreachable. |
| `GET` | `/api/live/scale` | The Set's scale, the one Push's Scale button edits: `{ok:true, supported:true, root:9, name:"Minor", intervals:[0,2,3,5,7,8,10], mode:true}` (`root` 0-11 with 0 = C). Sends `get_scale` to the PushHack Remote Script (0.3 or later). `supported` is false on a Live without the scale API. |
| `GET`/`POST` | `/api/live/listen` | The listen track: a silent MIDI track whose input follows the selected track and whose output is a hack's MIDI port, so the hack gets the notes played on Push's pads. `POST {on:true, port:"Stacks Listen"}` makes or finds it (`listen_on`), `{on:false}` stops it (`listen_off`), `GET` reports it. Replies with Browser Bridge's JSON; on failure `ok:false`, `error` and the outputs Live offers. Needs Browser Bridge 0.4 or later. |
| `GET` | `/api/live/script` | The PushHack Remote Script: `{installed, installed_version, running, running_version, protocol, needs_restart, old_scripts}`. `needs_restart` is true when the installed files differ from what Live runs. `old_scripts` lists an old `PushHackBrowser` or `PushHackArrangement` still in the User Library. |
| `POST` | `/api/live/script/remove-old` | Remove one old script. Body `{"name":"PushHackBrowser"}` (only that name or `PushHackArrangement`). Refused (409) until PushHack is installed. Returns the same state. |
| `GET` | `/api/live/playing` | Returns `{ok:true, playing:true\|false}` — whether Live's transport is currently running. Sends `transport.get` to the PushHack Remote Script. |
| `POST` | `/api/live/play` | Starts Live's transport. Sends `transport.play` to the PushHack Remote Script. Returns `{ok:true}`. |
| `POST` | `/api/live/stop` | Stops Live's transport. Sends `transport.stop` to the PushHack Remote Script. Returns `{ok:true}`. |
| `GET` | `/api/presets/facets` | Distinct facet values for the Browser filter UI: `{categories, devices, sources, tags}`. |
| `GET` | `/api/surface` | Home: who owns the surface (`owner`: `outside`, `home` or `app`), the app that owns it, the last app, Home's `entries` in order (`ID`, `Label`, `App`, `Color`, `Star`, `Super`, `HasDeviceView`, `DeviceView`, `Running`, `Status`...), and `device_view` (an app standing in for Push's device view, see [The device view](#the-device-view)). A 404 here means a push-manager without Home. See [Home](#home-the-switcher). |
| `GET` | `/api/surface/session?app=<id>&pass_cc=<cc,...>` | An app's session: server-sent events kept open while the app runs. Events: `ready`, `focus` (`{"input": true}`: the app owns the surface), `blur` (it does not), and a `: ping` comment every second. `pass_cc` are the buttons that still reach Live while the app owns the surface. `&pads=1`: Live goes on playing the pads, and the app hears them too. `&region=6,0,2,2` with it (column, row, width, height from the bottom left): that part of the pads is only the app's, if the Push Display that runs knows regions. `focus` says so with `region`, and has `device_view` and `plugin_view` too. 404 for an id that is not an installed, enabled hack with `surface` in its `hack.json`. A new session for the same app replaces the old one. |
| `POST` | `/api/surface/status` | `{"app", "lines": ["...", "..."]}`: the two lines on the app's card in Home (ASCII, about 14 characters show). 409 without a session. |
| `POST` | `/api/surface/input` | `{"app", "input": false}`: the owning app keeps the screen and gives the pads and buttons to Live (Stacks' listen mode); `true` takes them back. Giving them to Live brings Live's own LEDs back at once. 409 if the app does not own the surface. |
| `POST` | `/api/surface/leave` | `{"app", "to": "live"\|"home"}`: the owning app gives the surface up (its own LIVE button). |
| `POST` | `/api/surface/open` | `{"id"}`: open an entry as if chosen in Home (a hack's web panel). 409 while another app owns the surface. |
| `POST` | `/api/window/open` | For the app that shows a plugin's window (`"plugin_view": true`, header `X-Push-Hack-App`): `{}` gives `{"window", "bundle", "over"}` for the plugin that is selected in Live, or `{"error"}` with lines for the screen. 409 while the app does not show a plugin's window. See [The plugin's window on the Push](#the-plugins-window-on-the-push). |
| `POST` | `/api/window/tell` | `{"window", "lines"}`: lines for the window's program. Gives `{"phase", "width", "height", "over", "rests", "look", "error"}` and, while the window is open, `"picture": {"path", "device", "inode"}`. 409 as above. |
| `POST` | `/api/window/rest` | `{"window"}`: nobody looks at the window any more. Gives `{"ok"}`. |
| `POST` | `/api/surface/star` | `{"id", "star": bool, "super": bool}`: star an entry, or make it the superstar (only one; a superstar is always starred). Saved in `ui_tabs.json`. |
| `GET` | `/api/hacks/installed` | Every deployed hack, read live off each `/data/push-hack/hacks/<id>/hack.json`: `[{id, name, port, web_ui?, enabled}]` sorted by `id`. `enabled` is computed, not read from `hack.json` — it mirrors Push Catalog's own boot-autostart check (see below), not "currently running". The web UI polls it every 10s to hide a feature whose dependency is missing (the Browser tab needs `browser-bridge`) and to build the menu-bar links — see [Menu bar links](#menu-bar-links-for-other-hacks). |
| `GET` | `/api/ui/tabs` | The one ordered list behind both navigations: `{max: 8, entries: [{id, label, source, has_shadow, shadow, shadow_available, requires, has_web, web, web_label, web_path, port}]}`. Built-in Shadow panels plus every installed hack declaring `web_ui` or `shadow_ui`, with the user's saved order and switches applied. |
| `POST` | `/api/ui/tabs` | Save that list. Body is the new order: `[{id, shadow, web}]`. Persisted to `<hackdir>/ui_tabs.json` and applied to a running Shadow UI immediately (panels for tabs that survive the change keep their state). Returns the same shape as `GET`. |
| `POST` | `/api/presets/meta` | Set per-preset metadata. Body `{"path":"…","favourite":true,"tags":["warm"]}` — `favourite` and `tags` are independent (omit to leave unchanged). Persisted to `<hackdir>/preset_meta.json`; shared with the on-device Shadow UI Favourites filter. Returns `{ok, favourite, tags}`. `GET /api/presets` accepts `filter,q,fav,tag,device,source,rack` query params. |

### Entry JSON shape

```json
{
  "name": "MySong.als",
  "path": "/data/Music/Ableton/MySong.als",
  "is_dir": false,
  "size": 204800,
  "mod_time": "2026-05-20T18:00:00Z",
  "extension": ".als"
}
```

### RootEntry JSON shape

```json
{
  "path": "/run/media/MY-DRIVE-sda1",
  "name": "MY-DRIVE-sda1",
  "exists": true,
  "removable": true
}
```

`removable: true` is set for entries discovered under `/run/media` — these are auto-mounted USB drives. Regular configured roots have `removable` omitted/false.

### Rules for all file routes


- **JSON bodies** (`rename`, `copy`): the keys must be written exactly as here, in small letters. Nothing may follow the JSON, and it may have 64 KiB at most. Half an escape (`"\ud83d"`) or bytes that are not UTF-8 are refused. In all these cases the answer is 400 `invalid request body`.
- **Names:** a name may start with two dots (`..x`). A control character in the name of a download becomes a space.
- **Routes** must be written in plain letters. `/api/%6cist` gives 404.
- **Depth:** copy, delete and ZIP refuse a folder with more than 200 levels: 409 `There are more than 200 folders inside each other here. Nothing was changed.`
- **`mod_time`** is in UTC (it ends in `Z`).
- **Errors of the system** are written as `<name>: <reason>`, for example `a.wav: No such file or directory`. Use the status code in a program, not the text.
- **503** `Push Manager is busy. Try again in a moment.`: the request waited for 10 seconds, because too much was running, or because its drive does not answer. A list, a change or a download was not begun. A copy or an upload can also stop in the middle: then its temporary files are removed, as after every error. A ZIP that has begun breaks off.
- **A drive that hangs** stops only itself. At most 3 requests at the same time work on one drive, and at most 12 on all drives together. The others wait. So `/data`, the state of the Push and the picture of its screen always have a free place. What counts is where a path leads: a link in `/data/Music` that leads to a drive counts for that drive. A copy from one drive to another needs a place on both. It takes both or none, so it never holds up the good drive while it waits for the bad one. The list of `/run/media` counts as a drive of its own, because it looks at all of them.

### Stats JSON shape

```json
{
  "cpu_percent": 12.3,
  "top_procs": [
    { "name": "Ableton Index", "cpu": 26.1 },
    { "name": "Live",          "cpu": 8.5  },
    { "name": "Push3",         "cpu": 7.3  },
    { "name": "Push Manager",  "cpu": 0.1  }
  ],
  "memory": { "total": 7964778496, "used": 2147483648, "free": 5817294848 },
  "disk":   { "total": 215485054976, "used": 12884901888, "free": 202600153088 },
  "ip_addresses": ["wlan0: 192.168.1.67"],
  "uptime_seconds": 9240.5,
  "hotspot_password": "mypassword"
}
```

CPU is sampled over a single 250ms window: two `/proc/stat` readings for overall CPU%, plus two `/proc/<pid>/stat` readings per watched process. `top_procs` lists Ableton Index, Live, Push3, and push-manager sorted in that fixed order; a process is omitted if its PID is not found. "Push Manager" counts both of its processes together. `hotspot_password` is read from the first non-empty `hotspot_password` key found in any `PushPreferences.json` matching `/data/.config/Ableton/Live */PushPreferences.json`; omitted if not found.

**Battery:** The `battery` field comes from the power-state SysEx on the Live Port (`daemon/src/screen/power.rs`), not from sysfs (`/sys/class/power_supply/` is empty on Push 3). push-manager only listens: Push3 asks for the state once a second. `percent` is the battery level. `status` is `Charging`, `Plugged in` or `Discharging`. The Stats bar is blue, red at 10 % or less, green at 100 %. The field is left out until the first reply arrives (about 30 s after a cold boot) and when no reply came for 5 s.

---

### VST3 scanning switch

The **System** tab shows four cards, three in a row (PushHack Remote Script, VST3 Plugins, the update of this software, AbletonOS update). On a narrow screen they stack. The **VST3 PLUGINS** card shows if Live scans for VST3 plugins, how many plugins are in `/data/.vst3`, and a button to turn scanning on or off. Code: `daemon/src/live/`.

Live reads the flag only at start. Live has no call to scan again, and a change to the file while Live runs has no effect (tested 2026-11-09). So the button restarts the Push stack:

1. Find `Preferences.cfg` in the folder of the highest Live version in `/data/.config/Ableton/`.
2. Check the byte layout. If it is wrong, stop with an error. Live keeps running.
3. If the flag has the wanted value, stop. Nothing restarts.
4. Copy the file to `/data/push-hack/backup/Preferences.cfg.bak`. If this fails, stop with an error.
5. Answer the HTTP request. Then write the file `live-stopped` and start the guard (see below). If one of them fails, stop: Live keeps running, and the page says "Live could not be restarted safely, so nothing was changed. Try again." If scanning goes on, also make the file `show-plugins` for Push's own **Plugins** category, if it is missing. If that fails, go on, and the page says so. Then turn MIDI intercept off and close the Shadow UI (the same two steps as `/api/display/mode`), ask Live to quit with SIGTERM, as the power button does. If the Set has changes, Live asks on the Push if it should save, and this waits for the answer, 2 minutes at most. **Save** for a Set that has no name makes Live open a file window that nobody can see: push-manager closes it, presses the Push's own **Save** button, which finds a name, and asks Live to quit again. After **Cancel**, or no answer, nothing changes and Live runs on. If Live asks nothing and does not end in 30 seconds, it hangs, and the next step ends it. Then run `/etc/init.d/push3 stop`, wait until no process of the old Live is there, and wait 5 seconds more. After 30 seconds, end what is left of the old Live, with the programs of Ableton that it started. If that does not help in 10 seconds, change nothing.
6. Read the file again, because Live saves it while it runs. Do steps 2 to 4 with the new content. If the layout is wrong now, do not touch the file. Change the one flag byte through a temporary file, a sync and a rename. Keep owner and mode. Read the file again. If it is not what was written, write the old content back.
7. Run `/etc/init.d/push3 start`, and wait until a new Live is there and stays for 3 seconds. This runs after an error too, so Push does not stay without Live. If neither Live nor its launcher is there after 5 seconds, it is tried again, 3 times in all. If only the launcher is there, wait up to 60 seconds. If Live comes later than that, the error message goes away the next time the page asks.

Each run of `push3` has 30 seconds. Live starts at normal priority, as at a boot. Only push-manager itself runs at nice 19.

While Live is stopped, the file `/data/push-hack/plugins/live-stopped` exists, and a second process of push-manager runs, the guard (`pm-live`). If push-manager dies in that time, the guard starts Live. If the guard cannot do it either, the next start of push-manager finds the file, waits 5 seconds after the old Live is gone, and starts Live. More: [docs/architecture.md](../../docs/architecture.md), "How plugins are installed".

The switch does nothing while a plugin job runs (409). **Restart Live** on the Plugins page uses the same code, and turns scanning on when an installed plugin needs it.

push-manager keeps running while Push3 stops. The screen and MIDI come back about 30 seconds after the start. The page asks for a confirmation first. Because Live quits by itself, it does not ask to recover the Set at its next start. Turning scanning off keeps `/data/.vst3`, the plugin database and all presets. A preset for a plugin that Live does not scan fails to load. An Ableton OS update can reset the flag. Press the button again then. More: [docs/vst3-on-push3.md](../../docs/vst3-on-push3.md).

### Plugin windows

**Open window** on the Plugins page shows the plugin's own window. For the user's view, see [docs/vst3-on-push3.md](../../docs/vst3-on-push3.md#a-plugins-own-window). Routes: [docs/api-reference.md](../../docs/api-reference.md).

Two programs run while a window is open, both as user `ableton`, on the last processor core, and only when nobody else wants it (nice 15, `SCHED_IDLE`). Together they get 60 % of one core with the graphics chip and 30 % without it: some plugins draw all the time, and Vital needs a whole core for it without the chip. When they have used it up, Push Manager stops them for a moment (`window/pace.rs`), but not while the user turns something:

- **Xvnc** from TigerVNC 1.16.2, the screen. It is fetched on first use (15 MB, fixed SHA-256) into `/data/push-hack/plugin-window/xvnc-1.16.2/`. It opens no network port, only a Unix socket, and needs a key. It runs with `-dumbSched`, so that each program gets its turn: without it, a plugin that draws all the time can keep the screen for itself, and then the window stands still and closes after 60 seconds. If the Push lacks one of its libraries, the page names it. A folder `lib/` beside `Xvnc` is searched first.
- **`plugin-window`** ([window/](window)), which loads the plugin and shows its window there. It is built into `push-manager`.

On this screen a third, small program runs too: **xcompmgr** 1.1.8 of X.Org, a compositor. It is fetched with Xvnc (18 KB, fixed SHA-256, from Ubuntu 22.04) into `/data/push-hack/plugin-window/xcompmgr-1.1.8/`. Xvnc's screen has no window manager, so nothing there blends windows: without a compositor, the see-through parts of a window are black, and a toolkit that asks for a compositor finds none. It starts through `plugin-window --run`, so it has the same limits and ends with the window. If it cannot be fetched or started, the window opens without it. Push's own screen needs none: its window manager (xfwm4) blends by itself.

The page is [noVNC](src/ui/novnc/README.md). Push Manager checks the origin of its WebSocket, and a token that works once.

One window at a time. It ends when: the user closes it, no page shows it for 30 seconds, nobody uses it for 15 minutes, the plugin gives no sign of life for 60 seconds, both programs together need more than 800 MB, or Push Manager ends. It does not open with less than 1000 MB of free memory.

**The PIN** keeps others in the network out of the window. Each browser needs it once: after a right PIN it gets a random secret as a cookie. The Push keeps only its SHA-256, in `/data/push-hack/plugins/window-browsers.json` (20 browsers at most; one that was not used for 90 days is forgotten). **Forget all browsers** on the Plugins page empties it. It does not encrypt what is typed. It goes away at once with a right PIN, with **Cancel** and when the page closes, else after 90 seconds. It stays on top: what the Shadow UI, Home, an app or a hack draws meanwhile is kept, and the last picture comes when the PIN goes. It is drawn again each second, in case Live or a new hook took the screen. The log says `PIN shown` and `PIN gone`. While it is on the screen, `/api/display/screenshot` and `/api/display/mirror` say 409, also to a request that began before. When Push Manager is stopped, the PIN goes away first.

With **Edit live**, the window of a plugin for Linux that is in the Set is the plugin's own window, of the plugin that plays in Live: no second copy (`window/src/mirror.rs`, `window/src/pace.rs`, `crates/plugin-link/src/view.rs`; [docs/architecture.md](../../docs/architecture.md), "The live link"). Its code runs inside Live.

**Edit live** (a switch in the unfolded row) puts our link in front of the plugin at the restart of Live that brings the plugin in. It is on for every plugin that Push Manager installed, and off for one that you copied by hand. If a plugin loads alone but not with the link, Push Manager turns it off and says so. How it works: "The live link" in [docs/architecture.md](../../docs/architecture.md). Then the window edits the plugin in the Set. With more than one in the Set, the page asks for its number.

**Windows plugins** (`daemon/src/plugins/window/wine.rs`) need `windows-plugins/runtime` and `windows-plugins/prefix` beside our folder, else they have no button. The window gets a Wine folder of its own in `plugin-window/run/wine/`, new each time, with its own `wineserver`: Push Manager holds and ends that one, and never the one that Live's plugins use. Its drive C is a link to Live's. Its registry is a copy (`daemon/src/plugins/window/registry.rs`). At the end its `wineserver` gets a SIGTERM and writes the copy. What the plugin added or changed below `Software\`, without `Microsoft`, `Classes`, `Policies` and `Wine`, goes to `windows-plugins/settings.json` (root only, 1 MB at most). The next window has it at once. Live gets it at the next `/restart`, with `wine reg import` while Live is stopped, 20 s at most. If that fails, Live starts all the same, the page says why, and the next restart tries again. Deleted values do not count. If Push Manager dies while a window is open, the changes of that window are lost. yabridge's editor is on only for this copy (`yabridge.toml` beside a bundle of links), so Live never opens one. All programs with this Wine folder count for the processor share and the memory limit, and are ended with the window. `LogPixels` in the copy gives the plugin the sharpness of the page, twice at most. `Managed`=`N` there matters: without a window manager Wine else waits 2 seconds at each window that closes, and a menu has five. While a menu reaches over the edge, the screen is larger and the page shows all of it smaller.

**Presets** (`daemon/src/plugins/window/presets.rs`): `POST /api/plugins/window/presets` `{"session"}` gives `{"presets": [{"name","folder"}]}`, the `.vstpreset` files in the User Library with the class ID of the open plugin (10,000 at most). `POST /api/plugins/window/preset` `{"session","number"}` loads one, by its place in that list; no path comes from the page. The state goes through `plugin-window/preset` to the plugin's program, and to Live when they are linked. `window.presets` in `GET /api/plugins/window` says if there is a list.

**The makers' own preset files** (`daemon/src/plugins/originals.rs`) go where a plugin's own browser looks: Vital, Surge XT, Valhalla Supermassive. `/data/push-hack/plugins/originals.json` lists what we put there, with SHA-256. Only that goes again, and only unchanged. `done` in it: all files of the set were in place, so one that is missing now was taken away by the user. Without it, the next start makes the missing ones. See [docs/vst3-on-push3.md](../../docs/vst3-on-push3.md).

**A web page that the plugin opens** (`daemon/src/plugins/window/pages.rs`), for example to sign in. The Push has no browser. The window's program gets a folder `run/pages/` first in `PATH`, with scripts named `xdg-open`, `gio`, `x-www-browser`, `sensible-browser`, `firefox` and `google-chrome`. They run `plugin-window --page ADDRESS`, which gives the address to Push Manager through a Unix socket. Its random name is in `PUSH_HACK_PAGES`. Wine's `winebrowser` starts `xdg-open` too, so Windows plugins need nothing more. Live never gets this environment. A Windows plugin that plays in Live asks through one script of its own, `bin/xdg-open` in Wine's runtime, which is in the `PATH` of each plugin. It knows only a fixed name, `run/pages.sock`: a link to the socket, there only while the window shows a plugin of Live. No such window: nothing happens. A program that Push Manager started itself (an installer) gets a no from that script. Only `http` and `https`, 8 KB at most; the last page counts, for 15 minutes. `GET /api/plugins/window` is open to the network, so it has only a number (`page`). The address needs the secret of the session. It is never logged, and it is taken out of the plugin's error text. While a page counts, a window without a viewer stays for 15 minutes.

**A window that is a web page** (`daemon/src/plugins/window/web.rs`, `crates/web-view`). Windows plugins that need Microsoft's WebView2 get a library of ours in its place, and the user's browser shows the page over the picture. It comes from port 7705, open only while such a window is, and only for the browser with the session. See "Windows that are a web page" in [docs/architecture.md](../../docs/architecture.md).

**The answer of a sign-in** (`daemon/src/plugins/window/ports.rs`). Some makers send the browser to `http://localhost:PORT/...`, where the plugin waits, but on the Push. Two ways lead there:

- The user pastes the address: `POST /api/plugins/window/answer`. Only loopback, only a port on which a program of this window listens now (its programs are the ones with `PUSH_HACK_PAGES` in their environment, its ports come from `/proc/net/tcp`), never below 1024 or 7701 to 7710. A Windows plugin that plays in Live is no program of the window, and its sockets belong to Live's Wine server: for its window, the programs with `WINEPREFIX` of Live's Wine folder count. One GET, no redirect, 15 s and 64 KB at most.
- The installer app forwards the port (`installer/connect/src/sign_in.rs`). While its page **Sign in to a plugin** is open, it asks `GET /api/plugins/window/sign-in` through SSH each second. While the Push names a port, the app listens on it on loopback of the computer, and sends each connection through SSH to that port only. 16 connections and 15 minutes at most.

Not covered: links such as `makername://`, iLok, a browser inside the plugin's window, a browser called by its full path, pages that an installer opens.

**An installer that needs the user** has a window too (`daemon/src/plugins/window/setup.rs`). While one waits, `job.setup` has its file name (else the field is not there), and `:setup` is its name in `window/pin` and `window/open`. `POST /api/plugins/window/done` `{"session"}` ends it and takes what it brought; `/api/plugins/cancel` ends it and takes nothing. It runs in Live's Wine folder, see [docs/architecture.md](../../docs/architecture.md), "Installers".

**The graphics chip** draws the windows if `/dev/dri/renderD128` is open to all users. If the window ends by itself within 15 seconds, it opens again without the chip, and this plugin stays without it until Push Manager restarts. To never use the chip, make an empty file `/data/push-hack/plugin-window/no-gpu`.

**The size.** The page says how much room it has, in real pixels. With the graphics chip, the plugin's window gets as large as that, in its own proportions (at most 2560x1600). The plugin must support a scale or another size for it; such a plugin loads twice, because JUCE reads the size of the screen only then and puts its menus by it. Vital supports neither, but takes four fifths of the screen when it opens, so the screen starts larger. It keeps this size until its window opens again. Without the chip, a plugin keeps its own size. The page shows each point as 1, 2 or 3 whole pixels, so the picture stays sharp; only a picture larger than the page is made smaller. It is sent without loss.

**Wi-Fi.** The Wi-Fi of the Push sleeps between packets, and then a click needs up to 2 seconds. While a page on Wi-Fi shows a window, Push Manager switches the power saving off (`iw dev wlan0 set power_save off`), and on again after that. If it was off already, nothing changes. The file `plugin-window/wifi-power-save` says that it must be switched on again: the next start of Push Manager and `uninstall.sh` look at it. A stop of Push Manager and a restart of the Push do it too. If `iw` does not work, one small packet goes to the viewer each 20 ms instead.

### Plugins page

The **Plugins** page installs VST3 plugins with their presets, and removes them. For the user's view, see [docs/vst3-on-push3.md](../../docs/vst3-on-push3.md#the-plugins-page). To add a plugin to the list, see [docs/plugin-recipes.md](../../docs/plugin-recipes.md). Code: `daemon/src/plugins/` and `src/ui/app.js` (the page).

**`GET /api/plugins`** answers 200 with this JSON. It runs no helper and reads no plugin, so the page can ask every second while a job runs.

```json
{
  "rows": [
    {
      "id": "vital",
      "name": "Vital",
      "kind": "synth",
      "size": 47272617,
      "hosts": ["builds.vital.audio", "muted.io"],
      "homepage": "https://vital.audio",
      "phase": "ready",
      "managed": true,
      "installed": true,
      "recipe": true,
      "windows": false,
      "packs": [
        {"plugin": "Vital", "name": "My presets", "source": "user", "count": 12, "same": 2}
      ],
      "missing": {
        "names": ["muted.io"],
        "size": 14092875,
        "hosts": ["muted.io"],
        "removed": ["muted.io"]
      }
    }
  ],
  "job": {
    "running": false,
    "stopping": false,
    "what": "install",
    "id": "vital",
    "step": "",
    "done": 0,
    "total": 0,
    "notes": [],
    "error": "",
    "setup": ""
  },
  "scan": "on",
  "restart_needed": false,
  "restarting": false,
  "windows": {
    "on": false,
    "ready": false,
    "installed": false,
    "bytes": 0,
    "download": 219786920,
    "waits": false
  },
  "error": ""
}
```

| Field | Meaning |
|---|---|
| `rows` | First the recipes, in the order of `recipes.json`. Then the rest by name: plugins that the user added, plugins copied by hand, and preset sets whose plugin is gone. |
| `id` | The recipe's ID. `user-<name>` for a plugin from `/add`, `disk:<path>` for one copied by hand, `packs:<plugin>` for sets with no plugin. Use it for `/install` (recipes only) and `/remove` (managed plugins only). |
| `kind`, `homepage` | From the recipe. Empty for a row with no recipe. |
| `size`, `hosts` | What a new install downloads, in bytes, with the preset files, and from which hosts. 0 and `[]` with no recipe. |
| `phase` | `""`: not managed. `restart`: in place, but Live did not see it yet. `staged`: waits in `staged/` for the restart, because another copy is in its place. `ready`: installed. `removing`: goes away at `/restart`. |
| `managed` | Push Manager installed it. |
| `installed` | The plugin is on the disk, or waits in `staged/`. |
| `recipe` | It has a recipe, so `/install` works. |
| `windows` of a row | It is a Windows plugin, or a recipe for one. |
| `packs` | The preset sets. `source` is `recipe` or `user`. `count` is all presets of the set, with the `same` ones that were in the User Library already. When another set that holds such a file is removed, the file goes to this set, and `same` gets smaller by one. |
| `missing` | What `/install` would download now, for a managed plugin with a recipe that is on the disk. `names`: the preset sets that are not here. `size` and `hosts` count the plugin's own file too when it is needed: a set is inside it, or the plugin itself must come again. So `names` can be empty with a `size` that is not 0. `removed`: those of `names` that the user removed. The others failed to download or are new in the recipe. All of it is empty while a job runs. A plugin that was changed by hand is not seen here. |
| `job` | The job that runs, or the last one. `what` is `install`, `add`, `windows` or `""`. `id` is the recipe, for `install`. `done` and `total` are bytes; `total` 0 means not known. `notes` are sentences for the user, `error` is one. They stay until the next job starts. A Live restart adds to them. |
| `scan` | The VST3 scanning switch: `on`, `off` or `unknown`. |
| `restart_needed` | A plugin waits for `/restart`. Windows plugins that are off and out of the way do not count. Also when `windows.settings` is there. |
| `windows` | The switch for Windows plugins. `on`: the switch. `ready`: Wine and yabridge are whole, and of this version of Push Manager. `old`: there (`true`) only when they are whole, but another version made them. The page then says "Wine needs an update", not "Wine is damaged". Turning on again makes them new. `installed`: they are on the disk. `bytes`: how much they use. `download`: what turning on downloads. `waits`: it is off, and a Windows plugin is still in Live's folder, until `/restart`. `settings`: only there, and `true`, when a plugin stored something in its window that Live gets at `/restart`. |
| `restarting` | A Live restart is going on. |
| `error` | Why nothing can change now, or what went wrong at the last restart: Live could not be stopped (then no plugin changed), scanning could not be switched, or Live did not start again. It stays until the next restart. `""` if all is well. |

**The POST routes** answer `{"ok": true}`. `/pack/remove` adds `"kept"`: the number of presets that stay because the user changed them. An error is `{"ok": false, "error": "<sentence>"}`, but 405 is plain text. A JSON body can have 4096 bytes. `/install` and `/add` answer when the job has started; read `GET /api/plugins` for the end.

| Status | Routes | When |
|---|---|---|
| 400 | `install`, `remove`, `pack/remove` | The JSON is bad |
| 400 | `add` | Not a multipart upload, no files in it, a bad path, a path twice, or cut off |
| 403 | all POST routes | The request comes from another web site, or `read_only` is on |
| 404 | `install`, `remove`, `pack/remove` | No such recipe, no such managed plugin, no such set |
| 405 | all | Wrong method |
| 408 | `add` | The upload took more than 1 hour |
| 409 | all POST routes but `cancel` | A job runs, Live restarts, something else is being changed (a removal, or Prepare for update), this software updates itself, or Push Manager is still starting |
| 409 | `cancel` | No job runs |
| 413 | `add` | More than 2 GB or more than 20,000 files |
| 422 | `restart` | VST3 scanning must go on, and `Preferences.cfg` is missing or has an unknown layout. Live is not restarted |
| 500 | `add`, `remove`, `pack/remove`, `restart` | A file cannot be read or written. Also `add`, when the user stopped the job during the upload |
| 503 | all POST routes but `cancel` | Plugins cannot be installed on this system: the user `ableton` or the group `users` is missing |
| 507 | `add` | Less than 3 GB is free, or the work folder cannot be made |

**Requests from another web site** get 403, as on all routes that change something. See [Security model](#security-model).

**`/add`** takes `multipart/form-data`. Before each file part, send a field `relativePath` with the file's path, such as `My Synth.vst3/Contents/x86_64-linux/My Synth.so`. Without it, the file name of the part counts. The name of the file part itself does not matter. A path has `/` between the parts, no `..`, no `\` and no control characters, 32 parts at most, and 255 bytes in each part. Files go to the disk as they come in, not to memory. An upload with no data for 1 minute ends.

```bash
curl -F 'relativePath=Lead.vital' -F 'file=@Lead.vital' http://push.local:7701/api/plugins/add
```

**The question before Restart Live** names each plugin that goes away. Push Manager does not know if the open Set uses it: the PushHack Remote Script has no call that lists the devices of a whole Set.

**Windows plugins:** `daemon/src/plugins/windows.rs`. How they work: [docs/architecture.md](../../docs/architecture.md), "Windows plugins".

**A restart** stops Live, puts plugins in and takes them out (20 seconds at most), and starts Live again. Then, with Live back, it deletes the old plugins and the presets that came with a removed plugin. If scanning is off and a managed plugin needs it, the same restart turns it on. The start is tried 3 times, until Live really runs. If push-manager dies while Live is stopped, a second process starts Live (see "VST3 scanning switch" above).

## Safe start

At each start of the Push app, the script `start-guard` of [push-display](../push-display/README.md) decides if our screen is loaded. Push Manager reads its answer and can change it. Code: `daemon/src/safestart/`. The fields and reasons are in [docs/api-reference.md](../../docs/api-reference.md), "Safe start".

**Prepare for update** (`POST /api/safestart/prepare`):

1. It reads `/etc/init.d/push3`, and never writes it. The file must have the line that asks `start-guard`, and no other line that loads `push_hook.so`. If not, nothing would read `off`: the answer is 501 and nothing changes.
2. It writes the note `suspended`: hacks may be off. The note goes away when `push-catalog -resume` has ended well.
3. It runs `push-catalog -suspend`. This stops the catalog hacks and removes their start at boot. The list of hacks that were on stays.
4. If one hack cannot be turned off, it runs `push-catalog -resume` and answers with the names. The Push is then not ready.
5. It writes the file `off` last. After a power cut in the middle, the screen is still there. The reason is then `suspended`, and `POST /api/safestart/on` turns the hacks on.

**Turn it back on** (`POST /api/safestart/on`) sets the count of failed starts to 0, removes `off`, and then turns the hacks on again if the note `suspended` is there. For the reason `version` it also allows this one AbletonOS version. If a file cannot be written, it stops before the hacks: a prepared Push stays ready. If one hack does not start, the screen still comes back, and the answer names the hack. The reason is then `suspended` until all hacks are on. If the screen cannot come back (reason `guard` or `watcher`), the same call still turns the hacks on.

**Is the Push ready for the update?** Push Manager looks at the running Push app, not only at its files. It says "Ready" only if the Push is prepared, this is a quiet start, and a Push app runs without the hook. In all other cases it says "Not ready", also when the Push app cannot be read. The table is in [docs/push3-internals.md](../../docs/push3-internals.md), "Safe start". Code: `daemon/src/safestart/hook.rs`.

If `push-catalog -resume` needs more than 2 minutes, it goes on by itself. Until it ends, both routes answer 409. They also answer 409 when Push Catalog is doing something else.

Nothing here restarts Live or the Push app. The user turns the Push off and on.

**On the web page:** a yellow bar on every page tells why the screen is off (or that the hacks are still off, reason `suspended`), with one button. It reads the state when the page loads, when the tab comes back to the front, and when you open System. While the Push is prepared, it also reads it every 5 seconds. "Ready" shows only from an answer that is less than 10 seconds old, never while a press runs, and never from before the tab was hidden. If a request fails or takes more than 4 seconds, the page says "Push Manager does not answer", and asks again by itself. After a press it says what to do next. An error stays in the bar until you press **Dismiss** or the state changes. For the reason `crashes` it names the newest plugins. The System page has the card **AbletonOS update** with the button **Prepare for update**. It asks once.

**Restart Live on the Push:** the SYSTEM tab has `RESTART LIVE` on button 3. Press it twice. It does the same as **Restart Live** on the Plugins page. After an install the Push shows for 6 seconds that new plugins are ready.

**Codes for a phone on the Push:** the SYSTEM tab has `WEB PAGE QR` on button 5 and `REPORT` on button 7. Button 5 shows a QR code of `http://<address>:7701`, with the address as text beside it. Button 7 makes a support report first (see "Support report") and then shows the code of its short address. With more than one address, the same button shows the next one, and after the last one the code goes. Any other key, a knob or a question takes it away. The button of the code that is shown is green. The addresses are the IPv4 ones of `/api/stats`. No address: the screen says that the Push is in no network.

**On the Push screen:** the SYSTEM tab has `PREPARE UPDATE` on button 1. The first press asks. Press button 1 again within 8 seconds to confirm. Any other key cancels. Another tab, a knob, or closing the Shadow UI cancels too (the same for the VST3 switch). For half a second after a run, button 1 does nothing. When the Push is prepared, the tab says if the update may start, and button 1 is `CANCEL` (one press). The other reasons show only on the web page. Code: `daemon/src/screen/list/system.rs`.

**Quiet start:** when Push Manager starts, the Push is prepared, and no running Push app has `push_hook.so` loaded, it runs its web page only. First it gives the buttons and the screen back to Live in the files `midiflt` and `framebuf`, if an app had them. It does not open the display memory, a MIDI port or Home, and it does not update the plugin racks. Routes that need the screen answer 503 (`/api/display/direct`: 409). `/api/midi/ports` answers with an empty list, and the header `X-Push-Hack-Note` says why. After **Turn it back on**, this lasts until the next start of Push Manager.

If the Push app has the hook, the power cycle has not come yet, and Push Manager starts as always. In a quiet start it looks every 5 seconds if a Push app with the hook comes, for example because another installer put its old line back. Then it goes on as in a normal start, but does not touch the buttons and the screen: an app may have them already.

**Our own restarts** do not count as failed starts. Before each stop and each start of the Push app, `vst3scan.Ctl` runs `start-guard planned`. If this fails, the restart goes on.

**Newest plugins:** each **Restart Live** writes the names of the plugins it put in to `guard/newest-plugins`. If Live then crashes, the page can name them.

## Security model

- **Path traversal prevention:** every path is checked twice (`daemon/src/files/place.rs`). First the text of the path must be under `allowed_roots`. Then all links in it are followed, and the result must be under the real folder of a root again. If not, the answer is 403 and `This link leads out of the folders that Push Manager may use.` If the root itself is not there, the answer is 404.
  - Links from one allowed root to another work.
  - After the check, all work goes through opened folders and single names, and no link is followed any more. If somebody changes a folder into a link after the check, the answer is 409 `Somebody changed this folder just now. Try again.`
  - Delete and rename act on a link itself, never on its target.
  - A folder ZIP leaves out links to folders, broken links and links that lead out. The log names them.
  - Only plain files can be read. A pipe, a socket or a device gets 403, and a folder ZIP leaves it out. Any other error ends the ZIP, and the download fails.
- **Advanced mode:** the checkbox on the home page adds `advanced=1` to `/api/roots`, `/api/list` and `/api/download`. Then `/data` is a root, hidden files show, and any path under `/data` can be listed or downloaded. It is read-only: upload, delete, rename and copy stay on `allowed_roots`, and a folder ZIP is refused outside them. The choice is kept in the browser (`localStorage`).
- **Changes from other web sites:** only Push Manager's own page can change something from a browser. `daemon/src/origin.rs` checks every request before its route runs (the headers `Sec-Fetch-Site` and `Origin`).
  - A `POST`, `PUT` or `DELETE` from a page on another host or another port gets 403 and `{"ok": false, "error": "This request comes from another web site."}`. This includes the page of a hack on the same Push.
  - `/api/delete`, `/api/unmount`, `/api/live/play`, `/api/live/stop` and `/api/surface/session` also act on `GET`. A `GET` or `HEAD` to them from any browser gets 403.
  - Hacks and `curl` do not send these headers, so they work as before. The page of a hack calls the hack's own server, and that server calls Push Manager. Do not copy the browser's `Origin` or `Sec-Fetch-Site` header into that call.
- **Reading from other web sites:** `/api/roots`, `/api/list`, `/api/download`, `/api/stats` (which contains the hotspot password) and `/api/report` (the address of a support report) are closed to pages of other web sites. Such a request gets 403 before the route runs, with the same error text.
  - The page of a hack on the same Push may read them: the same host, any port. The answer then has the page's own origin in `Access-Control-Allow-Origin`. The host must be written in the same way. A page opened as `http://push.local:7711` cannot read from `http://192.168.1.5:7701`.
  - Hacks and `curl` send no `Origin` and no `Sec-Fetch-Site`, so they work as before.
  - A foreign page can load an address as a picture, a script, a form or a link. To plain `http`, browsers then send neither header, so the route runs. The page cannot read the answer: `Cross-Origin-Resource-Policy: same-site` and `X-Content-Type-Options: nosniff` tell the browser to drop pictures and scripts, and a form or a link only opens or downloads the answer for the user.
  - **A foreign name for the Push's address (DNS rebinding):** the owner of a web site can point its name to the address of your Push. For the browser, the page and Push Manager are then the same site. So a browser gets 403 for every route, unless the name in `Host` is one that no web site can have: an IP address, a name without a dot, or a name that ends in `.local`, `.localhost`, `.localdomain`, `.lan`, `.home`, `.internal`, `.intranet`, `.private`, `.home.arpa` or `.fritz.box`. The answer says which address to open. If your network gives the Push another name, use its IP address. Hacks and `curl` are not checked. Push Catalog has the same rule (`daemon/src/names.rs`).
  - **Still open: all other `GET` routes.** Every page can read them, for example `/api/status` and the picture of the screen.
- **No auth:** trusted-network model — Push hotspot or local LAN only. Do not expose to internet.
- **Read-only mode:** set `"read_only": true` in `hack.json` to disable all write operations.
- **Root protection:** cannot delete or rename an allowed root directory itself, or a folder that contains one. Each folder directly under `/run/media` counts as a root: a USB drive cannot be deleted or renamed, but the files and folders on it can. The Files tab on the Push has the same rule.
- **Never into another disk:** before a folder is deleted, Push Manager looks at everything in it. If another disk is mounted there, the answer is 409 and `Another disk is mounted in this folder. Nothing was deleted.` This includes a folder of the same disk that is mounted a second time (bind mount). A kernel older than 5.8 cannot tell that one apart; the Push has 5.15. A disk that somebody mounts between the look and the delete is not seen. Rename moves a mounted disk along with its folder, and copy only reads it.
- **Atomic uploads:** an upload or a copy is written under a random name and gets its real name at the end, when all of it is there. So there are no partial files. On the Push's own disk the temporary files are in `files-tmp/` in the folder of Push Manager. Only root can read this folder, and it is emptied at each start. On another disk they are in the target folder and are called `.push-upload-...`. A file that replaces another one is first written out to the disk (`fsync`), so a power cut leaves the old or the new file.
- **Free space:** on the Push's own disk 1 GiB always stays free, because Live may record. If an upload or a copy needs more, the answer is 507 and nothing is left of it.
- **Other programs of the Push first:** on the Push's own disk, Push Manager writes in parts of 4 MiB. Of one file, the next part comes only when the part before is on the disk. All actions together have at most 16 MiB on their way. There is a real sync only for a copy or when a file is replaced, always before the new file or folder gets its name. Before it begins, all of these parts are on the disk: else the disk's journal waits for them, and a recording in Live waits for the journal. Only the new files and folders of a copy, and uploaded files that replace others, are synced. So data that other programs left waiting is not written with it. Of many files, 64 are synced in one go, then other actions have their turn. On ext4 with a journal, as on the Push, such a group needs only one `fsync`: first the data of all its files is written, then the last one gets its own time once more, and the `fsync` of this one writes everything that the journal has until then. An `fsync` for each file would fill the journal of the Push, which has only 4 MB, and Live waits while it is emptied. On any other disk each file gets its own `fsync`. Only if another program has moved such a file away meanwhile, Push Manager syncs the whole disk. Plugins and preset sets are installed in the same way, in the same groups. The Python helper that unpacks them writes in the same parts, has 8 MiB waiting at most and never syncs. On a USB drive Live does not record, so there Push Manager syncs after every 16 MiB.
- **Errors of the Push's own disk:** if the disk does not take a part of an upload or a copy, the answer is an error and nothing is saved. Push Manager does not wait for an upload of small new files (each less than 4 MiB). If the disk does not take one of those, the answer is already 200, and only the log has the error (`the disk did not take all of ...`).
- **USB drives:** the answer to an upload, copy, rename or delete comes only when the change is saved on the drive. After it you can pull the drive out. So these actions take longer on a slow drive. Do not pull the drive out before the answer. If the drive reports an error while it saves, the answer is 500 and `The drive reported an error while saving. The change may be lost or not complete`, with the reason. On the Push's own disk Push Manager does not wait: nobody pulls it out, and Live records there. A power cut in the first 30 seconds or so can lose a new file there, but never the old version of a file that was replaced. Code: `daemon/src/files/shelf.rs` and `steps.rs`. Tests: `make -C hacks/push-manager test-rust` (Docker).
- **Leftovers on a drive:** if you pull a drive out during an upload or a copy, or the power fails, a file `.push-upload-...` can stay on it. On most drives the next upload or copy to that folder removes it when it is older than a day. **On a FAT or exFAT drive Push Manager never removes it, and you should not delete it on the Push either:** it can share its data with a file that is whole, and deleting it would break that file. First let a computer repair the drive (Windows: Properties > Tools > Check. macOS: Disk Utility > First Aid). Then you can delete the leftover.
- **Drive not plugged in:** an upload or a copy to `/run/media/<name>` needs a real drive there, else the answer is 409 `This drive is not plugged in.` Nothing can be written directly into `/run/media`.
- **File ownership:** push-manager runs as root. All created/uploaded/copied files and directories are `chown`-ed to match the destination parent directory's owner (new folders too: they get the owner of the deepest folder that was there before). A copied folder keeps its mode, but not the setuid bit. The setgid bit comes from the folder above. This ensures files copied to `/data/Music/` are owned by `ableton:users` and are visible in Push's Live UI.
- **Unmount scope:** `/api/unmount` only accepts paths directly under `/run/media/` — one level deep, no traversal.

---

## Command line

| Flag | Effect |
|------|--------|
| `-config <path>` | Path to `hack.json` (default `hack.json`) |
| `-port <n>` | Override the port from the config |
| `-version` | Print the release this binary comes from, then exit |
| `-release-keys` | Print the numbers of the keys that updates must be signed with, one per line, then exit. Prints nothing if there are none |
| `-finish-update`, `-update-dir <dir>` | Internal. The update helper uses them. Do not run them by hand. |
| `-live-guard` | Internal. push-manager starts itself with it before it stops Live. Do not run it by hand. |

## Configuration (`hack.json`)

```json
{
  "id": "push-manager",
  "name": "Push Manager",
  "version": "1.0.0",
  "port": 7701,
  "binary": "push-manager",
  "enabled": true,
  "allowed_roots": ["${USER_DATA}/Music", "/run/media"],
  "settings": {
    "max_upload_size_mb": 512,
    "show_hidden_files": false,
    "read_only": false
  }
}
```

`${USER_DATA}` is resolved at deploy time by `install.sh` to the detected user data directory (typically `/data`).

**`/run/media` is a special root.** Instead of exposing `/run/media` itself as a browsable directory, `handleRoots` enumerates its subdirectories and emits each mounted USB drive as its own root card. A device ID check (`syscall.Stat_t.Dev`) filters out leftover empty directories from previously-unmounted drives — only subdirectories on a different filesystem than `/run/media` (i.e. genuinely mounted drives) are included. Swap partition mounts (names starting with `swap`) are also excluded.

---

## Two processes

`push-manager` is one Rust program that runs as two processes:

- **The watcher**, `push-manager`. The service script starts and stops it. It opens port 7701, starts the worker, and sleeps.
- **The worker**, `pm-parts` in `top`. It does all the work: the web page, all routes, the screen, buttons, lights and MIDI.

If the worker ends by itself, Live gets its screen and buttons back at once. The watcher writes the reason in the log and starts a new worker after 1 second. A request that was running is cut off, and a new one waits until the new worker answers. A worker that hangs while Home, the list or an app has the buttons is killed after about 20 seconds, and the same happens. Five ends in 10 minutes: Push Manager stops, and the log says why. It starts again with the Push, or with:

```bash
/etc/init.d/push-hack-push-manager restart
```

If the worker ends while it restarts Live, a third process, `pm-live`, starts Live again. It does not need the other two. Updates and Prepare then say `Live is restarting. Try again when it is done.` until Live had time to come back (3 minutes at most, or as long as `pm-live` works).

Only one of these runs at a time, no matter who does it: a job of the Plugins page, a change of plugins, a restart of Live, an update of this software, Prepare for update.

A USB drive that hangs can keep an old worker alive after a restart of Push Manager. Then the new one cannot start, because only one may use `files-tmp/`. This does not count as one of the five ends. The watcher tries again after 5 seconds, after 10 seconds, and then every 30 seconds, until the drive answers or is pulled out. The log says `the Push Manager before this one still runs` for the first three tries, and then once an hour.

An upload that stops for 60 seconds gets 400 `The request was cut off: ...`. A download may take as long as it needs, and the client may pause it for almost 5 minutes. If 256 requests are running and none ends within 10 seconds, the next one gets 503 `Push Manager is busy. Try again in a moment.` If an answer breaks off in the middle, the connection closes, so a download never looks complete when it is not.

`parts` in `GET /api/status` is there for older hacks and pages. Everything in it says `rust`. A file `go-parts` from an older version has no effect any more.

Until 0.2.1 Push Manager was a Go program. Times in the log are UTC, with a `Z`.

**One case needs a restart of the Push:** if the worker hangs in the kernel and the watcher is killed with `kill -9` at the same moment, the old worker keeps port 7701 until the Push is turned off. The log says `server error: port 7701`.

**Tests:** `make -C hacks/push-manager test-rust` (Docker).

---

## UI Features

### Navigation
- Home screen shows root directory cards
- Breadcrumb trail in sticky header
- Browser back/forward button works (History API `pushState`/`popstate`)
- "‹ Back" button in header
- "SYSTEM" button → stats page
- "PLUGINS" button → [Plugins page](#plugins-page)

### Menu bar links for other hacks

Any hack installed on the device can put its own link in Push Manager's menu
bar. There is no API to call and no code to add here — the hack declares
`web_ui` in its own `hack.json`:

```jsonc
{
  "id": "automation",
  "web_ui": { "label": "Automation", "path": "/" }
}
```

Push Manager links it as `http://<this-host>:<port><path>`, using the
`port` Push Catalog assigned the hack at install time — the hack does
not declare a port itself. This is the same field Push Catalog reads
for its "Open" links, so a hack that already works there needs no change.
Full field reference:
[catalog/schema.md](../../catalog/schema.md#navigation-hooks-hackjsons-web_ui-and-shadow_ui).

Notes:

- A hack with no `web_ui` (a Remote Script, `push-display`, Push Manager
  itself) gets no link. That is the intended way to opt out.
- Links come from `GET /api/ui/tabs`, polled every 10 seconds, so one appears
  or disappears within 10s of an install or removal — no restart.
- The user can turn any link off and reorder them (see below).
- Push Catalog always has a link. It is a core hack on a fixed port, so
  the built-in **Catalog** entry carries the link itself rather than waiting
  for the installed copy to declare `web_ui` — an older catalog build, or one
  installed under a different id, still gets one. It is an ordinary entry
  otherwise: the user can switch it off or move it.
- The link only points at the hack's UI. It does not embed it, and Push
  Manager never checks whether the hack is actually running.

### Tab settings (Display → Tabs)

One ordered list drives both navigations: the Shadow UI's tab strip on
Push's screen, and the web menu bar above. Each entry has two switches —
**Shadow** and **Web** — and a switch is only shown for a navigation the
entry can actually appear in (a built-in panel is Shadow-only; a hack that
declares just `web_ui` is Web-only).

Reordering is a pair of ↑ / ↓ buttons rather than drag-and-drop: this page
gets used on a phone, next to the hardware.

- Order and switches persist to `<hackdir>/ui_tabs.json` and apply to a
  running Shadow UI the moment you hit Save — no restart, and a tab that
  survives the change keeps its state (a browser cursor, a fetched catalog).
- Push 3 has 8 top buttons, so only the first 8 switched-on Shadow tabs are
  drawn. Anything past that is greyed out and labelled, rather than silently
  doing nothing.
- An entry whose dependency is missing (the Browser, Plugins and Presets tabs need the
  PushHack Remote Script) shows as unavailable and is skipped on the hardware.
- A hack the config has never seen — one just installed — is appended at the
  end with both switches on, so new things show up rather than going missing.
- Turning every Shadow tab off leaves the last frame on screen. The Shadow UI
  is still reachable; give it at least one tab to get a usable screen back.
- A hack **disabled** through Push Catalog (service stopped, its
  boot-autostart link removed, files kept) drops out of the list entirely —
  no dead menu-bar link, no Shadow tab that never answers. Re-enabling it
  brings the entry back on the next poll with its saved order/switches
  untouched; it doesn't reset to "just installed".
- Every entry that shows in [Home](#home-the-switcher)
  (an app, or a switched-on Shadow tab) also has a **star** switch and a
  **superstar** choice. Starred entries come first in Home; the superstar
  opens from anywhere with Shift + Help, Help. There is one superstar:
  choosing one clears the others, and choosing it again clears it. Home's
  STAR button sets the same switches. Both are saved in `ui_tabs.json` as
  `star` and `super`.
- A hack that declares `surface` (an app of Home) is listed here
  too, marked "app", even with no `web_ui` or `shadow_ui`.

### Plugin folders

With many plugins the flat list is long to scroll. The PLUGINS tab and the web Browser's Plugins view group plugins in folders. The folders come from one file on Push, `/data/push-hack/plugin-folders.json`:

```json
{
  "folders": [
    {"name": "Airwindows", "folders": [
      {"name": "Reverb", "plugins": ["Reverb", "MatrixVerb"]}
    ]},
    {"name": "Synths", "plugins": ["Surge XT", "Dexed"]}
  ]
}
```

- Folders nest up to 8 levels. Folder names use letters, digits and punctuation only (the Push screen cannot draw accents), 1 to 40 characters, no `/`.
- Folders and plugins show in the order of the file.
- A plugin name must match a scanned plugin exactly. A name that matches nothing is ignored. A folder with no plugin in it is hidden.
- A plugin can be in more than one folder.
- A plugin that is in no folder goes into a folder with the name of its vendor (`Other` if it has none). If a top-level folder has the same name, it goes there.
- With no file, every plugin is grouped by vendor. A file that is not valid shows a note on the screen and in the web page, and the list still works. Edits are refused until you fix the file.
- Push Manager reads the file again when the tab refreshes (every 10 seconds). No restart is needed.

**In the PLUGINS tab:** folders show first (Push's folder icon, the name and the plugin count), then plugins (Push's VST3 effect icon). The web Browser uses the same icons. Jog press, D-pad right or **Load** opens a folder. **Back** (D-pad left or button 2) goes up one folder and keeps your place. The line above the list shows the path.

**VST3 scanning (button 8):** the last button under the screen shows `VST3 ON` (green) or `VST3 OFF` (red). It does the same as the System tab card in the web UI. The first press shows a notice over the list: Live restarts, the current set is lost, and the screen and MIDI come back in about 30 seconds. Press button 8 again within 8 seconds to confirm. Any other key, or the 8 seconds, cancels. After the confirm, MIDI intercept goes off, the Shadow UI closes, and Live restarts. The button is empty when the `Preferences.cfg` layout is not the expected one.

**Airwindows:** `scripts/VST/make-plugin-folders.py` writes the file from `Airwindopedia.txt`, one folder for each category. See `docs/vst3-on-push3.md`.

### Presets of the selected plugin (tab PRESETS)

`daemon/src/screen/list/presets.rs` draws it, `daemon/src/plugins/window/hand.rs` does the work. It needs the PushHack Remote Script 0.6.4 or later, and **Edit live** for the plugin.

- **Which plugin:** the one that is selected in Live. In a selected rack, the plugins inside it: with more than one, the screen asks. The tab looks again when another device is selected.
- **Which device:** Live does not say which live link belongs to which device. With more than one device of the same bundle, Push Manager compares the names and values of the parameters that Live shows with those that each link gives. If exactly one is the same, it is this one. Else the screen asks for the number, the same number as in the web page. It never guesses. A device whose window is open cannot be asked, so then the screen asks too.
- **Buttons:** 1 LOAD (or the jog wheel, or D-pad right), 2 BACK, 3 UNDO, 4 FOLDERS, 5 SAVE, 8 LIVE. A press while a preset loads is not lost: the last one counts.
- **UNDO** has one step: the sound from before the first load. It is only in memory, until you choose another device or the screen closes.
- **SAVE** writes `Plugin Presets/<plugin>/Saved/<plugin> <number>.vstpreset` in the User Library, with the first free number. It never writes over a file.
- **Pads:** while this tab is in front, Live gets the pads, their pressure and the touch strip. On the other tabs it does not.
- **The plugin's window is open in a web page:** it has the live link, so it loads the preset, and gives us the sound for UNDO and SAVE.
- **Not in the list:** sounds that exist only in the plugin's own browser, in the maker's own format. Also not the programs that a plugin reports through VST3.
- The routes are `/inside/presets/find`, `match`, `load`, `undo`, `save` and `forget`. Only the screen can ask them.

### The plugin's window on the Push

The window that a plugin has on a computer, on the screen of the Push. It is a layout of Push's device view, not a tab and not an entry of Home. `daemon/src/screen/window.rs` draws it and reads the buttons, `daemon/src/plugins/window/push.rs` runs the window program, and `window/src/mirror/push.rs` is the part of that program. It needs the PushHack Remote Script 0.6.4 or later, and **Edit live** for the plugin. The window is the one of the plugin that plays in Live. No second copy of the plugin is loaded.

**Open and close:** select a plugin in Live, so that Push shows its device view. Press **Device View** again: the plugin's window opens. Press **Device View** once more: Push's own parameters are back.

| Control | What it does |
|---|---|
| The pad in the bottom right corner (white) | The stick, as the pointing stick between the keys of a laptop. Put a finger on it and push it a little to one side: the pointer goes that way, and it goes on for as long as the finger stays there. The farther the finger is from where it landed, the faster the pointer goes. Let the finger come back a little, or lift it: the pointer stands. |
| The pad left of the stick (green) | The left mouse button, for as long as a finger presses it. Hold it and use the stick: that is a drag. |
| The pad above the stick (red) | The right mouse button. |
| The pad above the left button (blue) | Hold it, and the stick is the mouse wheel: push the stick up or down. A short press of it alone is the middle mouse button. |
| The other 60 pads | They play, as before. |
| A mouse on the USB port of the Push | The pointer follows it. Its left, right and middle buttons and its wheel work as on a computer. See "A mouse on the USB port" below. |
| Knob 1 and knob 2 | Move the pointer sideways, and up and down. |
| Knob 3 | The speed of the stick, in 9 steps. The screen says the step. It stays until Push Manager starts again. |
| Knob 4 | The acceleration of the stick, in 5 steps: how the speed grows as the finger goes farther. At step 1 it grows evenly. At step 5 the pointer is slow near the stick and gets fast late. It starts at step 3. The screen says the step. It stays until Push Manager starts again. |
| Knob 5 | The speed of a mouse on the USB port, in 9 steps. It starts at step 5. The screen says the step. It stays until Push Manager starts again. |
| Jog wheel | The mouse wheel. A press is a click. |
| Button 1 CLICK | The left mouse button, as long as you hold it. |
| Button 2 RIGHT | The right mouse button, as long as you hold it. |
| Button 3 ZOOM | 100 %, 200 %, 50 %. |
| Button 4 HOLD | Keeps the left mouse button down until you press it again (amber). So you can drag a knob of the plugin with one finger. |
| Button 8 LIVE, Help | Close the layout. |
| Mixer, Clip, Session View, Add, Swap, Settings, Set, User, New | Close the layout, and the press goes on to Push. |

The names of the buttons stand on the screen for 3 seconds after a press of one of them. The pointer says what the mouse does: it is amber while the left button is down, red while the right one is, and blue while the stick is the wheel. Knobs 6 to 8 do nothing here. Play, Record, Capture, Metronome, Tap Tempo, Undo, Octave, Repeat, Accent, Note, Session, the tempo and volume knobs and the scene buttons stay with Live.

- **The picture** is a part of the window, 960 x 160 pixels of the screen. At 100 % that is 960 x 160 pixels of the window, at 50 % it is 1920 x 320, at 200 % it is 480 x 80. The part follows the pointer.
- **How often it is drawn.** The pointer is drawn 60 times a second, as often as the screen shows a picture. A thread of its own does that, and it never waits for the plugin. A picture of the plugin's window comes 25 times a second at most, and 50 times while the part moves. This picture has more than the screen shows: 64 pixels on the left and on the right, 48 above and below. When the part moves, Push Manager moves the picture that it has at once, and the pointer stays where it is. So nothing jumps when the next picture comes. After a very fast move an edge of the screen can be black for a moment.
- **Why a stick and not a touchpad.** The pads are 64 sensors with a strip between them, not one surface. Nobody knows where a finger is that goes from one pad to the next, so a touchpad of many pads stops and hops. On one pad the place is known well: up and down in 127 steps, sideways with 6 steps for a millimetre, and a new number every 6 to 13 ms. A stick needs no more than that: how far the finger is from where it landed. How far the pointer goes comes from Push Manager's own clock, 60 times a second, so it goes evenly, also when the pad says nothing new.
- **How the stick reads a finger.** The stick stands where the finger lands. Up and down the pad says the place (controller 74), sideways it says how far the finger went (pitch bend). Within 0.4 mm of the stick the pointer stands. From there the speed grows a little faster than the way: about 45 pixels a second at 1 mm, 110 at 1.5 mm, 190 at 2 mm, 380 at 3 mm, and 500 from 3.5 mm on. That is as far as a finger leans without sliding: a pad is sticky, and a finger that must slide for its speed starts late and goes in jerks. Knob 3 changes the 500 (from 200 to 1220), knob 4 how the speed grows. The numbers are in `Numbers` of `crates/push-midi/src/stick.rs`.
- **A finger that lands.** The stick reads a finger from its first word, but for two things, both recorded from the owner's hand. One: a finger that lands with a velocity of 40 or more can go up its pad at first, about 1 mm in 30 ms, as a tap does. The stick goes with it, 1.7 mm at most, in the first 60 ms. Two: pressure makes a finger flat, and a finger that gets flat rolls towards the hand, about 2.5 mm in 0.1 s. It does not roll at once: two recorded fingers lay still for 62 and 63 ms after their pressure came to 40. So when a finger rests, within 0.4 mm of the stick, and its pressure comes to 40, the stick waits 30 ms. A finger that is on its way towards the hand by then pulls, and the pointer goes: two recorded fingers were 0.6 mm away after 5 and 6 ms. A finger that still rests gets flat, and the stick goes with it towards the hand for 0.2 s, 3.4 mm at most. Sideways, and farther than that, is always a push and moves the pointer at once. The recordings of the stick are in `crates/push-midi/tests/pads/`. In `stick.txt` the owner lands with a velocity of 3 to 38 and no pressure for 60 ms, slides 8 to 17 mm and lifts the finger. When the stick waited after every landing, the pointer started 71 to 229 ms after such a landing. Now it starts after 31 to 96 ms. In `pulls.txt`, half an hour later, he points at small things: short pulls towards the hand, 1.6 to 5.9 mm. With the wait, the stick went with such a finger as with a roll: for eight of these pulls the pointer went 0 to 46 pixels. Now it goes 28 to 431 pixels. In `scroll.txt` he holds the wheel pad, lands on the stick with a velocity of 49 and pulls at once. When the stick still went with every finger that lands hard, the wheel began 264 ms after the landing. Now it begins after 123 ms.
- **Sideways the pad says nothing at first.** Push has a setting *In Tune Width*. It was at 13 mm when this was measured (`flat_zone_size` 64 and `in_tune_location` `Finger` in `PushPreferences.json`; the names of Push's own pictures say which number is how many millimetres, see [push3-assets.md](../../docs/push3-assets.md)). With it the pitch bend of a pad stays at 0 while the finger is near where it landed, so that a played note stays in tune. In 59 crossings of a pad the first other number came when the finger was about 6 mm away. Then the bend grows faster than the finger goes, 8 to 13 for a millimetre and not 6, until it is right again. So the stick sees nothing of a push sideways that is shorter than about 6 mm, half of that setting, and what it sees after that comes late and fast: in the owner's seven strokes the first number sideways came 97 to 327 ms after the landing, once after the finger had gone 9.8 mm down. With the setting at 10 mm (48) it came after 176 to 302 ms, in eight touches. Up and down there is no such zone. Nothing in Push Manager can change this: the pad says no more. For a small step sideways, turn knob 1. Not tested yet: the stick with *In Tune Width* at 0 mm.
- **The pointer does not trail the finger.** A finger needs time for its way, so the pointer would start late: on a recorded push its first pixel came 113 ms after the finger began to move. While the finger pushes on, the pointer is ahead by what it would go in 50 ms. Only on the way out, and never twice for the same speed: a hand that trembles cannot pump the pointer on. On the same recording the first pixel now comes after 54 ms.
- **The numbers before these.** The first build stood within 0.7 mm, grew with the square of the way (30 pixels a second at 1.5 mm, 550 at 4 mm, 1200 at 5.7 mm), and for 200 ms after a landing its stick followed the finger each way at the speed of a roll. A push in that time was as fast as a roll, so the pointer did not move at all. The owner's words for it: laggy, and too much acceleration.
- **A pad has no spring.** A real stick comes back to its middle when you let go. A finger that slid away on a pad does not. So here the stick comes to the finger: for each part of the way that the finger comes back, the stick comes three parts towards it. Let go a quarter of the way and the pointer stands at once, and where the finger is then is where the stick stands. You never look for the old place. A finger that stays far out and still keeps the pointer going.
- **A finger that snaps back.** After it let go, the finger can come back as far as it likes, a little or all the way, as a hand does that knows a stick with a spring. The stick comes with it, and the pointer stands. Only past the place where the stick stood before, the pointer goes the other way: so one move from the right to the left turns the pointer round, as far out there, as fast there. When the finger has rested for a third of a second, the old place is forgotten, and each way from there counts at once.
- **The buttons.** A pad holds its button while a finger presses it. Skin that only lies on a pad presses nothing: the pad says velocity 1 and no pressure then, and a button needs 12 of 127 of one of them. A pad that loses its finger for less than 40 ms keeps its button, so a drag is not dropped. A finger that slides onto a button from another pad presses nothing: off the stick, off another button, or off a pad that plays. Off the stick the pointer stands.
- **The wheel.** When the wheel pad comes or goes, the stick stands where the finger is. So the wheel does not turn by what the pointer was told, and the pointer does not run when the pad lets go. A short press of the pad is the middle button also when the hand shakes a millimetre. With the stick pushed 2 mm or more, or with the wheel turned, it is none.
- **What the stick cannot do.** A finger needs room on the pad: about 3.5 mm to a side for the full speed. A finger that lands near an edge has little room on that side: land in the middle. While the wheel pad is held the pointer stands, and only up and down turn the wheel. Sideways it sees a finger only after about 5 mm (see above). It needs the pads in MPE mode. In the other two modes a pad says nothing about where the finger is: the three buttons work, the stick does not steer, and knobs 1 and 2 move the pointer.
- **A mouse on the USB port.** Plug a mouse into the USB port of the Push. While a plugin's window shows, the pointer follows the mouse, and its left, right and middle buttons and its wheel work as on a computer. The pads, the knobs and the buttons below the screen work at the same time. A button of the mouse and a pad are the same button: it is down while one of them holds it. The mouse needs no pads, so it also works before Live was restarted for the new hook. A hand on the mouse counts as a touch: the layout stays open. Outside of a plugin's window the mouse does nothing.
- **The speed of the mouse.** There is no acceleration: one count of the mouse is a fixed part of a pixel of the screen. Knob 5 chooses it: 16, 22, 32, 45, 64, 90, 128, 180 or 256 hundredths of a pixel. A new layout has 64. With that, a mouse that counts 1600 times on an inch crosses the 960 pixels of the screen in about an inch. Nobody can ask a mouse how often it counts, so the steps are wide. What is less than a pixel is kept for the next move.
- **How the mouse is read.** Push Manager reads the mouse from the kernel (`/dev/input/event*`, `crates/push-midi/src/mouse.rs`), and holds it alone (`EVIOCGRAB`), for as long as Push Manager runs, also while no window shows. The reason: the Push has an X server that takes every mouse, and on its screen is Live's own window, which nobody sees. Without the hold, each click would go there too. A mouse that cannot be held is not read, and the log says `mouse: ... cannot be held`. The pointer in the plugin's window goes the same way as with the stick: the layout tells the window program where the pointer is. So all rules for clicks stay as they are.
- **Which device is a mouse.** The list is `/proc/bus/input/devices`. A mouse has a way sideways, a way up and down, and a left button. A keyboard is left alone, and so is a device that has a ball or a pad and also the keys of a keyboard: what you type on the USB port reaches Live through X, with Live's own shortcuts, and that stays. The keyboard parts that a mouse can have are left alone too: the mouse of the first test (2026-12-30) showed as four devices, and only one of them is held. Its list is a test file (`crates/push-midi/tests/input/devices.txt`). With two mice, both are held, and the first one is read. A mouse that is plugged in later is found within a second. The screen says "Mouse connected" and "Mouse disconnected" while a window shows.
- **What the mouse cannot do.** Its side buttons and a wheel sideways do nothing. Nothing is read in the first 30 seconds after power on, as for MIDI (see "USB-A port safety"), and not in the quiet start before a system update. While Push Manager does not run (an update, a restart of it), X has the mouse for that moment: do not click then. When the kernel has lost words of the mouse, all its buttons go up, so that none stays down.
- **The stick needs a new hook.** Live keeps 60 pads while we keep 4 (a pad region, see the README of push-display). Push Manager looks for the text `push_hook can: pad region` in the `push_hook.so` that the running Push app has loaded (`screen/window/hook.rs`). If it is not there, all pads stay with Live, only the knobs move the pointer, and the screen says: restart Live once.
- **The touchpad of before.** Until 2026-12-30 the 16 pads at the bottom right were a touchpad. Its code and its tests are still in `crates/push-midi/src/touchpad.rs`, with two real recordings in `crates/push-midi/tests/pads/`. Nothing uses it now.
- **Which plugin and which device:** as for the tab PRESETS. A rack with more than one plugin: the screen asks you to select one. Two devices of the same plugin that sound the same: the screen asks you to turn a knob of the one you mean. It never guesses.
- **Where you were:** the pointer, the part and the zoom of each plugin are kept in `window-places.json` in Push Manager's folder, for 200 plugins. Then the oldest goes.
- **It closes by itself** when another device is selected, when Home, an app or the Shadow UI takes the screen, when an older hack takes or gives back the screen or the buttons (`/api/display/mode`, `/api/midi/filter`), when Live or the Push app restarts, and after 15 minutes without a touch. Playing the pads counts as a touch. While it shows, no other hack can draw over it (`/api/display/frame` and `image` answer 409).
- **At rest:** when the layout closes, the plugin's window stays open in Live for 30 seconds. So the next press of Device View shows it at once. Then it closes. The tab PRESETS closes it earlier, when it needs the same device.
- **It needs the hook in the Push app.** If a start left the hook out (safe start), the layout does not open: nothing of it would show, and Live would get each press too.
- **One window at a time.** While a web page shows a plugin's window, the layout says so and shows none. While the Push shows a plugin's window, a web page gets none and says: "The Push shows a plugin's window now. Press Device View on the Push first." A window at rest on the Push closes first, and the page waits for that, 3 seconds at most. A window on the Push is never put away while its program still runs: the next window comes when that program has ended.
- **Menus and questions of the plugin.** A menu, a list or a question of a plugin is a window of its own on Live's screen. The picture shows them and the pointer reaches them, also where they hang out of the plugin's window: a long list of presets can be twice as high as the window. What is beside them is Live's own window: it is black here, and no click goes there. If a window of the plugin comes up where the screen does not show it, the picture and the pointer go there once, and the screen says "The plugin has opened another window." Windows puts a question into the middle of its screen, far from the plugin's window.
- **Above or below the plugin's window.** Live's screen on the Push has a window manager (xfwm4, read on a Push with AbletonOS 4.2 on 2026-12-30). A window that takes no window manager lies above the plugin's window: a menu of Windows itself. A window that the window manager has is kept below the plugin's window, and nobody can raise it: a question, and the menus of many plugins (those made with JUCE). Behind the plugin's window it would not show and would get no click. So the window program opens our window where such a window is behind it (X Shape: a hole in the window of the link, which is ours), and makes it whole again when that window goes. The shadow beside a menu is a window too, less than 16 pixels thin: no hole for it. A window below ours counts as the plugin's when it came up after the plugin's window, or when it is of the plugin's own process: Wine writes the process on each window. Live's own window showed before, so it never counts, and the process of Live is known for sure: it is the other end of the link's socket. If Live puts a window of its own over such a window of the plugin, that one is not shown and gets no click, but the plugin's window still does not close under it. Tried in Docker with xfwm4 and a real plugin (2026-12-30): without the hole, the first three entries of its menu were behind its window. The window in a web page does not do this yet: there such a part of a menu stays hidden.
- **How far the pointer goes.** Live's screen has no monitor. While you use the window, the window program switches on an output that nothing is plugged into, so that pictures come 30 times a second (as for the window in a web page, `window/src/pace.rs`). X keeps the mouse inside of that output. So the output is made as large as all that the pointer must reach: the plugin's window, a menu that hangs out of it, a question in the middle of Live's screen. When a window of the plugin comes up outside of it, the output goes off at once and comes back larger half a second later. Until then pictures come once a second. Before each click the program asks X where the mouse really is, and does not click when it is not where the pointer shows. Docker has no such output, so this part was not tried yet: it needs a look on a Push.
- **Leaving with a menu open.** When the layout closes, the window program lets go of the mouse button, puts the pointer into the window's corner and sends the key Escape, four times at most. That closes a menu, and it answers a question as Cancel does. Only then does the program tell Push Manager that something stays, a second and a half after the layout closed. If something still lies over the plugin's window, the window stays open in Live and the program looks again every 2 seconds. Before the window closes, the program looks twice, a quarter of a second apart: a question that was on its way is there by then. The next press of Device View shows it again, with the line "Close the plugin's menu first.", and no other plugin's window opens until it is answered: the screen names the plugin that waits.
- **Why it waits.** A window is never closed under an open menu or question. Tried with our bridge (2026-12-30): a Windows plugin does not answer the call that closes its window while its menu is open, the bridge ends a plugin that hangs for 60 seconds, and then this plugin is silent until Live starts again. Live itself goes on playing. With the wait, a window with an open menu closed in less than a second.
- **Not possible here:** typing text (use the web page for a serial number), a Windows plugin whose window is a web page, and an app's own device.
- **Limits.** Knobs 6 to 8 do nothing while the window shows. A plugin for Linux lives in Live's process: a question that it had on the screen before its window opened here is not known as its own. If two windows of the plugin come up away from its window at the same time, the screen goes to the upper one only. A question of the plugin that a window of Live covers cannot be answered on the Push. With two devices of one plugin, a window that waits for an answer comes first, whichever of the two is selected. Push Manager ends the window program by force only when Live or the device is gone, or when the program itself is lost: no window after 40 seconds, no sign of life for 60 seconds, or more than 96 MB of memory. If a menu is open at that moment, the plugin can hang as described above. If Push Manager itself ends, the window program closes its window in the same careful way. If Push Manager is killed at a moment when it holds the window program back (a plugin that draws all the time gets a share of a processor), the program stays stopped, and that plugin's window opens again only after a restart of Live.
- **An add-on can show the window in place of this layout.** A hack with `"plugin_view": true` under `surface` in its `hack.json`, and with its session open, gets the screen at the second press of Device View. Then this layout does not open. Such a hack has no card in Home. With more than one, the first one by id gets the screen. It keeps the screen while that plugin is selected, and the view buttons, Help and Shift + Help do what they do for an app in the device view (table in "The device view"). An old hack that takes the screen or the buttons by itself ends it first, as it ends this layout. The add-on asks for the window with `POST /api/window/open`, `tell` and `rest` (`daemon/src/screen/window/host.rs`). It never names a plugin: Push Manager takes the one that is selected in Live. `tell` says where the picture is: a file of Push Manager's own process under `/proc`, with its device and inode, which the add-on opens only to read. When the add-on loses the screen, Push Manager says `rest` for it. For the pads, the add-on asks for a part of them in its session (`&pads=1&region=6,0,2,2`). It gets them under the same rule as this layout: only when the hook that the running Push3 has loaded knows regions. Else Live plays all pads, and the `focus` event says `"region": false`. The crate `push-app` has all of it (`push_app::window`).
- The routes are `/inside/window/open`, `tell` and `rest`. Only the screen can ask them. The picture is a file in memory (`/dev/shm`), written by the window program and read by the screen (`crates/push-draw/src/strip.rs`). Two threads serve an open layout (`daemon/src/screen/window.rs`): one draws, one asks these routes.
- When a layout ends, the log (`/data/push-hack/logs/push-manager.log`) gets two lines. `window: closed, stick speed 5 acceleration 3, mouse speed 5` says how knobs 3, 4 and 5 stood. `window: drew 412 pictures in 3120 rounds, 2 woke late, 0 took long, the longest 9 ms` says how the drawing thread kept its time: a round is 16 ms, it woke late when it started more than 4 ms after its time, and it took long when its work needed more than one round. Push Manager runs behind Live and the plugins on purpose, so many late rounds mean that the processor was busy, and the pointer jerked.

### Shadow UI tabs from other hacks

A hack can own a Shadow UI tab without any code of its own in push-manager.
It declares `shadow_ui` in its `hack.json`:

```jsonc
{
  "id": "automation",
  "shadow_ui": { "label": "AUTO", "path": "/api/shadow" }
}
```

push-manager then treats `http://127.0.0.1:<port><path>` as the tab. It is a
dumb terminal: the hack owns every piece of state (cursor, sub-views, what a
button does), push-manager owns the pixels.

**GET** that path, roughly every 300ms while the tab is on screen. Answer
with JSON — every field optional:

```jsonc
{
  "title":   "LFO 1",                    // breadcrumb line
  "status":  "",                         // overrides title when set (errors, progress)
  "rows":    ["rate  1/4", "depth  64"], // the list body
  "cursor":  0,                          // which row is highlighted
  "buttons": ["Start", "Stop"],          // up to 8 under-screen labels, "" = unused
  "hint":    "jog to move"               // right-hand nav hint
}
```

**POST** to the same path on every press, with the raw control:

```json
{"cc": 20, "value": 127}
```

CC numbers are the standard Push 3 map (`docs/push3-button-map.md`, also in
`push_midi::buttons`) — under-screen buttons are CC 20–27, the jog wheel is CC 14
with value 127 = clockwise / 1 = counter-clockwise. push-manager re-polls
immediately after a POST, so a press shows its result on the next frame.

Notes:

- **Everything in `rows`, `title`, `hint` and `buttons` must be ASCII.** The
  on-device font has no glyph past it — an em-dash or an accent draws as an
  empty box. See the "Drawing text" rule in `CLAUDE.md`.
- push-manager scrolls the list to keep your `cursor` visible. You do not get
  told the window size; move the cursor and the window follows.
- A soft-button with a non-empty label is lit; an empty one is dark.
- If the hack does not answer, the tab shows "add-on not responding" rather
  than disappearing.
- This is deliberately **not** a pixel protocol. A PNG per frame would cost an
  encode plus a decode 30 times a second on a device whose whole point is not
  stealing CPU from Live.
- A `shadow_ui` tab does not touch the display shm, so it is not a
  "display-owning hack" — no push-display dependency. It does need
  push-manager running, since push-manager is what draws it.

### Root cards
- Regular roots use `Sidebar_Folder.png`
- USB drives (removable roots) use `Sidebar_Computer.png`
- USB drive cards show an ⏏ eject button that calls `POST /api/unmount` — card disappears immediately on success
- After ejecting, physically unplug and replug the drive; it auto-mounts and reappears as a new root card

### Files & folders
- **Icons** from Push's own assets (`/api/assets/Browser/`):
  - Generic folders → `Sidebar_Folder.png`
  - Folders with "project" in name → `Sidebar_CurrentProject.png`
  - `.als` files → `Set.png`
  - `.asd` files → `DefaultSet.png`
  - Audio files (`.wav`, `.aif`, `.flac`, etc.) → `Audio.png`
- **Folder zip download** — tap ⤓ to download entire folder as `.zip` (streamed, no temp file). Links to folders, broken links and links that lead out are left out. If the ZIP cannot be finished, the browser says that the download failed
- **File download** — tap ↓ or the filename
- **Delete** — × button; folders show "delete all contents" warning, uses `?recursive=true`
- **Rename** — ✎ button; bottom sheet with text input, Enter confirms, Esc cancels
- **Copy** — ⧉ button on folders and files; clipboard-style UX:
  1. Tap ⧉ → item copied to in-memory clipboard, sticky paste bar appears at bottom
  2. Navigate to destination directory
  3. Tap "Paste here" in paste bar → `POST /api/copy` with `{src, dst}`
  4. Tap ✕ in paste bar to cancel
  - If the copy fails, nothing of it is left
  - Destination path = current directory + source item name; fails if destination already exists

### Upload
- Single "Upload ↑" button → dropdown: "Files" or "Folder"
- **Files:** standard multi-file picker
- **Folder:** `webkitdirectory` input; preserves full directory structure via `webkitRelativePath` → Push Manager creates the folders on the way
- Each upload is written directly to the disk where it will be. Its size is limited by `max_upload_size_mb` in `hack.json`
- If the browser leaves in the middle, or the disk is full, nothing is saved
- FileList captured as `Array.from()` before input is cleared (prevents live-collection invalidation bug)

### Sort
Sort bar above file list: **Name** / **Date** / **Size** / **Type**

| Sort | Direction | Behaviour |
|------|-----------|-----------|
| Name | A→Z / Z→A | Dirs first, then files, alphabetical |
| Date | Newest / Oldest | Flat list (dirs + files mixed), by `mod_time` |
| Size | Small / Large | Flat list, by byte count |
| Type | A→Z / Z→A | Dirs first, then files grouped by extension |

Click active button to toggle direction. "Date" defaults to newest-first.

> **Note:** Only modification time (`mod_time`) is shown. For audio files recorded on Push this equals the recording timestamp; for project files it equals last-save time.

### Browser tab
Preset browser backed by the filesystem index (`daemon/src/presets.rs`), no Live access for browsing.
- **Search** — debounced text box; matches preset name OR any tag.
- **Filters** — category, device, source (Core Library / pack / User Library), and a ★ Favourites toggle. Facet values come from `GET /api/presets/facets`. The category dropdown also offers each category's racks as a dedicated pick (**Instrument Racks**, **Audio Effect Racks**, **MIDI Effect Racks** — value `<cat>|rack`, sent as `filter=<cat>&rack=rack`); Drum Racks live under **Drums**.
- **Tags** — free-form; click `+ tag` on a row to add, `✕` on a chip to remove (`POST /api/presets/meta`). Click a tag chip in the filter row to filter by it.
- **Favourites** — ★ toggles per preset; persisted to `<hackdir>/preset_meta.json` and shared with the on-device Shadow UI Favourites filter.
- **Load** — `POST /api/live/load {name,category}` → PushHack instantiates it onto Live's selected track (the reply says if Live loaded it; a failure shows as an error).
- **Plugins** — a list above the preset rows. Each scanned VST3 plugin has **Load** (default patch) and, if it has indexed `.vstpreset` files, a preset menu with **Load preset**. Data comes from `GET /api/live/plugins`. See `docs/vst3-on-push3.md`.

  **Folders.** Without search text the list shows the plugins in folders. Click a folder to open it. Click a part of the path above the list to go back. Each plugin has **Folder...** (type a path such as `Airwindows/Reverb`) and, inside a folder, **Remove**. Search text shows a flat list over all plugins. See "Plugin folders" below.
- Rows capped at 300 (`BR_CAP`) with a "showing N of M" count.

### Stats page (System)
Auto-refreshes every 3 seconds. Shows:
- CPU % (250ms sample from `/proc/stat`)
- Memory used/total (from `/proc/meminfo`)
- Storage used/total (of the first allowed root)
- Network IPs (IPv4, without loopback)
- Hotspot password (from `PushPreferences.json`) — shown inline next to Network row in monospace
- Uptime (from `/proc/uptime`)
- A card for the update of this software: installed and latest version, last check, Check now, Update now, the two switches, and how the last update ended. See "Updates" below.

- A **Support report** card. See the next section.

### Support report

One ZIP file that a user sends us with a question. **Make a report** on the System page, or `REPORT` on the Push.

| File in the ZIP | What |
|---|---|
| `report.txt` | Versions, AbletonOS, kernel, memory, free space, if the hook is in the Push app, the files of the start check, the services, the last work of the installer app, and the last 80 lines of each log |
| `add-ons.txt` | Each folder in `/data/push-hack/hacks/`, its version, if it has a service (then it starts with the Push), and if it runs now |
| `logs/*.log` | The last 256 KB of `push-manager.log`, `push-catalog.log`, `push-display.log`, `push-hook.log` and `update.log` |

Each line goes through one filter first (`clean` in `daemon/src/setup/report.rs`, the same as for the report of the installer app). A line with a word such as `password`, `ssid`, `serial` or `token` goes. A path outside our own folders is cut. A line with the name of a Set, a sample or a plugin file is cut to 20 letters. Text in quotes becomes `<text>`. Logs of add-ons from the Catalog stay out: we do not know what they write.

The report is kept in memory, never on the disk, one at a time. After one hour it is gone. A new report replaces the old one. Its name is 12 random hex letters, so nobody can guess its address. `GET /api/report` answers only to pages of the same host, as `/api/stats` does.

The QR code holds a short address in big letters, `HTTP://<ADDRESS>:7701/R/<ID>`. A QR code writes big letters, digits and `:/.` in fewer bits, so the code has 25 squares a row and each square is 4 pixels on the Push. The page takes the address that your browser came to, so a phone beside the computer reaches the same one. Over IPv6 and on the Push itself it is the first IPv4 address of the Push.

> **Battery not shown:** The reading comes from the Live Port after the boot wait (about 30 s after a cold boot). If it stays hidden, push-manager has no MIDI connection: see the MIDI status in the logs.

### PushHack Remote Script card

The System page also has a **PushHack Remote Script** card: if the script is in the User Library and the version, if Live runs it, and a hint when Live must be restarted or the script selected in a control-surface slot. If an old `PushHackBrowser` or `PushHackArrangement` is still there, the card lists it with a **Remove** button. Nothing removes an old script by itself: a hack that was not updated yet may still need it. Code: `daemon/src/script/`.

### Updates

Push Manager can tell you that a newer release exists, and can install it after you confirm.

**Check**

- The address of the release list is `UPDATE_URL` in `brand.env`, stamped in at the build. If it is empty, Push Manager makes no request and offers nothing. `/api/update/check` and `/api/update/apply` answer 409. The System page and the System tab on the Push say "This build has no update address". On the page this stands in place of **Check now** and the two switches.
- With an address, Push Manager asks there for the list of releases, once a day. It asks once more if you change the switch for alpha and beta releases and the newest release is then another one. The first check comes 1 to 11 minutes after the start. It never calls ableton.com.
- GitHub sends an ETag with the list. An unchanged list then costs nothing against the limit of GitHub.
- If the newest release is newer than yours, Push Manager also gets its `manifest.json` and the signatures. It offers the release only if one of our keys signed it, if it is not older than the newest signed release this Push has seen, and if it can be installed from the Push. Otherwise the System page and the System tab on the Push say why. No bar shows then, with one exception: a release that needs `install.sh`, see "Layout number" below.
- A failed check (no internet, rate limit) is quiet. The next try comes after 1 hour, then 2, 4, 8 and 16 hours, and then every 24 hours.
- Alpha, beta and rc releases count by default. The order follows semver: `0.1.9-alpha` is older than `0.1.10-alpha`, and `0.1.15-alpha` is older than `0.1.15`.
- A `dev` build (a plain `go build`) never offers an update.

**Where you see it**

- The web page shows a yellow bar at the bottom. **Dismiss** hides it for that version. A newer release shows it again.
- The System page has a card with the installed and latest version, **Check now**, **Update now**, and two switches. One switch turns the automatic check on or off. With the check off, Push Manager makes no request. The other switch includes or excludes alpha and beta releases.
- The Shadow UI shows a yellow bar over the last 14 px of the content area. The 8th button under the screen shows UPDATE, and its light is yellow. The bar shows only while the Shadow UI is open, not under Home or an app. A Dismiss on the web page hides it here too.
- UPDATE opens a question. Button 7 is OK. Button 8 is CANCEL. The button that opened the question also cancels it, so a double tap does not install. Other buttons do nothing while the question is open. It closes by itself after 15 seconds.

**Install**

Start the install with **Update now**, the bar's **Update**, or UPDATE then OK on the Push. Only the newest known release can be installed. A client cannot give an address.

1. Push Manager downloads `manifest.json` and its signatures again, and checks them again, see "Signature" below. Then it downloads the tarball. It accepts only addresses that start with `https://github.com/`. The signature decides, not the address, so our repo can get another name.
2. It compares the size and the SHA-256 of the tarball, and of each file in it, with the manifest. It refuses any file that the manifest does not list, an empty file, and a manifest with a file that this version does not know.
3. It runs each new binary with `-version`. The binary must print the target version. It checks the two scripts of the start check (`start-guard`, `guard-watch`) with `sh -n`. If one is broken, the update stops here and nothing is changed.
4. It replaces the files that differ. It keeps each old file as `<file>.prev`, as a hard link, so a file never goes missing. It writes each step to `pending.json` before it does the step.
   It also replaces the whole folder `remote-script/PushHack` (the PushHack Remote Script) in Live's User Library, in one step, so a file that a release drops does not stay behind. The old folder goes to `/data/push-hack/update/remote-script.prev`, not into the User Library, because Live lists every folder in `Remote Scripts`. If the folder is already the same, or the User Library is not on the Push, the step does nothing.
5. It starts a detached helper. The helper is the old push-manager (`push-manager.prev -finish-update`), in its own session.
6. The helper restarts push-catalog and then push-manager. For each one it stops the service, waits until the process is gone, and starts it.
7. The helper waits for the new push-manager to answer `/api/status` with the target `hack_version`. It must still answer 5 seconds later.
8. If a service dies right after it starts, the update fails within 2 seconds. On any failure the helper puts the `.prev` files back, removes the files that were not there before, restarts the services, and records the failure. The log is `/data/push-hack/logs/update.log`.

**Signature**

- We sign `manifest.json` with [minisign](https://jedisct1.github.io/minisign/). It has the SHA-256 of the tarball and of every file. The signature is in the release as `manifest.json.<number of the key>.minisig`. A release can have several. One good signature is enough.
- The public keys are in `keys/` in the repo and are built into the program. There are none yet, so this build refuses every update. No setting changes that.
- The signature is checked before anything in the manifest is read. Only Ed25519 keys and the hashed format count. The signed comment is checked too.
- No good signature: "This update is not signed by us, so it was not installed. Nothing was changed."
- The version in the signed manifest must be the one in the list of releases. So an old release cannot come back under a new number.
- Push Manager remembers the newest signed version it has seen (`highest` in `release-state.json`). It refuses an older one: "This update is older than one this Push has seen. Nothing was changed." If you looked at alpha and beta releases before, that can be a stable release with a lower number. `install.sh` can always install any version.
- The reason for a refusal is saved with the version of Push Manager that found it. After Push Manager was replaced, it looks at the release again.
- If `highest` is missing or damaged, only the installed version counts. The signature is checked all the same.

**Layout number**

- An update cannot write to `/etc`. So each release says which layout of our files in `/etc` it needs: `layout` in the signed `manifest.json`, from `releasemeta.json`.
- `install.sh` and `install.sh --repair` write the number into our three service scripts, as the last line: `# push-hack-layout: 1`. An AbletonOS update removes the scripts, and the number with them.
- Push Manager takes the lowest number of `/etc/init.d/push-hack-push-manager`, `-push-catalog` and `-push-display`. A script that is missing, has no such line, has two, or has a damaged one counts as 0. So an update needs all three parts. If you removed one on purpose, for example with `uninstall.sh --hack push-display`, every update needs `install.sh`.
- If this number is smaller than the one in the manifest, the bar says "This version needs the installer on a computer". It has no button to install. The archive is not downloaded. Push Manager reads the scripts again every 2 seconds while it shows this, and once more at the install. So after `install.sh --repair` of the new version the normal bar comes by itself.
- A release without a number is refused, and no bar shows.

**What the update changes**

- Only these files under `/data/push-hack/hacks/`, and the one folder `Remote Scripts/PushHack` in Live's User Library:
  - `push-manager/push-manager` and `push-catalog/push-catalog`
  - `push-display/push_hook.so`
  - the start check: `push-display/known-os` (mode 0644), `push-display/guard-watch` and `push-display/start-guard` (mode 0755). An older release without them still installs. A release with only some of them is refused. If the Push does not have them yet, the update makes them.
- It never touches `push-display/guard/`, the state of the start check. See [Safe start](#safe-start).
- The order is fixed: the PushHack folder, `push-catalog`, `push_hook.so`, `known-os`, `guard-watch`, `start-guard`, `push-manager`. The way back is the other way round. The Push app can start in the middle of an update, so each file goes in after the files that it reads: a new `start-guard` never runs an old `guard-watch`, and a new `known-os` never stands beside an old hook. An old `start-guard` can run a new `guard-watch`, so a new `guard-watch` must work with the `start-guard` of the release before.
- A `guard-watch` that runs keeps its old file until it ends. The new start check works from the next start of the Push app.
- Live reads a Remote Script only when it starts. After an update that changes `PushHack`, restart Live to load the new one. Push Manager never restarts Live.
- It never changes `/etc`, `hack.json`, a hack from the catalog, or Push3. If the folder of one of the three parts is missing but its service script is there, the update skips that part. Without the script it needs `install.sh`, see "Layout number".
- If the `shm_protocol` of the release differs from the hook that Push3 has loaded, the update refuses until Push restarts.
- A new `push_hook.so` loads at the next restart of Push3. The updater never restarts Push3.

**What you see**

- The screen goes dark for a few seconds. Live and the audio keep running. Apps that hold the Push surface go back to Live.
- The bar and the System card show how the update ended: "... updated to ..." or "failed and was rolled back: ...". The message stays on the web page until you press OK.
- If the power fails during an update, the next start of push-manager settles it with `pending.json`. `push-manager` is replaced last. So if the new version runs, all files are in place. If the old version runs, it puts all old files back and removes the files that were not there before. It records the result, and removes the half-copied files and `staging/`. This also holds if the power fails while the old files go back.
- If any other version runs, somebody installed this software from a computer since. Push Manager then drops the record and changes no file. `install.sh` (also with `--hack` or `--repair`) and `push-display/deploy.sh` remove the record too.
- If an old file cannot be put back, the message says so. `pending.json` stays, and the next start of push-manager tries again.
- A `pending.json` that cannot be read is renamed to `pending.json.bad`, and nothing else changes.

**Files** in `/data/push-hack/update/`: `settings.json` (the switches), `release-state.json` (last check, ETag, known releases, newest signed version seen), `pending.json` (only while an update runs), `last_result.json` (until you press OK), and `staging/` (only while an update runs). A `state.json` there is from an older version or from the original project. Push Manager does not read or change it.

**Bench test without GitHub.** This needs a bench build: a version that ends in `-bench`, with its own address and key built in. Both the installed build and the release must be bench builds, because each kind refuses the other.

```bash
K=hacks/push-manager/daemon/src/update/tests/sign/test-only-release
export PUSH_HACK_UPDATE_URL=http://127.0.0.1:8099/releases.json
export PUSH_HACK_RELEASE_KEYS="$(sed -n 2p $K.pub)"
PUSH_HACK_VERSION=0.2.2-bench make -C hacks/push-manager
```

1. Install that build on the Push: `./scripts/install.sh --hack push-manager --bench`. Without `--bench` the script stops. `push-manager -release-keys` on the Push prints `B633F52318D5418D`.
2. Make a release with a higher version, for example `PUSH_HACK_VERSION=0.2.3-bench scripts/package-release.sh`. The Push must have the layout number of this release, so install all three parts from the same repo first.
3. Sign it: `minisign -S -W -s $K.key -m dist/manifest.json -x dist/manifest.json.B633F52318D5418D.minisig`.
4. Serve the files and a GitHub-style release list at the address. The files must be on the same host as the list.
5. Afterwards remove all bench builds. `build/` has copies too, and git does not show them:

   ```bash
   unset PUSH_HACK_UPDATE_URL PUSH_HACK_RELEASE_KEYS
   git checkout hacks/push-manager/push-manager hacks/push-catalog/push-catalog
   rm -rf hacks/push-manager/build hacks/push-catalog/build dist
   ```

   Then run `./scripts/install.sh` to put the normal programs on the Push again. **Never commit or publish a bench build:** everybody has the private half of its key.

Without `-bench` at the end of the version, `make` refuses the two variables, and the program would not read them. A bench build keeps its state in `release-state-bench.json`. A `url` in `settings.json`, which older versions used for this, is ignored: the user `ableton` can write that file.

**Name and addresses:** `daemon/src/brand.rs`, set by the Makefile from `brand.env`. `push-manager -product` prints the name. The keys come from `keys/`.

**Code:** `daemon/src/update/` (checker, settings, routes, install, helper) and `daemon/src/screen/list/update.rs` (the bar on the Push).

### Display page
Accessed via "Display" button in header. Tab-based layout:

**Mirror tab:**
- The screen of the Push, live, in every mode and with Live's own UI. It draws the PNGs of `GET /api/display/mirror/frame` into a canvas, one after the other, as the page `/api/display/mirror` does.
- It asks only while the tab is on the screen: another tab of the page, another view or a hidden browser tab stops it, and the request that waits is cancelled.
- When the route refuses (no mirror file of the hook, or the screen is off for a system update), the reason stands in place of the picture, and it asks again after 2 seconds.
- **Save as PNG** saves the picture that is shown. **Open in its own tab** opens `/api/display/mirror`.

**Control tab:**
- Status indicator (dot): green = hook connected, red = disconnected
- Mode pills: **Off** (passthrough), **Debug** (orange bar overlay), **Image** (static upload), **Video** (stream video from browser in real time)
- Live preview canvas (960×160, CSS aspect-ratio 6:1)
- Image upload section (drag-drop or tap; only visible in Image mode): upload any PNG/JPEG, scaled to 960×160. Caller must set mode=2 explicitly before uploading — the endpoint no longer auto-sets mode.
- When entering Image, Video, or Draw mode (mode=2): server always clears framebuf to black first — no stale pixels from a previous session.
- Display mode is reset to 0 (passthrough) by push-manager on every shm connect/reconnect — prevents stale mode=2 surviving push-manager restarts.
- **📷 Screenshot** button (in the Preview label row): `GET /api/display/screenshot` → inline PNG preview + **↓ Download PNG** button. Captures whatever push-manager currently owns on the display (Shadow UI, OSD, uploaded image). If the display isn't in takeover (`X-Display-Mode` ≠ 2), a toast warns the frame may be stale — the native Ableton UI can't be captured this way.

**Video mode:**
- UI-only mode: sets shm mode=2 (same as Image), but shows video controls instead of an upload drop zone
- Browser reads a local video file (MP4, WebM, MOV); file never touches Push
- Each video frame is drawn to an off-DOM canvas via `createImageBitmap()` (forces GPU texture flush), then POSTed as JPEG to `/api/display/image` at ~15fps
- `requestVideoFrameCallback` used when available (Chrome 83+), falls back to `requestAnimationFrame`
- GIF animation is not supported — browser canvas `drawImage` does not reliably capture animated GIF frames across browsers
- `visibilitychange` and `pagehide` events stop streaming when the tab is hidden or closed

**Draw tab:**
- Draw directly in the browser; strokes stream to Push display in real-time (~10fps)
- Tools: 6 color swatches (orange, white, green, blue, yellow, pink), 3 brush sizes, eraser, clear
- Streaming: dirty canvas → JPEG @ 0.7 quality → `POST /api/display/image` every 100ms
- `● LIVE` status indicator turns orange while streaming
- Canvas is 960×160 internally (CSS-scaled to fill width); touch events supported for mobile/tablet drawing
- Auto-activates takeover mode (mode=2) on first stroke; caller sets mode explicitly before streaming

### Theme
Dark theme matching Push's own UI aesthetic. White PNG icons from Push's assets work natively. `Tips-Intro.png` used as decorative hero background on home screen. `logo_high_resolution.png` in sticky header (falls back to text if Push not connected).

### MIDI Monitor tab
Accessed via "MIDI" button in header. Subscribes to the ALSA sequencer as a second sink alongside the Push3 app — all MIDI events are delivered to both subscribers simultaneously (non-exclusive).

- **Live stream** via SSE (`/api/midi/stream`); EventSource opened on tab enter, closed on tab leave
- **Event log**: timestamp (ms) · direction badge (IN=green) · hex bytes · decoded string
- **Counters**: IN / OUT total
- **Filters** (checked = hidden): Active Sensing (default hidden), SysEx (default hidden), CC (default shown), Note (default shown), Chan Pressure (default hidden) — client-side display filters, no API call
- **Input port dropdown** (`GET /api/midi/ports` → `POST /api/midi/subscribe`): selects the ALSA source (web UI only — not selectable on-device, see below).
- **Clear** button — client-side only, does not reset ring buffer
- **Ring buffer**: 256 slots — last 256 events always available at `/api/midi/events`
- **Decodes**: Note On/Off, CC, Poly Pressure, Program Change, Channel Pressure, Pitch Bend, SysEx, Active Sensing

**Intercept toggle** (orange tinted, in MIDI tab header area): calls `POST /api/midi/filter`. Writes to the `midiflt` shm file. When enabled, the `snd_seq_event_input` hook inside Push3's process neutralizes incoming MIDI events before RtMidi processes them — Live sees no pad/button/encoder input. Events still appear in the MIDI monitor because our ALSA seq subscription is independent. Event neutralization: the `type` byte is overwritten with `0` (`SND_SEQ_EVENT_NONE`) rather than dropped — this avoids blocking or timing disruption to Push3's MIDI loop. SysEx (`0x82`) and Active Sensing (`0x28`) always pass through unchanged.

`midiflt` shm file: `/data/push-hack/hacks/push-display/midiflt`, 16 bytes:
```
offset 0: uint32 magic  (0x4D464C54 "MFLT")
offset 4: uint8  enabled (0=passthrough, 1=intercept active)
offset 5: uint8[11] reserved
```

**On-device MIDI monitor (Shadow UI).** The Shadow UI MIDI panel (shown when intercept is ON) has two views. The main view has the Intercept/Forward toggles plus a **MONITOR** soft-button (Bot3). MONITOR opens a full-screen live event log read from the same 256-slot ring buffer. In the sub-view the under-screen soft-buttons toggle the same filter categories as the web UI (SENS / SYSEX / CC / NOTE on buttons 1-4, CHPRES on button 5 — LED green = shown, red = hidden). Re-press the MIDI tab to return to the main view. The input port is **not** selectable on-device: subscribing away from the Push port would sever the Shadow UI's own MIDI feed, so port selection is web-UI-only.

**Port selector** (dropdown in MIDI tab status bar): populated by `GET /api/midi/ports`. Selecting a port calls `POST /api/midi/subscribe` which closes the current seq fd and triggers a reconnect to the chosen port. Useful when external MIDI devices are connected to the USB-A port at boot — ALSA client numbering shifts and the Push built-in port may be at a different client number. Use the selector to re-target it without restarting.

Known ALSA client numbers (may shift with connected devices at boot):
- `16:0` — Push 3 built-in grid/pads/buttons/encoders (default)
- `20:0` — Push 3 User Port
- `128:0` — USB-A MIDI keyboard / device (if connected)
- `129:0` / `130:0` — MIDI I/O ports on the back panel

**Implementation** (`crates/push-midi`, `daemon/src/screen/midi.rs`): subscribes to ALSA sequencer directly via raw ioctls:
1. `open("/dev/snd/seq")`
2. `CLIENT_ID` ioctl → own client ID
3. `CREATE_PORT` ioctl — must set `portInfo[addr.client] = ownClientID` or kernel returns `EPERM`
4. `SUBSCRIBE_PORT` ioctl — sender = target `client:port`, dest = own port
5. A loop that waits in the kernel decodes 28-byte `snd_seq_event` structs; SysEx events are variable-length (flag bit `0x04`)

No processor time between events.

**Boot-settle defer (USB-A safety).** All `/dev/snd` access in push-manager waits (`wait_settled` in `crates/push-midi`) until system uptime ≥ 30s. Reason: push-manager starts early at boot (init.d S20); opening `/dev/snd` during the ~3–15s window when `snd-usb-audio` probes a USB-Audio device plugged into the USB-A port (e.g. a MIDI keyboard) aborts that device's enumeration and wedges the USB-A hub port (`1-1.2`) until a power cycle. This reproduces only on a **cold power-on** (a warm reboot keeps the hub powered). Deferring `/dev/snd` past the enumeration window fixes it. The HTTP server starts immediately; MIDI/LED/Shadow-UI features come online ~30s after a cold boot. `wait_settled` does not wait when push-manager is restarted on an already-running system (uptime already past the threshold). See `CLAUDE.md` § "USB-A port wedge".

### MIDI Mapping (remap)

Re-maps any Push control (button, pad, or knob) to a user-chosen MIDI CC/Note and
sends the transformed value to a **user-selected writable output port** (dropdown
populated by `/api/midi/ports?writable=1`). Implemented in `daemon/src/screen/remap.rs`;
it looks at every incoming CC/Note event.
Sending uses the output that is open already — **no new ALSA port is created**.

- **Source** defined by **Learn** (frontend captures the next `dir:'IN'` event off
  the SSE stream and fills the fields) or **manual** entry (type + channel + number).
- **Output** = type (CC/Note), channel, number, and a value range `[min,max]`.
  Absolute sources (buttons/pads) **scale** the incoming velocity into `[min,max]`
  (fixed-127 buttons → `max`; release → `min` / NoteOff). **Relative** encoders
  (CC 71–79, 14 — auto-detected during Learn) accumulate signed deltas
  into an absolute value clamped to the range.
- **Two toggles:** `enabled` (master), and `require_intercept` (when set, remap
  fires only while MIDI intercept is ON — otherwise it fires regardless of intercept).
- The original Push→Live message is **not** suppressed by remap; toggle intercept
  yourself if you need the original blocked. If the chosen output port is one Live
  reads from and intercept is OFF, Live receives both original + remapped.
- Persisted in `midi.json` (`midiPersistData.Mappings` + remap config fields).

> **Encoder direction:** relative decode assumes two's-complement (`v<64` → `+v`,
> else `v-128`). Verify rotation direction on hardware; flip the sign in
> `decodeRel` if inverted.

---

## Home (the switcher)

Home is one place to open every hack that uses Push's screen,
buttons and pads (an **app**, such as Stacks or Riffs), and every Shadow
UI panel (a **tool**: Files, System, MIDI, Browser, Plugins, Catalog, and
any hack's Shadow UI tab). No hack needs a button combination of its own,
so two hacks can never react to the same press.

The code is
`surface.rs` (who owns the surface), `home.rs` (the screen, pads and
buttons), `desk.rs` (the device side) and `surface_http.rs` (the API), all in
`daemon/src/screen/`.

### Gestures

| Gesture | From Live | From Home | From a tool | From an app |
|---|---|---|---|---|
| **Shift + Help** | Home | Live | Home | Home |
| **Shift + Help, Help** | the superstar | the superstar | the superstar | the superstar; from the superstar itself: Live |
| **Help** | Live's own Help | Live | nothing | Live |
| **Help held** (0.5 s) | Home | nothing | Home | Home |

Shift + Help, Help means: hold Shift, tap Help twice, let go of Shift.
Both gestures act when you let go of Shift. That is the safe moment: Live
has seen Shift go down and up, so it does not think Shift is still held.
If you press another button while holding Shift, the gesture does not
fire: that combination is the other button's own shortcut.

Help on its own is the quick way back to Live from Home or from any app. It
acts when you let go of Help, so Live never sees half a press. If you
press Shift or another button while Help is held, it does not fire. In
Live, Help stays Live's own Help: push-manager does not take it. An app
that has only the screen and gives the buttons to Live (Stacks' listening
mode) goes back to Live too. Live has the buttons then, so it sees the
same press and opens its help screen. push-manager closes it again with
one more Help tap into Live's input, before Live's screen shows. A tool
(the Shadow UI) has its own way out.

Holding Help for half a second (no Shift) does what Shift + Help does: it
opens Home, from Live, a tool or an app. It acts while you still hold
Help, and letting go then does nothing. From Home it does nothing: a
short press goes to Live. In Live (and in an app's listening mode) Live
sees the press too and opens its help screen while you hold. push-manager
tells Live that Help is up, taps Help once more to close the help screen,
and only then takes the buttons. You may see Live's help screen for that
half second. Help is the button that stays lit while Home or an app has the
surface, so the lit button is the way out.

When Home takes the buttons from Live, push-manager first tells Push3
that Shift and Help are up (through Push3's own MIDI input). Then it waits
until Push3 has read all of its input, before it switches the intercept on.
The kernel says so in `/proc/asound/seq/clients` ("Cells in use" of the
input pool is 0). That takes about half a millisecond, plus 5 ms to be sure.
If the list cannot be read, or Push3 is busy, it waits 120 ms at most. Without this, the intercept
could swallow your Shift release before Push3 read it: Live then thought
Shift was still held, and Play inside an app arrived as Shift + Play,
which does nothing.

### Home

Home shows eight entries a page, one in each screen column under its top
button. Each card has a colour stripe, the name, APP or TOOL, two status
lines (an app sends its own, for example the flavor and chords in Riffs),
and an app's state: RUNNING, PRESS TO START or STARTING. A ringed star
marks the superstar, a star the other favorites, LAST the app you came
from.

The order is: the superstar, the starred entries, then the rest in your
own order (the same order as the Shadow UI tabs, set on the web UI's
Display → Tabs page). So page 1 is always full, and your favorites are
the first presses.

| Control | In Home |
|---|---|
| Top button 1-8 | Open the entry in that column. |
| Top pad row 1-8 | Open the entry in that column. One pad per entry is lit in its colour (dim while the app is stopped); the chosen entry's pad is white. The other pads stay dark and do nothing. |
| Jog | Turn to choose, press to open. |
| Page < > | The next or previous page. Lit when there is one. |
| Bottom 1, `< LAST` | Back to the app you came from. |
| Bottom 2, `STAR` | Star or unstar the chosen entry. Lit amber while it is starred. |
| Shift + `STAR` | Make the chosen entry the superstar. Again: no superstar. There is only one. |
| Bottom 3, `DEVICE` | Only for an app with Live devices: `DEVICE ON` shows the app instead of Push's device view (see below), `DEVICE OFF` keeps Push's. Lit amber while on. |
| Bottom 8, `LIVE` | Back to Live. |
| Help | Back to Live, as from an app. |

Opening a **tool** opens the Shadow UI on that panel. Opening an **app**
lends it the surface: push-manager switches the display and the MIDI
intercept (with the buttons the app lets through to Live, such as Play and
Record), and the app draws until you leave it.

### The device view

An app with Live devices (`crates/push-device`, for example Pung) can stand
in for Push's own device view. It declares `"device_view": true` in its
`surface` and `live_devices` in `hack.json`, and it is on until you switch
it off (Home's `DEVICE`, or the web UI's Display → Tabs, "device view").
Then, while

- Push shows its device view, and
- the device selected in Live is one of the app's,

the app opens by itself, as if you had picked it in Home, and closes again
when you select another kind of device or a track without one. It never
takes the surface from Home, from an app you opened, from the Shadow UI or
from an older hack, and it never starts a stopped app.

| Press, while the app stands in | Then |
|---|---|
| Device View | Push's own device view of the same device. Device View again: the app again. |
| Help | The same: Push's own device view, until you select another device or leave the device view. |
| Mixer, Clip, Session View | Push's mixer, clip or session view (the press goes on to Push). |
| Add, Swap, Settings, Set, User, New | The app closes and the press goes on to Push: its browser, its settings, the Set menu. |
| Another track (the app's lower row or left and right arrows, as on Push's device view) | The app selects it in Live. A device of the app there: the app shows it. Any other: the app closes and Push shows its device view of that track. |
| Shift + Help | Home. |

The app knows it stands in: its focus event carries `"device_view": true`
(`device_view` of `Focus` in `push-app`). It then leaves the buttons
above to push-manager and navigates tracks the way Push's device view does.

How push-manager knows (`devview.rs`): Push3 lights the button of the view
it shows (127; the others 14; 0 while it repaints, which counts for
nothing) and sends its lights to every subscriber of its output port
(`Ableton Internal Output`), so push-manager reads them without touching
push_hook. The app opens on the light, not on the press: the press reaches
Push3 and push-manager at once, and taking the buttons before Push3 has read
it left Push in its old view. The selected device comes from the PushHack
Remote Script's `device` topic and is matched by name against the class
file in the app's bundle (`/data/.vst3/<live_devices>.vst3`). A
view button within 300 ms of the app opening is the press that opened it.

A plugin has no app. There, a second press of Device View opens the plugin's
own window, see "The plugin's window on the Push". An app's device comes
first: while an app stands in, or while you have left it for Push's own view,
Device View belongs to the app.

`GET /api/surface` reports it under `device_view`: `push_view` (`device`,
`other`, `unknown` until Push has lit a view button since push-manager
started), `selected`, `app` (whose device it is), `auto` (an app stands in
now), `hold` (the selection you left the app on).

### The Session button

An app that is another view of Live's clips (the Arrangement add-on) can
share Push's Session button (above Layout). It declares
`"session_button": true` in its `surface`. Then:

| Tap | Then |
|---|---|
| Session, from the notes | What you saw last: Live's clips, or the app. |
| Session, on Live's clips | The app. |
| Session, in the app | Live's clips. |
| Note, in the app | The notes. The next Session shows the app again. |

- Session acts when you let it go, and only after a short tap (less than
  0.3 s) without a pad or another button.
- Held, Session is Live's: from the notes, Push shows its clips for that
  time only, as always. The app does not open. In the app, the hold belongs
  to the app.
- Note acts when you press it, as in Live, not when you let it go.
- If Live must change its layout, push-manager presses that button in Live.
  The lights change when Live has the new layout, 150 ms later at most. So the
  old layout does not show in between.
- If the app does not run, the button is Live's alone. The app is never
  started for this. It takes the surface only from Live, never from Home,
  another app, the Shadow UI or an older hack.
- If you leave the app with Help and Live shows its clips, those count as
  what you saw last.
- With more than one such app, the first one in Home has the button.
- What you saw last is forgotten when push-manager starts again.

Live gets the tap of Session too. push-manager reads the layout from the lights of Session and Note on Push3's output
(127: this layout, 14: the other one), as for the device view, and from the
presses. When the app closes and Live is in the other layout, push-manager
presses Session or Note in Live for you.

### When an app stops or does not start

- An app that stops while it owns the surface (a crash, a restart) gives
  it back at once: Home opens, the card says STOPPED, and the bottom line
  says "STACKS STOPPED -- PRESS IT TO START AGAIN".
- Pressing a stopped app asks Push Catalog to start it
  (`/api/enable`, which restarts its service). The card says STARTING...,
  and the app opens by itself when it connects. After 15 seconds without
  it, Home says the app did not start. If the catalog cannot start it, Home
  says why at once, in the bottom line.
- The power button gives the surface to Live (`power.rs`), also from the
  Shadow UI and from old hacks that hold it: its press
  is a flag (short or long press) in the power-state SysEx on the Push's
  Live Port, and Push3 asks "shut down?" a second later. Nothing latches. After Cancel, Shift + Help opens Home
  again.
- push-manager gives the surface to Live when it starts. If the buttons were taken, it also sends Live's LEDs again once MIDI is up.
  Apps connect again by themselves.

### Who owns the surface

At any moment exactly one of these owns the screen, buttons and pads:

| Owner | Screen | MIDI intercept | Draws | Gets the presses |
|---|---|---|---|---|
| Live (outside) | Push3 | off | Push3 | Live |
| a tool (outside) | taken | on | push-manager's Shadow UI | push-manager |
| Home | taken | on | push-manager | push-manager |
| an app | taken | on, with its pass-through buttons | the app | the app; Live gets the pass-through buttons |
| an app, screen only | taken | off | the app | Live |

"Outside" is everything as it was before Home: Live, the Shadow UI, or an
older hack that takes the surface itself through `/api/display/mode` and
`/api/midi/filter`. Those calls, and frames without `X-Push-Hack-App`, work
only while the surface is outside. While Home or an app owns it they get
409, so nothing else can draw over it. From Home to an app and back, the
intercept stays on: Live never sees a press in between.

The tests in `daemon/src/screen/surface/tests.rs` hold these rules after every event of
10,000 random sequences (gestures, sessions opening and closing, button
presses, legacy calls, the power button): exactly one owner; the intercept
and the screen as the table says; only the owner's frames reach the
screen; an owning app's session ending opens Home; inside an app only Shift + Help and Help do anything in
push-manager.

### Making a hack an app

1. Declare it in the hack's `hack.json`:

   ```json
   "surface": { "label": "RIFFS", "color": "sky" }
   ```

   `label` is ASCII, at most 7 letters for the large type. `color` is a
   name from Push's palette ([push3-led-colors.md](../../docs/push3-led-colors.md)). See
   [catalog/schema.md](../../catalog/schema.md).
2. Hold a session and draw only between focus and blur. The crate
   [`push-app`](../../crates/push-app/README.md) does it:

   ```rust
   fn on(&mut self, news: News, _now: Duration, out: &mut Out) {
       match news {
           News::Focus { .. } => {
               out.card(["FUNK".into(), "EMIN G".into()]); // the card's two lines
               out.frame(|canvas| self.draw(canvas));
           }
           News::Control { cc: 20, value: 127 } => out.leave(To::Live), // the app's own LIVE button
           _ => {} // presses come only while the surface is yours
       }
   }
   ```

   An app does not open itself with a button combination, and does not
   call `/api/display/mode` or `/api/midi/filter`: push-manager does both.

## OSD (On-Screen Display)

Push Manager includes an OSD subsystem that briefly displays text on the Push 3 screen in response to hardware chord actions, then restores the previous display mode.

### How it works

1. Code asks for a message with a text and a duration (`Osd::show` in `daemon/src/screen/osd.rs`).
2. A thread of its own saves the current display mode, draws the text, writes it to `framebuf`, and sets mode=2 (takeover).
3. After the duration it restores the saved mode.
4. A new message before that cancels the pending restore — only the latest one triggers it. The saved mode is the one that was active before the _first_ message in a burst.

### Text rendering

Uses the font basicfont (7×13 px, `crates/push-draw/src/text.rs`). Each glyph is rendered at 1× then scaled 2× (nearest-neighbour pixel doubling) for a readable 14×26px effective size on Push's 3.5" display. Text is white on black, horizontally and vertically centered on the 960×160 canvas.

### Current triggers

The chords that open and close the Shadow UI (CC 49 + CC 30, and Shift + Set) show no OSD. The Shadow UI opens and closes at once. The OSD still shows "Loaded" after a preset loads.

These chords work only while Live or the Shadow UI has the surface. While
Home or an app owns it they do nothing, so they cannot open the
Shadow UI over an app. Shift + Help is not a chord: see
[Home](#home-the-switcher).

### Adding OSD to new chord actions

```go
select {
case osdCh <- OSDRequest{Text: "My Action Fired", Duration: 2 * time.Second}:
default:
    log.Printf("osd: channel full, dropping")
}
```

**Graceful fallback:** if `framebuf` shm is not connected (push-display not deployed), `shmWritePixels` returns an error — the OSD is silently skipped and the display is unaffected. No crash risk.

**Push Display installed anew:** uninstall and install make new shared files. Push Manager looks every 5 seconds if `framebuf`, `mirror`, `midiflt` and `midipass` are still the files it uses. If a file is new, it connects to it and gives the screen and the buttons back to Live. If a file is missing or not ready, it keeps the old one and looks again. It also connects by itself to a Push Display that is installed later.

---

## LED control

Set any Push 3 button or pad LED colour over the API or the web UI.

### Write path

Only **ALSA sequencer → port 16:0** reaches Push hardware. Confirmed dead ends:
- `midiC0D0` rawmidi write → silently dropped (Push3 app holds subdevice 0 exclusively; writes to subdevice 1 don't reach XMOS)
- `amidi -p hw:0,0,1` → silently dropped for the same reason

The correct path is the same as `RtMidi Output Client` (client 130): open `/dev/snd/seq`, create a port with `CAP_READ|CAP_SUBS_READ`, write `snd_seq_event` with `queue=QUEUE_DIRECT(253)` and `dest={client=16, port=0}`. No explicit subscription needed for direct-addressed events.

### Implementation

`Out` in `crates/push-midi`: a sequencer client of its own, not shared with the reader. The output port is named
**Push Manager**; the receive port is named **Push Manager In**. `daemon/src/screen/lights.rs` sends the lights.

### Colour palette

Push uses a 128-entry indexed colour palette, not direct RGB. **Both pad Notes (velocity) and CC buttons (value) use the same palette table — MIDI value = direct palette index.** Full verified table in [`../../docs/push3-led-colors.md`](../../docs/push3-led-colors.md).

Key values:

| Index | Hex | Name |
|-------|-----|------|
| 0 | `#000000` | off |
| 1 | `#FF4032` | red |
| 7 | `#FADC3B` | yellow |
| 11 | `#34C216` | green |
| 16 | `#31ADFF` | sky |
| 17 | `#3663FC` | blue |
| 23 | `#972BFF` | violet |
| 26 | `#FF2BD4` | pink |
| 120 | `#FFFFFF` | white (pure) |
| 122 | `#CCCCCC` | white_btn (Ableton standard) |
| 127 | `#FF0000` | pure red |

Retrieve the live palette from hardware at any time:
```
GET /api/midi/palette   → [{index, r, g, b, w, hex}, …]  (128 entries, ~1s)
```

The **MIDI tab → LED MODE CONFIG → palette ▾** button opens an inline 128-swatch picker (14 columns, matches Live's color picker column count). Hover shows index + hex. Click sets the Color input.

### API

```
POST /api/midi/led
{"type": "cc",   "channel": 0, "cc": 102,  "value":    127}
{"type": "note", "channel": 0, "note": 36, "velocity": 127}
```

`channel` is 0-indexed (0 = MIDI channel 1). All integers 0–127. Stateless — does not update the toggle state map.

### Button LED toggle state machine

When **MIDI intercept is ON**, every CC button press automatically toggles its LED:
- First press → LED on (CC value 127 sent to hardware)
- Second press → LED off (CC value 0 sent)
- State tracked in `ledToggleState map[uint8]uint8` (CC → last sent value)

When **MIDI intercept is OFF**, this logic is suppressed — Push firmware manages its own LED state and overriding it would cause flicker or conflicts.

Excluded from toggle logic: encoder rotation CCs (70–79) and tempo encoder (14) — these send value=127 for rotation, not button press, and have no LEDs.

Each toggle emits an `LED` event to the MIDI ring buffer (visible in `/api/midi/stream` SSE with `"dir":"LED"`).

```
GET    /api/midi/led/states   → {"states": {"102": 127, "20": 0, ...}}
DELETE /api/midi/led/states   → {"cleared": N}   (turns off all active LEDs, clears map)
```

**On intercept ON:** the chord action calls `clearAllLEDs(CCSettings)` as a goroutine. Sends CC value=0 to every known button CC (~40 buttons) except Settings (CC 30). Also sends Note velocity=0 to all 64 pad notes (36–99), clearing the pad grid LEDs. Finally explicitly sends CC value=127 to Settings — lighting it as a persistent visual anchor indicating intercept is active. `ledToggleState` reset to `{CCSettings: 127}`. Push firmware does not restore LEDs while intercept is active — our code owns them until intercept is turned OFF.

---

## The start picture

When you turn the Push on, "Push Forward loaded!" comes between the boot logo and Live's screen, for 2.5
seconds. First, for about a second, there are stars that stand still and get brighter. Then they set off, race past
and slow down, and the text opens from the middle. The version is small below it. At the end it fades to black, and Live's screen is there. Live loads and plays meanwhile, and the buttons are
Live's. The text is `SPLASH` in `brand.env` (only ASCII, 34 characters at most). Empty means: no start picture.

**When it comes** (`daemon/src/screen/splash.rs`): only if Push Manager started less than 60 seconds after power
on. Not after a restart of Live, not after a crash of Push Manager, and not when the Push is prepared for a
system update.

**How it is there in time.** The hook leaves the screen alone for its first 8 seconds, because an early takeover
was once seen with a dead USB-A port. The start picture has a mode of its own (3), which works from the start of
the hook, for 12 seconds. Seen at one cold start (AbletonOS 3.23): a device on the USB-A port was there 10 seconds
after power on, and the Push app opened the screen at 13 seconds. The hook only changes pictures that the Push app
sends, so it cannot draw before that.

1. Push Manager sets mode 3 before the Push app runs. The app can start twice at power on, and at each start the
   hook sets the mode back to 0. Push Manager then sets it again, and puts still stars
   in `framebuf`. So the first picture on the screen is ours, never Live's and never black.
2. The Push app sends its first pictures while it still loads (about 1 second), and it can stop for a moment then
   (346 ms, seen at a cold start). Nobody sees that in stars that stand still and get brighter with each picture.
   So Push Manager waits until the pictures came evenly for half a second (never more than 30 ms between two). Then
   the 2.5 seconds begin. 8 seconds after the start of the hook they begin in any case.
3. Push Manager draws one picture (`stars.rs`) for each picture that the Push app sends, 60 a second.

**When something goes wrong:** no picture goes to the screen within 60 seconds, or there is no `mirror`: the start
picture is left out. If Push Manager hangs, the hook shows Live after its 12 seconds. If another part takes the
screen, it keeps it. The log has a line that starts with `splash:`: how many pictures, and the longest time between
two of them, during the start picture and before it. Or why it was left out.

**After a change of this, or of the seconds in the hook:** turn the Push off, plug a device into the USB-A port, turn
it on, and look if the device works. A restart does not show the problem.

At its start the hook makes the picture in `framebuf` black, so that no old picture shows when a hack takes the
screen before it has drawn.

---

## Ableton OS updates

**Uninstall the hack before running an Ableton OS update** (`./scripts/uninstall.sh`), then reinstall
after. The push-display `LD_PRELOAD` hook interposes the same USB/libusb path Push3 uses to flash
co-processor firmware during an update, and the collision freezes the device mid-update. An
LD_PRELOAD interposition cannot be removed from a running process, so there is no in-process
workaround — the hack must not be active when the update runs. See the README for the full rationale.

## Live log marker (support detection)

`daemon/src/live_log.rs` lets Ableton support confirm
push-hack is installed by reading nothing but Live's standard `Log.txt`. It looks in `/proc` for the
Live process; when a **new** Live instance appears it waits an 8s grace — Live
truncates `Log.txt` on launch, so appending too early loses the line — then appends one native-format
entry to the newest `/data/.config/Ableton/Live */Log.txt`:

```
2026-06-30T14:51:02.000000: info: push-hack loaded: automation v0.1.0, push-display v0.1.0, push-manager v0.1.0
```

The hack list + versions come from scanning `/data/push-hack/hacks/*/hack.json`. The marker re-writes
on every Live restart (keyed off the Live PID) and is **independent of push-display** — it works even
when only push-manager is installed. Support can grep `Log.txt` for `push-hack loaded`.

## Known limitations

- Empty directories are not created during folder upload (browser `webkitdirectory` only sends files)
- `webkitdirectory` not supported on older iOS (< 15.0)
- Directory download zip is streamed with no `Content-Length` — browser can't show download progress
- Folder delete is irreversible (no trash); confirmation sheet required
- Birth time (file creation date) is not shown; `mod_time` is used instead
- An upload to the Push's own disk answers before the data is on the disk. A failing disk can report its error later, and then nobody sees it. For a file that replaces another one, Push Manager waits
- Display hook requires push-display deployed and Push3 restarted; status dot shows red if hook not connected
- Draw tab streams JPEG (lossy); very fine detail may not reproduce exactly — use Image upload for pixel-precise content
- Display image upload accepts any resolution; server scales to 960×160 nearest-neighbor
- Video streaming (Video mode) requires a browser that supports `requestVideoFrameCallback` (Chrome 83+) or falls back to `requestAnimationFrame`. GIF animation is not supported — browser canvas `drawImage` does not reliably capture animated GIF frames.
- MIDI intercept requires push_hook.so to be loaded (push-display deployed and Push3 restarted). Intercept state persists in the `midiflt` shm file across push-manager restarts.
- **ALSA client numbering shifts at boot** if external MIDI devices (USB-A keyboard, MIDI I/O) are connected before Push3 starts. push-manager auto-detects Push 3 by name ("Ableton Push 3 Live Port") on each connection attempt, so a shifted client number is handled transparently. The port selector dropdown (`GET /api/midi/ports`, `POST /api/midi/subscribe`) can still be used to override manually; once overridden, auto-detect is disabled for that session.
