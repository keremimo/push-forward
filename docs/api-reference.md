# API reference

HTTP routes and wire protocols for the core hacks. For the file layout
behind each route, see [architecture.md](architecture.md). Push Manager's
own README has full request/response detail for every route below.

## Push Manager — `http://push.local:7701`

**Routes:**

`/about` and `/about/third-party.txt`: version, credit and licences, for people.

`/api/list`, `/api/download` (and `/api/roots`) accept `?advanced=1`: any path under `/data`, read-only; `/api/upload`, `/api/delete`, `/api/rename`,
`/api/copy`, `/api/unmount`, `/api/stats`, `/api/vst3` (GET: VST3 scan state; POST `{enabled}`: change it and restart the Push stack; 403 in read-only mode, 409 while a restart, a plugin job or an update of this software runs, or while push-manager is still starting), `/api/safestart` (GET) and `/api/safestart/{prepare,on}` (POST, see "Safe start" below), `/api/update/{status,check,dismiss,settings,apply,ack}` (`disabled` in the status says why this build never updates, or is empty; then `check` and `apply` answer 409)
(see push-manager's README, "Updates"; `/api/status` also returns `hack_version`, and `parts`: who answers Files (`files`), the screen picture (`picture`) the plugin routes (`plugins`), updates and safe start (`updates`), `/api/presets*` (`presets`) and the other `/api/live/*` (`live`): `rust`, `go`, `starting` or `failed`), `/api/assets/<path>`,
`/api/display/{status,mode,image,screenshot,direct}` (`screenshot` is a GET
`/api/display/{status,mode,image,frame,screenshot}` (`frame` takes one raw
BGR565 frame, see push-manager's README) (`screenshot` is a GET
request; it returns a PNG of the current framebuffer with an
`X-Display-Mode` header; `mirror` is a GET that returns a page showing the screen live, see "Push Display mirror" below), `/api/midi/{events,stream,filter,ports,subscribe,
chords,led,palette,mapping,mapping/config}` (`ports?writable=1` lists output
destinations; in a quiet start `ports` is `[]` and the header `X-Push-Hack-Note` says why), `/api/presets`, `/api/presets/{refresh,facets,meta}`,
`/api/live/load`, `/api/live/plugins`, `/api/live/plugin-tree`, `/api/live/plugin-folders` (GET, PUT), `/api/live/plugin-folders/{add,remove}` (POST `{plugin, path}`), `/api/pluginracks` (GET, POST `{enabled}`), `/api/pluginracks/rebuild` (POST), `/api/plugins` (GET), `/api/plugins/{install,add,cancel,remove,restart}` and `/api/plugins/pack/remove` (POST, see "Plugins page" below), `/api/live/tempo`, `/api/live/scale`, `/api/live/listen`, `/api/live/playing`, `/api/live/play`,
`/api/live/stop`, `/api/live/script` (GET: is PushHack installed and running) and `/api/live/script/remove-old` (POST `{name}`: remove an old `PushHackBrowser` or `PushHackArrangement`), `/api/hacks/installed`, `/api/ui/tabs` (GET and POST),
`/api/surface`, `/api/surface/{session,status,input,leave,open,star}`
(Home, below).

### Requests from web pages

- A `POST`, `PUT` or `DELETE` from a web page of another host or another port gets 403, on
  every route. The page of a hack on the same Push is on another port, so it gets 403 too.
- `/api/delete`, `/api/unmount`, `/api/live/play`, `/api/live/stop` and
  `/api/surface/session` also act on `GET`. A `GET` or `HEAD` to them from a browser gets 403.
- A client that is not a browser (a hack, `curl`) is accepted. It sends no `Origin` and no
  `Sec-Fetch-Site` header.
- `/api/roots`, `/api/list`, `/api/download`, `/api/stats` and `/api/report` answer only to pages of the same
  host (any port, so the page of a hack too). A page of another host gets 403. These routes
  send the page's own origin in `Access-Control-Allow-Origin`, never `*`.
- A browser gets 403 on every route if it opened the page under a name that a web site can have,
  for example `push.example.com`. An IP address, `push.local` and other names of a home network
  work. See `hacks/push-manager/daemon/src/names.rs`.
- Other `GET` routes stay open to every page.

### Plugin racks

Plugin racks (racks for every scanned VST3 plugin, in Push's own browser):
`GET /api/pluginracks` returns `{enabled, running, last, last_run}`. `last` is
`{written, removed, failed, err, errors}`. `written` counts only new or changed files.
`err` is set when nothing changed. `errors` lists problems while the rest still ran.
`POST /api/pluginracks {"enabled": bool}` saves the switch and starts a sync (`true`)
or removes every file it wrote (`false`): the racks and the default parameter lists
(`Default.appc`). `POST /api/pluginracks/rebuild`
starts a sync. Both answer 409 while a run is going; `rebuild` also answers 409 when the
switch is off.

### Safe start

Tells if our screen is on, and turns it off before a system update of the Push.

| Method | Path | Answer |
|---|---|---|
| GET | `/api/safestart` | `{screen, reason, next, os, newest_plugins, hacks_off, quiet, prepared, offer}`, always 200 |
| POST | `/api/safestart/prepare` | Turns the catalog hacks off now, and the screen off from the next start |
| POST | `/api/safestart/on` | Turns the screen on from the next start, and the hacks on now if `prepare` turned them off |

- `prepared`: may the user start the system update now? Only `ready` is a yes. `""`: not prepared.
  `restart`: turn the Push off and on first. `starting`: the Push app does not run yet.
  `unchecked`: the Push app cannot be read. Treat a word that you do not know as `unchecked`.
- `offer`: what we know of an AbletonOS update. `offered`: Ableton has one for this Push. `page`:
  its update page was opened in a browser. `runs`: it runs, and every route that installs,
  restarts or prepares something answers 409. `""`: we know of none, which does not mean that
  none comes.
- `screen`: `on` or `off`, what the running Push app has. If that cannot be seen, what the last
  start did. `next`: the same for the next start.
- `quiet`: Push Manager runs its web page only. `hacks_off`: some or all hacks can still be off
  after `prepare`, also when `reason` is another word. `on` turns them on.
- `reason`: why the next start leaves the screen off. If the next start turns it on, why it is
  off now, or `suspended`. `""` means there is nothing to tell. If `/etc/init.d/push3` loads the
  screen without the start check, `next` is always `on`.
- `os`: the AbletonOS version at the last start. `newest_plugins`: the names of the plugins that
  the last **Restart Live** put in.
- `prepare` and `on` need no body. They answer `{"ok": true, "state": {...}}`, with the new state,
  or `{"ok": false, "error": "<sentence>"}`. They can take some seconds, 4 minutes at most.
- While Push Manager starts, requests wait until it answers.
- 409: a plugin job, a restart of Live or an update of this software runs, Push Catalog is busy, hacks
  are still being turned on, or something else is being changed. 501: `/etc/init.d/push3` does not
  ask the start check, or loads the screen without it ("Run install.sh once from a computer."), or
  the Push has no `timeout` program (the error then names `uninstall.sh`).
  500: it did not work. If one hack cannot be turned off, `prepare` turns the others on again.

| `reason` | Meaning |
|---|---|
| `update` | `prepare` was used |
| `crashes` | Live or the Push app stopped several times |
| `version` | This AbletonOS version is new to us. `on` allows this one version |
| `watcher` | The file `guard-watch` is missing or broken. `on` cannot repair it, but turns hacks on that `prepare` turned off |
| `state` | The start check could not write its answer, for example because the disk is full |
| `guard` | The file `start-guard` is missing, or `/etc/init.d/push3` has no line for the screen. The same for `on` |
| `suspended` | `prepare` or `on` did not end well, so some or all hacks may be off. `on` turns them on. The next start turns the screen on. `screen` can still be `off` |
| another word | From a newer start check. Show it as it is |

### Plugins page

Routes that install VST3 plugins with their presets, and remove them. Push-manager's
README, "Plugins page", has the full field list and the table of status codes.

| Method | Path | Body | Answer |
|---|---|---|---|
| GET | `/api/plugins` | | `{rows, job, scan, restart_needed, restarting, asks, windows, error}`, always 200 |
| POST | `/api/plugins/install` | `{"id"}` | Starts a job: a recipe's plugin and presets, or what is missing of them |
| POST | `/api/plugins/add` | multipart: a field `relativePath` before each file part | Starts a job with the user's files, when all of them have arrived |
| POST | `/api/plugins/cancel` | | Stops the job, at the next moment where it can take its work back |
| POST | `/api/plugins/remove` | `{"id"}` | The plugin goes away at the next `/restart` |
| POST | `/api/plugins/pack/remove` | `{"plugin", "pack"}` | Removes a preset set now. The answer has `kept`: presets that stay because the user changed them |
| POST | `/api/plugins/restart` | | Asks Live to quit, then restarts it. `asks` is true while Live asks on the Push if it should save the Set. Plugins go in and out while it is stopped |
| POST | `/api/plugins/windows` | `{"on", "delete"}`, both true or false | Windows plugins. On: starts a job (`what` is `windows`). Off: works at the next `/restart`. With `delete`, plugins and Wine go too: a job at once if no Windows plugin is in Live's folder |
| POST | `/api/plugins/sleep` | `{"plugin", "on"}`, a bundle and `"on"` or `""` | "Sleep when silent", only for Windows plugins, on without this. Works when Live loads the plugin the next time. In `GET /api/plugins`, `sleep` of a row has its Windows bundles: `{"X.vst3": true}` |
| POST | `/api/plugins/link` | `{"plugin", "on"}`, a bundle and `"on"` or `""` | "Edit live". On without this for each plugin that Push Manager installed. Works at the next `/restart` |
| GET | `/api/page/open` | | 204. Somebody looks at a page on the Push: if the browser comes over Wi-Fi, its power saving stays off for 45 s more. Our pages ask every 20 s while they are visible. A page of a hack can do the same |
| GET | `/api/plugins/window` | | `{plugins, links, known, window}`. `known`: this browser needs no PIN. `plugins`: for each row's ID its bundles that have a window. `links`: for each installed bundle, and each other one with "Edit live", `{on, is_in, waits, devices}`; `is_in`: Live has it since its last start, `waits`: somebody turned the switch and Live must restart, `devices`: numbers of the ones in the Set. `window`: `null` or `{number, plugin, phase, step, done, total, width, height, linked, manual, error, page, web}`, `page` is the number of the web page that the plugin wants to open, or 0, `web` is `null` or where the plugin's own web page is: `{number, state, x, y, width, height, scale}`, in pixels of the picture, `state` is `open`, `covered` (by a menu) or `cannot`, `linked` is the number of the device in Live or `null`, `phase` is `starts`, `open` or `ended` |
| POST | `/api/plugins/window/pin` | `{"plugin"}`, a bundle | `{ask, seconds}`. Shows a PIN on the Push for 90 s at most. As long as it shows, the routes that read the screen say 409 |
| POST | `/api/plugins/window/cancel` | `{"ask"}` | Takes this PIN away |
| POST | `/api/plugins/window/open` | `{"plugin", "pin", "device", "room"}`. `device`: one of `devices`, or `""` for the first. `pin` may be `""` for a browser that had a right PIN: it has a cookie then (`window_browser`, 90 days from the last use). `room`: `"W H SCALE"`, the room in the page in real pixels and its `devicePixelRatio`, or `""` | `{session}`. Ends the window that was open. 409 while the Push shows a plugin's window, or while such a window still closes (push-manager's README, "The plugin's window on the Push"). 5 wrong PINs: 403, then 429 for a minute |
| POST | `/api/plugins/window/forget` | `{"session"}` | All browsers need a PIN again. Closes the open window if it is not of this session |
| POST | `/api/plugins/window/again` | `{"session", "device"}` | Opens it again without a PIN, up to 15 minutes after it ended by itself. `device`: `""` = as before |
| POST | `/api/plugins/window/size` | `{"session", "room"}` | The page has another size |
| POST | `/api/plugins/window/token` | `{"session"}` | `{token}` for one WebSocket, good for 30 s |
| POST | `/api/plugins/window/web` | `{"session"}` | `{port, token}`. For a plugin whose window is a web page: `GET http://PUSH:port/__push/enter?token`, once in 30 s, lets this browser in. 409 without such a page |
| POST | `/api/plugins/window/send` | `{"session"}` | With a link: Live takes the whole sound |
| POST | `/api/plugins/window/page` | `{"session"}` | `{address, waits, port, app}`. `address`: the web page that the plugin wants to open, or `null`. `waits`: a program of the window listens on a port, so `answer` can work. `port`: the one for this sign-in, or `null`. `app`: the installer app asked in the last 5 s |
| POST | `/api/plugins/window/answer` | `{"session", "address"}`, an address that the browser of the user could not open | `{ok, text}`. Gives it to the plugin with one GET. Only `http` to `localhost`, `127.0.0.1` or `[::1]`: else 400. Only a port on which a program of this window listens now, from 1024 on, never 7701 to 7710: else 409. No redirect is followed, and the page does not get what the plugin answered |
| POST | `/api/plugins/window/page-done` | `{"session"}` | Forgets the web page |
| GET | `/api/plugins/window/sign-in` | | `{plugin, port, at}`, all `null` if no plugin waits. For the installer app, which asks through SSH: only for the Push itself, else 403. Never the address |
| POST | `/api/plugins/window/close` | `{"session"}` | Ends it |
| GET | `/api/plugins/window/ws?token=` | WebSocket | RFB (VNC) in binary messages. Only from Push Manager's own page |

```
row:     {id, name, kind, size, hosts, homepage, phase, managed, installed, recipe, packs, missing}
packs:   [{plugin, name, source, count, same}]
missing: {names, size, hosts, removed}
job:     {running, stopping, what, id, step, done, total, notes, error}
phase:   "" | "restart" | "staged" | "ready" | "removing"
```

- An answer is `{"ok": true}` or `{"ok": false, "error": "<sentence>"}`. 405 is plain text.
- Status codes: 400 bad request, 403 another web site or read-only mode, 404 not known,
  405 wrong method, 409 not now (a job, a restart, a removal, an update of this software, or
  push-manager is still starting), 422 scanning cannot be turned on, 500 file error, 503 not possible on this
  system. Only `/add`: 408 too slow, 413 too big, 507 not enough space.
- `/api/vst3`, `/api/pluginracks*` and `/api/live/plugin-folders*` follow the same rules: 403 for a
  change in read-only mode. JSON keys must be exact, and nothing
  may follow the JSON (400).
- There is one job at a time. Do not send a request again by yourself after a 409: a late
  restart can cost the user an unsaved Set.
- **Cross-site rule:** see "Requests from web pages" above.

### Home: who owns the surface

push-manager lends Push's screen, buttons and pads to one **app** at a time
(a hack whose `hack.json` declares `surface`). The user opens Home with
Shift + Help and picks the app; the superstar opens with Shift + Help,
Help. Full behaviour: push-manager's README, "Home".

- **Session.** `GET /api/surface/session?app=<id>&pass_cc=<cc,...>` is a
  server-sent event stream the app keeps open while it runs: `ready`,
  then `focus` (`{"input": true}`) when it owns the surface and `blur`
  when it no longer does, with a `: ping` comment every second. While the
  session is open the app is RUNNING in Home; if it closes while the app
  owns the surface, Home takes over. A newer session for the same app
  replaces the older. With `&pads=1` Live goes on playing the pads while
  the app owns the surface, and the app hears them too. With
  `&region=<column>,<row>,<width>,<height>` as well (counted from the pad
  at the bottom left, 0 to 7; `6,0,2,2` is the corner at the bottom
  right), that part of the pads is only the app's, and Live plays the
  others. This needs a Push Display that knows regions. Each `focus` says
  how it is: `"region": true` when the part is only the app's, else Live
  plays all pads. `focus` also has `device_view` (the app stands in for
  Push's device view) and `plugin_view` (it shows the window of the
  plugin that is selected, see below).
- **The app's calls.** `POST /api/surface/status` (`{"app", "lines"}`, the
  card's two lines), `/api/surface/input` (`{"app", "input": bool}`,
  screen only or the whole surface), `/api/surface/leave` (`{"app", "to":
  "live"|"home"}`), `/api/surface/open` (`{"id"}`).
- **Who may draw.** Frames (`/api/display/frame`, `/api/display/image`)
  carry the header `X-Push-Hack-App: <id>`. While Home or an app owns the
  surface, only the owning app's frames reach the screen; the rest get
  409. Frames without the header, and `/api/display/mode` and
  `/api/midi/filter` from anyone but the owning app, work only while the
  surface is "outside" (Live, the Shadow UI, an older hack). While an
  app shows a plugin's own window, `/api/display/mode` and
  `/api/midi/filter` from an older hack take the surface from it first.
- **A plugin's window.** An app with `"plugin_view": true` under
  `surface` gets the surface when the user presses Device View on a
  plugin whose device view Push shows already. It has no card in Home.
  Its `focus` has `"plugin_view": true`, and it keeps the surface while
  that plugin is selected. In that time, and only then (else 409), it can
  ask for the window with the header `X-Push-Hack-App`:
  - `POST /api/window/open` (`{}`): the window of the plugin that is
    selected in Live. Gives `{"window", "bundle", "over"}`, or
    `{"error": "<lines for the screen>"}` when there is none. The app
    never names a plugin.
  - `POST /api/window/tell` (`{"window", "lines"}`): passes lines to the
    window's program (`at`, `down`, `up`, `wheel`, `strip`) and gives
    `{"phase", "width", "height", "over", "rests", "look", "error"}`.
    `phase` is `starts`, `open` or `ended`. While the window is open, it
    also gives `"picture": {"path", "device", "inode"}`: the file with
    the picture (`crates/push-draw/src/strip.rs`), a file of
    push-manager's own process. The app opens it only to read, and looks
    first if it is still that file. A window that nobody asks about for
    10 seconds is put to rest.
  - `POST /api/window/rest` (`{"window"}`): nobody looks any more.
    push-manager says this itself when the app loses the surface.

  The crate `push-app` has all of it as `push_app::window`.
- **State.** `GET /api/surface`: the owner (`outside`, `home`, `app`), the
  app, the last app and Home's entries. 404 on a push-manager without
  Home. `device_view`: Push's view as its lights show it, the selected
  device, and whether an app stands in for Push's device view (push-manager's
  README, "The device view").

The crate `push-app` does all of it: see
[its README](../crates/push-app/README.md).

### RemotePanel contract

A display-owning hack that wants a Shadow UI tab does not draw pixels
itself. push-manager polls `http://127.0.0.1:<port><path>` every 300ms for a
JSON `remoteView`:

```
{ "title": ..., "status": ..., "rows": [...], "cursor": ..., "buttons": [...], "hint": ... }
```

push-manager renders that view as a list, and posts
every button press back to the same hack as `{cc, value}`. The hack owns all
state; push-manager only renders and forwards input. See
push-manager's README
for the full field list.

## Push Display — shared memory protocol

Push Display and push-manager talk over a shared-memory region. The layout
is in `crates/push-shm`:

```
offset  0: uint32 magic      (0x50555348 "PUSH")
offset  4: uint32 version    (1)
offset  8: uint32 mode       (0=passthrough, 1=bar, 2=takeover, 3=splash)
offset 12: uint32 frame_seq  (incremented by push-manager on each image write)
offset 16: uint8[655360]     BGR565 pixels (960x160, stride 1024, frame duplicated)
total: 655376 bytes, permissions 0666
```

Mode 3 is only for Push Manager's start picture, and works only in the first 12 seconds of the hook.
`POST /api/display/mode` refuses it. `GET /api/display/status` can show it at power on.

**Display geometry:** 960x160 px, BGR565, XOR-shaped
(`{0xE7,0xF3,0xE7,0xFF}` repeated), stride 1024, with each frame sent twice.

A hack never mmaps this region on its own. See "Display-owning hacks" in
[CLAUDE.md](../CLAUDE.md) for the rule. A hack that takes the whole surface
is an app of Home (above) and sends frames with
`POST /api/display/frame` (`Out::frame` of `push-app`); a hack that only shows an image can still use
`POST /api/display/mode` and `POST /api/display/image` while nothing of
Home owns the surface.

### Support report

See push-manager's README, "Support report", for what is in it.

- `GET /api/report`: the report that is there now: `{"id", "name", "size", "path", "short", "link", "minutes"}`. `path` is `/api/report/<id>.zip`, `short` is `/r/<id>`, `link` is `http://<address>:7701/r/<id>` or `""` if the Push has no IPv4 address, `minutes` is how long it stays. No report: `{"id": ""}`. Only for pages of the same host.
- `POST /api/report`: makes a new one in place of the old one, and answers the same. Takes up to a few seconds.
- `GET /api/report/<id>.zip`, `GET /r/<id>` and `GET /R/<ID>`: the ZIP, as a download. `404` when the report is gone or the name is wrong.
- `GET /api/report/<id>.svg`: the QR code of `HTTP://<ADDRESS>:7701/R/<ID>` as an SVG picture. `503` if the Push has no IPv4 address.

### Push Display mirror

The **Mirror** tab of Push Manager's Display page shows the same picture as this page.

`GET /api/display/mirror` is a web page that shows the screen live, in every
mode, with Live's own UI too. Open `http://push.local:7701/api/display/mirror`
in a browser. It fetches one PNG at a time into a `<canvas>` from
`GET /api/display/mirror/frame[?since=<seq>]`: the newest frame as a PNG, 1920x320 (the 960x160 screen at 2x, each pixel repeated 2x2),
its number in the `X-Mirror-Seq` header, and `204` with no body when `since`
is already the newest number. The `204` comes after up to 1 second. A new picture in
that time is sent at once. An MJPEG stream was tried first; Chrome showed
its newest frame late, about one screen change behind, so it was removed.
Both routes return 503 when the hook has no mirror file (an older
`push_hook.so`, or Push3 not restarted since the install). Without a viewer,
push-manager does no work for it. The picture is read at most 15 times a second,
to keep the CPU cost low. If the hook stopped in the middle of a frame, the frame
route answers 503 too, unless somebody watched in the last 10 seconds.
The code is in `hacks/push-manager/daemon/src/picture.rs`.

The source is a second shared-memory file, `/data/push-hack/hacks/push-display/mirror`,
permissions 0666. The hook is the only writer; push-manager maps it read-only.
It is separate from `framebuf`, so the `framebuf` layout and `SHM_VERSION` do
not change. `crates/push-shm` and the `core` that Go hacks bring must stay in sync:

```
offset  0: uint32 magic     (0x4D495252 "MIRR")
offset  4: uint32 version   (1)
offset  8: uint32 seq       (seqlock: odd while a frame is written, even when complete)
offset 12: uint32 reserved  (0)
offset 16: uint8[327680]    one frame, as sent on the wire (XOR still on)
total: 327696 bytes
```

A reader copies the pixels, then reads `seq` again, and tries again if it
changed or was odd. `Mirror` in `crates/push-screen` does this and removes the XOR, and so does `Mirror.Read` in the `core/display` that Go hacks bring.

### Push Display lights

A third file, `/data/push-hack/hacks/push-display/lights` (1040 bytes), holds what Push3 wants each light to
be. The hook writes it, and only push-manager reads it (`Lights` in `crates/push-screen`). The layout is in
`crates/push-shm` and in push-display's README. It is not for hacks.

## Push Catalog — `http://push.local:7702`

**Routes:**

`GET /`, `GET /api/catalog`, `GET /api/installed`, `POST /api/install?id=<id>`,
`POST /api/remove?id=<id>`, `POST /api/disable?id=<id>`,
`POST /api/enable?id=<id>`, `GET /api/progress`.

The four POST routes answer 409 with the plain text `Something else is running
in Push Catalog.` when another change runs for more than 5 seconds: one of these
routes, or `push-catalog -repair`, `-suspend` or `-resume` (those exit with code
75 then). Other answers are JSON `{"ok", "output"}`. The GET routes never wait.

A request that is not `GET`, `HEAD` or `OPTIONS` and comes from a page of another
web site gets 403 with the plain text `This request comes from another web site.`
A browser that uses a name that a web site can have gets 403 too, as in Push Manager.
Another port is another site, so this includes the page of a hack and Push
Manager's page. Requests without `Origin` and `Sec-Fetch-Site` pass: Push
Manager, the servers of hacks, `curl`. The four action routes answer 405 to
every method but `POST`.

`install`, `remove` and `disable` refuse `push-manager`, `push-display` and `push-catalog`:
`ok` is false, and `output` says why. `enable` refuses only `push-catalog`, with
`error: 'push-catalog' is running already`, because the restart would stop the
program that answers.

`GET /api/progress` returns `{"done": <bytes>, "total": <bytes>}` for the
newest download. `total` is 0 when the server did not send a size. The
values stay after a download ends, so read them only while an install runs.
push-manager's CATALOG tab polls it to draw its download bar.

## Push Audio Loopback — `http://push.local:<port>` (7712 on one Push)

The port is assigned by the catalog. The hack also serves a web page at `/`.

| Method | Path | Body | Answer |
|---|---|---|---|
| GET | `/api/status` | | State, format, blocks, write errors, worst block time, the clients, the output `mode` (`card` or `link`) and a `link` object: `enabled`, `peers` (other Link peers, as Live shows it), `tempo`, `lead_ms`, `error`, `sinks` (name, `listening`, `reanchors`). |
| POST | `/api/mode` | `{"mode":"card"\|"link"}` | Saves the output and switches. The hacks reconnect by themselves. `Content-Type` must be `application/json`. |
| GET | `/api/matrix` | | `available` (false when the output is not Link), `channels` (id, name, peer), and `inputs` (hack, input, `connected`, and its `route` with state, fill, peak, underruns, dropped frames, refused periods). |
| POST | `/api/route` | `{"hack","input","channel_id"}` | Connects an input to a Link channel. A null or empty `channel_id` removes the route. 409 when the output is not Link, 404 for an unknown channel. |

Routes are saved in `link-routes.json`, the output in `output-mode.json`, both next to `hack.json`.

## PushHack Remote Script

Hacks reach Live through the PushHack Remote Script, not through push-manager's HTTP routes. Protocol, namespaces and topics: [pushhack-remote-script.md](pushhack-remote-script.md). push-manager's `/api/live/*` routes are a thin layer over it for the web UI and for hacks that prefer HTTP (`load`, `plugins`, `tempo`, `scale`, `listen`, `playing`, `play`, `stop`, `script`).
