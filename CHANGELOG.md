# Changelog

All notable changes to this project are documented here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning follows
[Semantic Versioning](https://semver.org/) (before 1.0, expect breaking changes
between minor versions).

## [Unreleased]

### Added

- **A warning before an AbletonOS update.** When Ableton offers an update for your Push, the Push shows it once at each power on, and tells you to press **Prepare for update** first. The bar on the web page and the tab SYSTEM say it too. The same comes when somebody opens the update page of the Push in a browser. If an update runs and the Push is not prepared, the Push says once to let it finish. While it runs, Push Manager begins no restart of Live, no plugin install and no update of its own. It knows all of this from Ableton's logs, so it cannot warn of every update. `GET /api/safestart` has a new field `offer`.
- **A load meter.** Home on the Push has a bar that shows how full Live is. The tab SYSTEM and the System page show the same number, its peak, and the track that costs the most. It is Live's own number, as in the corner of Live on a computer, so Windows plugins count too. Restart Live once after the update.
- **Warnings before it is too late.** The Push says once when the battery is at 20 % and at 10 %, when memory or the disk is nearly full, and when the Push is very hot. It says it again only when it gets worse.
- The time until the battery is empty, in the tab SYSTEM, on the System page and in `/api/stats` (`battery.minutes_left`). It comes after about 5 minutes without a plug.
- PushHack Remote Script 0.8.0: `usage.get` and the topic `usage` say how full Live is. `/api/stats` has it as `live`.
- The card SYSTEM in Home shows the temperature and the battery.
- The temperature of the processor, in the SYSTEM tab on the Push, on the System page and in `/api/stats` (`temperature`). The card SYSTEM in Home already promised it.

### Changed

- **Remove** in the CATALOG tab on the Push asks first. Press the button again within 8 seconds to remove the add-on.

### Fixed

- After an update that you start on the Push, all controls are Live's again. Before, Live thought that Shift and Preference were still held, and the colors of Push Manager stayed, until you opened and closed it ([issue 7](https://github.com/keremimo/push-forward/issues/7)). The same occurred at each stop or restart of Push Manager while it was open. The update to this version corrects it too.
- A track that you play on a Push 2 with the Push 2 add-on can be played on the Push 3 at the same time. Before, the pads of the Push 3 were dark and silent when that track was selected there. Restart Live once after the update.
- When an add-on arms a track, for example on a Push 2, the Push 3 can still play the track that is selected on it. Before, it said "Press [Note] to arm the track" and its pads were silent. Restart Live once after the update.
- `session.record` ends a recording as the Push does: Live's overdub is off after it. Before, more notes went into the clip. If another track records at the same time, overdub stays on. The new `only_end` never starts overdub.
- Plugins, installers and archives of more than 2 GB can be installed on the Plugins page. The fixed limit is gone: the limit is now the free space on the Push, without its last 3 GB. If an upload is too large, the page says so before it sends anything. An upload may take 6 hours (before: 1 hour), and one archive 30 minutes to unpack (before: 5).
- While an update of this software waits, button 8 in the tabs PLUGINS and PRESETS does its own work again (VST3 scanning, LIVE). Before, UPDATE took it. UPDATE is in the other tabs.
- A long path in FILES and "Refreshing..." in BROWSER no longer show a wrong character on the Push.
- The CATALOG tab writes "removing", "enabling" and "disabling" without a spelling mistake.
- A pad's slide (MPE) reaches Live while an app has the screen and leaves the pads to Live. Before, only pitch bend and pressure did. Restart the Push once after the update.
- For add-ons with devices in Live: pitch bend reaches a device. Pitch bend, mod wheel, pressure, sustain and slide come on the channel of their note, so an instrument can follow each finger (MPE). Before, all of them came on channel 1. An add-on gets this when it takes a newer commit of `push-device`. If it reads only channel 1, change it to read all channels.

## [1.2.0] - 2026-12-31

### Added

- Tool **PRESETS** on the Push screen: another preset for the plugin that is selected in Live, without the web page. It lists the `.vstpreset` files of the User Library for this plugin. The screen stays open and the pads go on playing. UNDO brings back the sound from before the first load, also one that you never saved. SAVE puts the sound of now into the User Library. The plugin needs **Edit live**, which is on for every plugin that Push Manager installed. If you have chosen your tabs before, PRESETS stands at the end of the list. Restart Live once after the update.
- **A plugin's own window on the screen of the Push**, for the add-on **Plugin Window**. Select a plugin in Live and press **Device View** a second time: the add-on shows the window that the plugin has on a computer. Four pads at the bottom right are its mouse: one is a stick, as the pointing stick between the keys of a laptop, and three are the buttons and the wheel. A mouse on the USB port of the Push works too. The other 60 pads go on playing. Press **Device View** once more for Push's own parameters. Push Manager finds the plugin, opens its window in Live and takes its picture. The add-on draws it and reads the pads, the knobs and the mouse. It is the window of the plugin that plays in Live (**Edit live**), no second copy is loaded. A menu of the plugin can be used in full, also where it is longer than the plugin's window, and a question that the plugin shows elsewhere comes into the picture by itself. A menu or a question is closed with Escape before the plugin's window closes. If that does not close it, the window stays open until you answer it, and no other plugin's window opens until then. While the Push shows a plugin's window, the web page shows none. Without the add-on, the second press of Device View does nothing of ours. Restart Live once after the update: the four pads need the new `push_hook.so`.
- `push-midi`: `stick` (one pad as a pointing stick, three pads as the buttons of a mouse) and `mouse` (a mouse on the USB port, read from the kernel and held alone, so that no click reaches Live's own window, which nobody sees). How they work: `docs/stick-and-mouse.md`.
- Push Manager: an add-on can show a plugin's own window on the Push. It has `"plugin_view": true` under `surface` in its `hack.json`, gets the screen at the second press of Device View on a plugin, and has no card in Home. It asks for the window with `POST /api/window/open`, `tell` and `rest`. An app's session can ask for a part of the pads (`&region=`), and its `focus` event says `plugin_view` and `region`.
- `push-app`: `push_app::window` (the window host and the picture), `Out::plugin_view`, `Out::region`, `Out::forget_lights`. `Config` has a new field `region`: an add-on that takes a newer commit of the crate adds `region: None`. `push-draw`: `strip`, the layout of the file with the picture of a plugin's window.
- Screen hook: a hack can keep a part of the pads while Live gets all the others (`region` in the file `midipass`, see the README of push-display). A hook that knows regions has a mark in its file. The plugin's window on the Push uses it.
- PushHack Remote Script 0.7.0: an add-on with pads of its own can play one track, with `play.take` and `play.give`. The track gets its old MIDI input back at the end, also when the add-on is killed. A recording on it goes on when another track is selected on the Push, and the Push can record at the same time. Tracks and devices have an `id` that stays when they move, and can be named by it.
- PushHack Remote Script 0.7.0: an add-on can show and edit a track, device and clip of its own, whatever is selected on the Push. New: the namespace `own` with its topics, commands to copy, record and edit clips and notes, to move and reset devices, to copy and clear drum pads, to look through Live's browser and to load at a place, `id`s for scenes, clips, chains and parameters, and the parameters of a device on pages with names. All in [docs/pushhack-remote-script.md](docs/pushhack-remote-script.md).
- PushHack Remote Script 0.7.0: one turn of a knob from an add-on is one step of Undo, and each edit is a step of its own. Before, Live put all changes of an add-on into one step. Edits of one clip that come within 0.2 seconds stay one step. An add-on whose edits belong together sends `"turn": true` with each.
- PushHack Remote Script 0.7.0: `device.plugins` gives the plugins of the selection, also inside a rack. `device.selected` and the topic `device` have a `path` for a device inside a rack.
- A silent Windows plugin sleeps: after 20 seconds without sound it uses almost no processor time (Shrub on a Push: 12 in place of 235 microseconds for each block of audio). It wakes at once with a note, with sound, with a changed parameter, and when Live starts or stops. It is on for all Windows plugins. Each one has a switch, **Sleep when silent**, in its row on the Plugins page: turn it off if a plugin that plays by itself stays silent. This needs the new Wine bridge: press **Update** under **Windows plugins** on the Plugins page.
- For add-ons in Rust: the crate `push-map` has the numbers and names of the controls of Push 2 and Push 3. It builds on macOS and Windows too. `push_midi::buttons` stays as it is.
- For add-ons in Rust: `push_midi::Out::connect`. Call it before you send to a MIDI device that no other program uses, such as a Push 2 on the USB-A port. Without it, nothing you send arrives there.

### Changed

- The manual sends you to the installer app after an AbletonOS update, no longer to the Terminal. It also says what to do if the Push stays black or shows "error 19" after an update.

### Fixed

- Live no longer ends itself when an add-on makes a track and sets its MIDI or audio input at once (`track.ensure`, or `track.create` and then `track.set_routing`). This is in all earlier versions, and was seen with Live 13.0b32. PushHack Remote Script 0.7.0 waits a moment before it sets the input.
- Live no longer ends itself when an add-on deletes a clip that was just recorded and you press Undo.
- With a Push 2 on the USB-A port, the picture while Live restarts comes on the Push 3 again, not on the Push 2.
- Live no longer ends when you open the window of a Linux plugin that draws with OpenGL (seen with Vital). The plugin used Live's screen from two threads, and nobody had told the X library that this can happen. It was a matter of luck, also for the window in the web page, since 1.1.0.
- Push Manager no longer takes a finger on a pad for a button. With MPE each finger has a MIDI channel of its own and says there how far up its pad it is, with the number of knob 4. Such a message could end a Help gesture, or count as a press in Home.
- A press on Note or Session that only Push Manager saw no longer counts as a change of Live's pads. This was wrong for an app that leaves the pads, but not these buttons, to Live.
- `push-app`: a finger on a pad is no longer a turn of knob 4 or a touch of the touch strip for an add-on. With MPE each finger has a MIDI channel of its own, and says there how far up its pad it is with controller 74, the number of knob 4, and how far sideways with a pitch bend, as the touch strip does. `News::Control` and `News::Strip` now come only from the first channel. An add-on gets the fix when it takes a newer commit of the crate.
- A pad that you hold while Home or an app takes the pads: its release now reaches Live, so its note ends. Before, the screen hook held this release back. The same the other way round: a pad that you hold in an app while Live gets the pads back sends nothing to Live. It needs the new `push_hook.so`, which loads at the next start of the Push app.
- The installer app no longer puts an older version over a newer one. After an AbletonOS update it offered **Repair** also if the app was older than the software on the Push. Now it shows a button to the newer app. This works from this version of the app on: get the newest app before a repair.

## [1.1.1] - 2026-12-29

### Added

- A start picture at power on: "Push Forward loaded!" with stars that fly past, for 2.5 seconds, between the boot logo and Live's screen. Live loads and plays meanwhile. It comes only when you turn the Push on, not after a restart of Live. It needs the new `push_hook.so`, so after the update it comes the next time you turn the Push on. A message, a PIN, Home or an app takes the screen from it at once.
- The installer app says when a newer version is out, with a button that opens the download page. It asks GitHub for the list of releases at each start. Without internet it goes on as before. If the Push has a newer version than the app, that page has the button too.

### Changed

- Catalog: **Arrangement** is now the add-on that also edits (`keremimo/push-forward-arrangement`), in place of `federico-pepe/push-hack-arrangement`. It needs PushForward 1.1.0.
- PushHack Remote Script 0.6.3: Live answers an add-on's request within about 10 ms in place of up to 100 ms. A timer reads the requests between Live's ticks, and it rests after slow work, so that Live keeps its time. Topics come as often as before. Restart Live after the update.
- Help is now the Discord of the Push Hack community, https://discord.gg/8y6aYxy9nU: in the installer app (**Get help**), on the web pages of Push Manager (**Help**) and in the manuals.

### Fixed

- The PIN for a plugin's window no longer flashes when the Shadow UI, Home or an app has the screen. It stays on top until it goes away, then the last picture below it comes back ([issue 1](https://github.com/keremimo/push-forward/issues/1)).

## [1.1.0] - 2026-12-29

### Added

- Windows plugins: **Turn on** now also brings a Vulkan driver for the graphics chip of the Push (Mesa 23.2.1) and DXVK 2.4.1, so that a plugin's window that draws with Direct3D 9 to 11 uses the chip. The download is 270 MB now, from `github.com` too. Push Manager asks the driver at each of its starts, and plugins get DXVK only after a yes. Else they draw with Wine's own Direct3D, as before. The driver answers on a Push 3 with AbletonOS 3.23 (Vulkan 1.3 on Intel UHD Graphics), and Serum 2 draws its window with DXVK there. If Windows plugins are on already, the page says "Wine needs an update": press **Turn on** again.
- A plugin's own window: the screen for a second copy of a plugin and for an installer has a compositor now (xcompmgr 1.1.8, 18 KB, fetched with Xvnc). Windows with see-through parts are no longer black there. If it cannot be fetched, the window opens without it.
- PushHack Remote Script 0.6.2: `arrangement.edit` moves, copies, deletes, splits, mutes and makes clips in the arrangement, changes their length, places Session clips, copies or clears a part of the song on all tracks, and sets locators. Each edit is one step for Undo. Restart Live after the update.
- Push Manager: an app of Home can share Push's Session button (`"session_button": true` in its `hack.json`). It goes round between Live's clips and the app, and from the notes it shows the one you saw last. Only a short tap does this, when you let go of the button. If you hold it, it is Live's: from the notes you see the clips for that time only, as always. For the Arrangement add-on
- For add-ons in Rust: the crate `push-app` has the session with Home, the buttons and lights, and the line to Live. An add-on writes only what it shows and does ([docs/adding-a-hack.md](docs/adding-a-hack.md), "In Rust"). It can keep settings for the next start, hears the pressure of the pads and the touch strip, can give the screen back or leave the buttons or the pads to Live, and sends only the lights that changed.
- For add-ons in Rust: the crate `push-device` shows an add-on's instruments and effects in Live as devices. The plugin for Live is the same file, so Sets keep their devices. A rack that the user saved under the name of one of the add-on's own racks now stays ([docs/live-devices.md](docs/live-devices.md)).
- For add-ons in Rust: `push-app` can serve the add-on's web page (`App::web`, and `Out::page` for all open pages), tell other add-ons its key and chord and follow theirs (`push_app::harmony`, [docs/harmony-sync.md](docs/harmony-sync.md)). `push_midi::listen_all` hears all senders at once, and `Follower` picks whom to follow.
- For add-ons in Rust: threads of the add-on can wake its loop (`Wake`, `News::Woken`), also while another program has the screen. If Push Display is missing or Push has started without it, the add-on's log says so.

### Removed

- **`core/`, the shared code in Go.** This repository has no Go any more, and building and testing it needs none. New add-ons use the crates `push-app`, `push-draw`, `push-midi` and `push-device` ([docs/adding-a-hack.md](docs/adding-a-hack.md)). Installed add-ons go on as before: those in Go have their own copy of `core`, from the original project. `make test-hacks` sends the recorded requests of `core` and still checks all they rely on. The audio bus has no part in the crates: an add-on with sound shows Live its instruments as devices.

### Fixed

- Plugins that you copied by hand did not show in **Add Device** on the Push, because only an install on the Plugins page or the installer app turned on Push's **Plugins** category. Now `install.sh` turns it on when plugins are on the Push, and so does the switch **Scanning** when you turn it on. If scanning is on already and the category is missing, turn **Scanning** off and on again, or run `install.sh` again.

- Push Manager: after you held Session or Note for a moment, Push could be in the wrong pad layout when you came back from Home or an app. Push Manager now reads the layout from Push's own lights

- Windows plugins: a plugin's window that draws only after a change (Serum 2) was black until the first click, and showed each change one step late. Wine copied each picture to the window before the graphics driver had put it in. The driver now puts it in at once (`MESA_VK_WSI_PRESENT_MODE=immediate`), and DXVK holds a plugin to 60 pictures a second (`DXVK_FRAME_RATE=60`). Measured on a Push 3 with Serum 2. The page says "Wine needs an update" once more: press **Turn on** again, then **Restart Live**.

- Windows plugins: a plugin in Live's Set could not open a web page, for example Serum 2's OK button to sign in. Only the second copy of a plugin had a stand-in for the browser. Wine's runtime now has one too (`bin/xdg-open`), and the address goes to the plugin's open window. New with **Turn on**. The answer of the sign-in gets back too: the window now takes an address for a port of Live's Wine.

- Back in Live from Home, an add-on or the list, the lights of buttons and pads came about a second late, and the pads showed the other pad mode for a moment. Push Manager pressed buttons in Live to get them painted. Now the screen hook notes each light that the Push app sends, and Push Manager sends them again at once. Two faults are gone with the presses: Live could stay in the wrong pad mode after a quick way back into an add-on, and it went to Note mode after a restart of Push Manager. New after the next restart of the Push app. Until then, and with an older hook, it works as before.
- An add-on, Home and the list open 0.1 seconds faster. Push Manager waited a fixed 120 ms before it took the buttons, so that Live does not believe that Shift is still held. Now it looks when the Push app has read all buttons, which takes about 5 ms.
- From an add-on that shares the Session button to Live's notes: the pads came about 0.2 seconds after you let go of Note, and showed Live's clips before. Now Note acts when you press it, and the notes come at once.
- A light that an add-on sent just after Live had the pads again could stay on.
- The screen hook could let Live's lights through to an add-on's buttons and pads if the Push app opened its MIDI connection with a file number that it had used for something else before.

### Changed

- The licence names Kerem Kilic beside Federico Pepe. It is still the MIT licence, and the line of the original stays.

## [1.0.0] - 2026-12-27

### Added

- The product has a name: **PushForward**. Folders and services on the Push keep `push-hack`, because hacks need them. Website and help are now https://github.com/keremimo/push-forward and https://discord.gg/ellicstudio, in the programs, the manual and the installer.
- An installer app with its own window, in `installer/`: finds the Push, pairs with a code, then installs, updates, repairs or uninstalls. Before it looks for a Push the first time, it shows what can go wrong and that Ableton does not support it, and goes on only after a tick at **I have read this, and I accept it**. It asks once on each computer. Tried on a Mac, and on Windows 11 for pairing and checking a Push. If VST3 plugins are on the Push, an install also turns on Push's own **Plugins** category, which an uninstall hides.
- Safe start: before each start of the Push app, a check decides if PushForward's screen is loaded. It is left out after a crash loop, after three starts in a row that did not stay up for a minute, on an AbletonOS version that was not tested (only 3.23 is known), and when the check itself is broken. The Push then starts as Ableton made it. Push Manager shows why, with a button. Not yet tested on a Push. See the manual, "Start without our screen".
- **Prepare for update**, on Push Manager's System page and on the Push (System tab): turns the hacks off, and the screen off from the next start, before an AbletonOS update. "Ready" shows only after the Push was turned off and on and the running Push app was checked, and only while Push Manager answers. Not yet seen with a real update.
- `./scripts/install.sh --repair` brings PushForward and the hacks that were on back after an AbletonOS update. It copies no programs and deletes nothing.
- `push-manager -setup`: installs, repairs and uninstalls on the Push itself, for the installer app that is being built. It checks the signature and all files, copies what is there, and puts it back if the new version does not run or the power goes. An unsaved Set is not lost: Live asks first, and Cancel leaves all as it is. Install and repair were tried on a real Push, uninstall only on a made-up one.
- Push Catalog remembers which hacks are on. New commands: `push-catalog -repair`, `-suspend` and `-resume`.
- Releases carry the start check (`start-guard`, `guard-watch`, `known-os`), and the PushForward update replaces it together with the other files. Both scripts are checked first.
- Push Manager has a **Plugins** page. **Add...** takes a VST3 plugin that you downloaded from its maker, checks it, converts its presets and puts both on the Push. Press **Restart Live** once, and the plugin and its presets are in **Add Device > Plugins**. The page has no list of plugins to install: any plugin comes in the same way. Live restarts only when you press the button. See `docs/vst3-on-push3.md`.
- Plugins page: **Add...** (or drop files on the page) takes your own Linux plugins (`.vst3` folder, `.zip`, `.deb`, `.tar.gz`, `.tar.xz`) and presets for Vital (`.vital`, `.vitalbank`), Surge XT (`.fxp`), Diva (`.h2p`) and any installed plugin (`.vstpreset`). Presets need no restart. A preset you have already is not added twice. A Mac plugin is refused with a reason.
- Plugins page: **Windows plugins**, off at first. **Turn on** puts Wine and yabridge on the Push. It downloads 220 MB from winehq.org, launchpad.net and `BRIDGE_URL` in `brand.env`. Then **Add...** takes a Windows VST3 plugin (`.vst3`, or the maker's installer, also in a `.zip`) with its presets, and it loads, updates and goes away like a Linux one. **Turn off** takes Windows plugins out at the next **Restart Live** and keeps them for later, or deletes all of it. New presets that can be read: `.vpreset` of Valhalla Supermassive. 32-bit plugins do not work. Tested on a Push with Valhalla Supermassive. See `docs/vst3-on-push3.md`.
- Route `POST /api/plugins/windows`, and the fields `windows` in `GET /api/plugins` and in its rows.
- `uninstall.sh --purge` also removes the Windows plugins that Push Manager installed, and its link to yabridge. The preset files that Push Manager put into the folders of Vital and Surge XT for their own browsers go too, but not one that you changed.
- Plugins page: **Remove** takes a plugin away at the next **Restart Live**, with the presets that came with it. Files you changed and presets you added stay. **Manage** lets Push Manager take over a plugin you copied by hand; your copy goes to `/data/push-hack/plugins/replaced/`.
- Routes for the Plugins page: `GET /api/plugins`, `POST /api/plugins/{install,add,cancel,remove,restart}` and `POST /api/plugins/pack/remove`. See `hacks/push-manager/README.md`.
- Plugins page: **Open window** shows a plugin's own window in the web page, for its presets, its settings and its serial number. The Push shows a PIN when a browser opens a window for the first time. **Forget all browsers** takes that back. With **Edit live** the window changes the plugin in your Set. It is on for every plugin that Push Manager installed, from the restart of Live that brings the plugin in, and off for one that you copied by hand. A switch in the unfolded row turns it off or on. Opening a window changes nothing: only what you do in it does. The graphics chip draws the window if it can, and the picture has the sharpness of your screen. Windows get 60 % of a processor core at most, 30 % without the chip. While a window is open over Wi-Fi, the Wi-Fi's power saving is off. The program that makes the picture (TigerVNC's Xvnc, 15 MB) comes from its maker's site on first use. See `docs/vst3-on-push3.md`.
- **Open window** and **Edit live** work for Windows plugins too. The window has its own Wine folder with Live's drive C, so licence files and presets are shared. What a plugin stores in the Windows registry there, like a serial number, reaches Live at the next **Restart Live** (`windows-plugins/settings.json` until then).
- **A new preset in a plugin's window reaches your Set by itself** in more plugins: also in those whose saved state we cannot read, when many parameters change at once or none does. **Send sound to Live** stays for the rest.
- **Windows plugins whose window is a web page** (Microsoft's WebView2) show their window: before it was white. The user's browser shows the page, in its place over the picture, from port 7705, which is open only then. With **Edit live**, what you do in the page changes the plugin in your Set. Route `POST /api/plugins/window/web`, and `web` in `GET /api/plugins/window`. See `docs/vst3-on-push3.md`.
- **Any Windows installer** (`.exe`, `.msi`) can be added. If it cannot run without its window, or brings no VST3 plugin that way, the page says **This installer needs you** and shows its window: click through it, and the plugin goes in as usual. If it brings only other plugins, such as VST2, the page says which. An installer ends when less than 1.5 GB is free. After an error or **Cancel**, the page shows the files and folders that it made, with **Delete...** and **Keep**. Route: `POST /api/plugins/leftovers`.
- Presets that you add for Vital, Surge XT and Valhalla Supermassive also show in the browser of the plugin's own window, and Surge XT gets all its data (wavetables, patches) when you add its `.deb`. Presets from before get there by themselves some minutes after the start. **Remove** takes them away again, but no file that you changed. See `docs/vst3-on-push3.md`.
- A plugin's window has a button **Presets**: it lists the plugin's presets in your User Library, with a search, and loads one. With **Edit live** the plugin in your Set loads it too. Routes: `POST /api/plugins/window/{presets,preset}`.
- Routes for the windows: `GET /api/plugins/window`, `POST /api/plugins/link`, `POST /api/plugins/window/{pin,cancel,open,forget,again,size,token,send,done,close}` and the WebSocket `/api/plugins/window/ws`.
- **Sign in to a plugin with a web page.** When a plugin in **Open window** opens a web page, the page of the window shows the web site and a button **Open page**. If the browser ends with an address on `localhost`, paste it there, and the Push gives it to the plugin. Or open **Sign in to a plugin** in the installer app before: it brings the answer to the Push by itself. Sign-ins with links such as `makername://`, and iLok, are not covered. Tried with a made-up plugin and web site only. See `docs/vst3-on-push3.md`.
- Routes `POST /api/plugins/window/{page,answer,page-done}`, `GET /api/plugins/window/sign-in` (only for the Push itself), and `page` in `GET /api/plugins/window`.
- `docs/plugin-recipes.md`: how to add a plugin to the Plugins page.
- Push Display can show Push's own **Plugins** category in Add Device, which the Push app hides on standalone. Off by default: an install on the Plugins page turns it on, or create `show-plugins` in the hack's folder and restart the Push app. Nothing in `/opt` changes. See `docs/vst3-on-push3.md`.
- Push Manager writes one rack for every scanned VST3 plugin, so the plugins show in Push's own browser (User Library > Presets > Instruments > Plugins, and Audio Effects > Plugins). Each rack maps up to 64 parameters to the encoders, 8 per page. For a synth with many parameters it picks the filter, envelope, oscillator, mixer and LFO controls, not empty macro slots. A switch in the VST3 PLUGINS card on the System page turns it on (off by default, also after an update), and so does an install on the Plugins page. It checks Live's plugin database every 3 s, follows `plugin-folders.json`, and removes only its own files when you switch off. Routes: `GET`/`POST /api/pluginracks`, `POST /api/pluginracks/rebuild`. Tested on Live 12.4.17: the rack shows under Add Device > User Library and loads the plugin. See `docs/vst3-on-push3.md`.
- Plugins loaded from Push's **Plugins** category have their parameters on the encoders, with no rack. Push Manager writes Live's default parameter list (`Default.appc`) for every scanned VST3 plugin, with the same switch as the racks. A file you made yourself is never changed. See `docs/vst3-on-push3.md`.
- `core/livedevice.RenderRack` writes a rack for any VST3 plugin from its real parameter IDs. `RenderPreset` gives the same output as before.
- `scripts/VST/vital-to-vstpreset.py` turns Vital presets (`.vital`, `.vitalbank`) into `.vstpreset` files for the Push User Library.
- `scripts/VST/diva-h2p-to-vstpreset.py` turns u-he Diva `.h2p` patches into `.vstpreset` files for the Push User Library. Docs: Diva (Linux build) runs on Push as a VST3. Its license is the file `com.u-he.Diva.user.txt` in `/data/.u-he/Diva/Support/`.
- `bridge/`: our own build of yabridge 5.1.1, for Windows plugins. When a plugin's process ends, the host lives on: the plugin goes silent, and a new instance works. X11 errors no longer end a plugin's process. A Set saved after that keeps the last known state of the plugin. A plugin that freezes in a call is ended after 10 s (60 s for calls that wait for its window thread, 120 s for calls that load), also when it freezes while it makes audio. A plugin that cannot load, an error in a callback or a signal no longer stops or silences it. Windows plugins have no editor unless `editor_enabled` is set in `yabridge.toml`. Tested in Docker, and on a Push with Valhalla Supermassive. Push Manager installs it when you turn on Windows plugins. See `bridge/README.md`.
- `crates/plugin-link`: a thin VST3 that stands in front of a real, unchanged plugin in Live, so that a second copy of the plugin can edit the one that plays. It has the class ID and the name of the plugin. Push Manager can put it in and take it out for one plugin (`plugins/links.rs`). The switch on the page is **Edit live**. If Live loads another state while a window is open, the window gets it too. `uninstall.sh` puts the plugins back first.
- Push Manager has a page **About**: the version, the credit to Push Hack by Federico Pepe and contributors, the licence, and the licences of all code of others in our programs (`THIRD-PARTY.txt`, made by `scripts/third-party.sh`).
- `install.sh` says what it finds on the Push. If it is the original Push Hack, it asks before it replaces its programs. The manual has new parts "Coming from Push Hack" and "Going back".
- `scripts/catalog-diff.sh FILE` shows what differs between our list of hacks and another one.
- `docs/contract.md`: what community hacks rely on. `make test-hacks` checks it with `core` as hacks use it. `make test-all` runs all tests.
- **Restart Live** on the Push: Push Manager, tab SYSTEM, button 3, twice. After an install the Push shows that new plugins are ready.
- A QR code for a phone, on the Push: the SYSTEM tab has `WEB PAGE QR` on button 5. Scan the code and the phone opens Push Manager. No address to type. The address is on the screen too. If your Push has more than one address, press the button again for the next one.
- A support report: one ZIP file to send us when something is wrong. **Make a report** on Push Manager's System page, or `REPORT` on button 7 of the SYSTEM tab on the Push. Then download it, or scan the QR code with a phone and the phone saves it. In it are versions, the state of the start check and the services, the list of add-ons and the end of the logs of our own programs. No names of Sets, files or networks, no serial numbers and no passwords are in it. The file is kept in memory for one hour, then it is gone.
- Push Manager's **Display** page has a **Mirror** tab. It shows what the screen of your Push shows now, live, with Live's own pages. **Save as PNG** saves the picture. It asks the Push for pictures only while the tab is on your screen.

### Changed

- Restart Live lets Live quit by itself, so it no longer asks to recover the Set after each restart. If the Set has changes, the Push asks if you want to save them, also for a Set that has no name yet. After **Cancel**, Live runs on and nothing changes.
- Push Catalog: **Remove** asks first, and takes the plugin of the hack's Live devices away too. Before, it stayed in Live's list.
- All texts for users read the product's name from `brand.env`, or name only the page: Home, Catalog. `make brand` writes it into `README.md` and `MANUAL.md`. What hacks rely on keeps its name: `/data/push-hack`, the services, the routes, the PushHack Remote Script.
- Our web pages are fast over Wi-Fi now. While you look at Push Manager or the Catalog, the power saving of the Push's Wi-Fi is off. It goes on again within a minute after you close or leave the page. Before, only a plugin's window did that. Route: `GET /api/page/open`.
- The installer app of the original project is not named as a way to install any more: it installs the original.
- Push Manager is one Rust program now, and its Go code is gone from the repo. The program is 14 MB in place of 20 MB. Routes, files, options and the service script are the same. If it crashes, Live gets its screen and buttons back at once, and it starts again by itself after a second (five times in 10 minutes, then it stops). The same happens when it hangs while it has the buttons. The way back is an older release, installed with `install.sh`. Times in the log and in `/api/update/status` are UTC. `GET /api/status` has a new field `parts` for older pages: everything in it says `rust`. Building Push Manager needs Docker. Not yet tried on a Push.
- A USB drive that hangs stops only the requests for that drive: at most 3 at the same time work on it.
- While Push Manager starts, requests wait until it answers. The rules for an update that is cut off are the same as before.
- Plugins page: **Cancel** stops a job within about a second. Before, it could take 5 minutes.
- Plugins page: a download, a copy or an upload goes to the disk in small steps, so that a recording in Live does not wait long for the disk.
- Files: an upload goes directly to the disk where it will be, no longer through the Push's memory first. An upload or a copy that fails leaves nothing behind.
- Files: 1 GiB of the Push's disk stays free for Live. An upload or a copy that needs more gets 507 with the numbers. Push Manager writes in small parts and waits for each, and it syncs only its own files and folders, so that a recording in Live does not wait long for the disk. The Plugins page installs plugins and presets in the same way. If the disk does not take a part, the upload or copy fails with an error.
- Files: uploads of small files (up to 64 KiB) need less processor time than with the first version in Rust.
- Files: folder ZIPs with sound are smaller.
- The live picture of the screen (`/api/display/mirror`) needs much less processor time when the screen moves. "Nothing new" (204) now comes after up to 1 second. New pictures are not later.
- For hacks and scripts that use the routes of Files, some answers are new. An upload that is too big: 413, before 400. A drive that is not plugged in: 409, before 200. A folder with more than 200 levels: 409. JSON keys must be in small letters, and nothing may follow the JSON. `mod_time` is in UTC. The texts of system errors are shorter; the status codes are the same. `/api/list` orders names that differ only in capital letters by their bytes. All rules: "Rules for all file routes" in `hacks/push-manager/README.md`.
- "Push Manager" in the list of programs on the System page counts both of its programs together.
- Push Catalog is a Rust program now, without Go, Python or a shell script. It uses less memory and answers faster. Pung can be installed again. A hack may put files outside its own folder only into one folder of Live's `Remote Scripts`. Another web site cannot install, remove or turn off hacks. A hack that hangs no longer blocks the Catalog. If one does not stop, or ends right after its start, the Catalog says so. An install changes nothing until the new version is complete and checked: a cut download or a bad archive leaves the old version as it was. While it replaces files, the hack has no start at boot. So after a power cut no mix of old and new files starts: the page offers **Update** or **Install** again, and that repairs all of it. If Live has no Remote Script of the hack after such a cut, the next start of Push Catalog puts the old one back. `-suspend` also stops the old program of a hack whose install was cut. A hack that was off stays off after an update. It writes in small steps, so that a recording in Live does not wait long for the disk. It keeps 1 GiB of the disk free for Live, and says how much space an install needs. An archive can write only into the folder of its own hack. An archive with a sparse file (a file with holes), or a `release.json` of more than 256 KiB, is refused. If the catalog address is `https://`, all downloads must be too.
- The screen hook is written in Rust now, not in C. It shows the **Plugins** category without a change of Ableton's code: it sets one value in the running Push app. See "The Plugins category" in `hacks/push-display/README.md`.
- Push Manager no longer asks the original project for updates, and offers none that it found before. An update of the original could put its programs over ours. It asks only our own project, once a day, and you can turn that off on the System page.
- `install.sh` stops before it touches the Push if `brand.env` has no catalog address.
- A release says which layout of our files in `/etc` it needs, with a number (`layout` in `releasemeta.json`, in place of `needs_reinstall`). `install.sh` and `--repair` write the number into our three service scripts. If the number on the Push is too small, the yellow bar says "This version needs the installer on a computer" and has no button to install.
- `push-manager -release-keys` prints the numbers of the keys that updates must be signed with.
- Releases are built and signed on the owner's Mac with `scripts/sign-release.sh`. The workflow at GitHub runs the tests, builds the same commit and shows its number to compare. It no longer publishes anything.
- The same source gives the same programs on every computer. The Go version is in `.go-version`, now 1.27.5. `package-release.sh` prints one number for the files in a release.
- `install.sh` installs the program in the hack's folder, never an old copy in `build/`. It stops on a bench build unless you give `--bench`.
- The product's name and addresses are in one file, `brand.env`. `push-manager -product` prints the name. The scripts show the name in plain text, not in drawn letters.
- Install this release with the installer app, or run `./scripts/install.sh` once. The update from Push Manager refuses it, because the line in `/etc/init.d/push3` changes. After that, later updates work from Push Manager, unless one needs the installer again.
- `install.sh` restarts Live and the Push app once, not three times. It says so if the screen stays off: after **Prepare for update**, after several crashes, or if the Push has no `timeout` program.
- `uninstall.sh` says "Uninstall complete" only when no running Push app has PushForward's screen. Otherwise it says what to do. With `--hack` it no longer says that the Push is clean.
- The `push-display` service never restarts the Push app at boot.
- Push Catalog runs one changing action at a time. A second one is answered "Something else is running in Push Catalog."
- Read-only mode: the VST3 scanning switch, plugin racks and plugin folders can no longer be changed (403).
- For scripts that use the routes for plugins: JSON keys must be exact, and nothing may follow the JSON (400).
- `POST /api/vst3` (the VST3 scanning switch) answers 409 while a plugin job or an update of PushForward runs. A PushForward update does not start while a plugin job or a restart of Live runs (409). If Live does not start after a restart, Push Manager tries again, 3 times in all.
- `surge-fxp-to-vstpreset.py`, `vital-to-vstpreset.py` and `diva-h2p-to-vstpreset.py` use the same code as the Plugins page (`hacks/push-manager/src/plugins/helper/formats.py`).
- `scripts/VST/vst3_params.py` is now `hacks/push-manager/src/pluginracks/plugin_info.py`. `make-vst3-preset.py` uses it.

- Push Manager's page no longer jumps back to the file list when you open another view while the page is still loading.
- `uninstall.sh --purge` keeps your own plugins that Push Manager replaced: it moves them to `/data/push-hack-replaced-plugins` first, and stops if that fails. It deletes `/data/push-hack/` as root, because some folders in it belong to root.
- Windows plugins run on Wine Staging 11.0 (before: 9.21), with our bridge built from yabridge's newer code. Push Manager downloads the new Wine when Windows plugins are updated. The Windows drive with your plugins stays. Wine's new way to draw (EGL) is switched off: with it, the window of some Windows plugins stayed blank until the first click.
- **Open window** shows the window of the plugin that plays in Live, for plugins for Linux that are in the Set. No second copy of the plugin is loaded any more, and nothing has to be sent to Live: what you change in the window is the sound. The cost: the window's code now runs inside Live, so a plugin whose window crashes ends Live. Windows plugins, and plugins that are not in the Set, still open as a second copy. The window draws fast only while you use it: a value changed with a knob on the Push shows there 1 to 3 seconds later.
- **Open window** shows the window of the plugin that plays in Live for Windows plugins too, after one **Restart Live**. Windows plugins whose window is a web page keep the second copy. Live's hidden screen is now 2560 x 1600, so that large windows of Windows plugins are drawn in full.
- No plugin has encoder pages picked by hand any more. All plugins get their pages by the same rules.
- What the original calls **hacks** is now called **add-ons** in all that you read: the pages of Push Manager and the Catalog, the screen of the Push, the installer, the messages of the scripts, the README and the manual. Nothing else changes. Names in files and in the API stay (`hack.json`, `/data/push-hack/hacks/`, `--hack`), so hacks made for the original work as before. The developer docs still say "hack".
- The Catalog reads its list of add-ons from this project's own repository (`catalog/catalog.json`), no longer from the original project's. The list has the same 16 hacks. A Push that was installed before keeps the old address until you install again from a computer: an update on the device does not change it.

### Removed

- The "Loading..." picture at the start of the Push, in the hook and in Push Manager. It could only come 8 seconds after the Push app started, then it covered the Push app's own start screen for 5 seconds. Now the screen is the Push app's from the first frame. `push_hook.so` starts no thread of its own any more. A new `push_hook.so` loads at the next start of the Push app.

### Security

- A web site can no longer use its own name for the address of your Push to get into Push Manager and Push Catalog (DNS rebinding). Open them as before, with `push.local` or the IP address.
- Push Manager installs only updates that are signed with one of our keys. The keys are built in. It shows no bar for any other release, and the System page says why. It also refuses a signed release that is older than one this Push has seen, or that the list calls by another number. This build has no keys yet, so it refuses every update. See "Signature" in `hacks/push-manager/README.md`.
- A `url` in `/data/push-hack/update/settings.json` no longer replaces the update address. Tests on a bench need a bench build.
- The scripts never trust a changed SSH key of the Push without your yes. Before, they did not check it. `--yes` and `--dry-run` stop instead.
- Push Manager: a page from another web site, open in a browser on the same network, could change things on the Push: restart Live (`POST /api/vst3`), or upload, delete and rename files. Every route that changes something now answers 403 to such a page. A web page of a hack is on another port and gets 403 too; its own server must make the call. Hacks and `curl` work as before. See "Security model" in `hacks/push-manager/README.md`.
- Push Catalog: a page from another web site, open in a browser on the same network, could install, remove or turn off hacks. It now gets 403, with the same rule as in Push Manager. The web page of a hack is on another port and gets 403 too. Push Manager, the servers of hacks and `curl` work as before.
- Push Manager: a page from another web site, open in a browser on the same network, could read every file in `/data` and the hotspot password. `/api/roots`, `/api/list`, `/api/download` and `/api/stats` now answer 403 to such a page. The web page of a hack on the same Push can still read them. Hacks and `curl` work as before.
- Push Manager: a link in the Music folder or on a USB drive could lead Files out of the allowed folders. Files could then read, write and delete there, as root. Such a link now gets 403. Links between the allowed folders work as before. A folder ZIP leaves out links that lead out, links to folders and broken links.
- Push Manager: an upload or a copy used the temporary name `<name>.tmp`. A link with that name made Push Manager write over the file behind it, and a file of yours with that name was lost. The temporary name is now random.

### Fixed

- Windows installers can write files with letters like `ō` in their names, and plugins find them. Installers stopped there with "Error opening file for writing".
- An installer that brings thousands of files no longer ends with "No file descriptors available", or with a window although it can run by itself. Only presets are looked at, not samples.
- Windows of Windows plugins that draw with Direct2D use less of the processor: Wine compiled its shaders again for each new drawing surface, up to 60 times a second. Our yabridge keeps them. On the Plugins page, update the Windows files to get it.
- The window of a Windows plugin made with JUCE 9 was black. Our yabridge sends the refresh signal that Wine lacks.
- Live's question "Save changes?" no longer stays on the Push when Push Manager ends or is updated while Live asks: it is closed, as with Cancel. A question from before now also counts at the next restart, so Live is not taken for frozen and stopped.
- Plugins page: a cancelled upload no longer ends with "Done." for screen readers.
- Plugins page: no red "list of plugins is empty" after the first install. An **Install** after a restart that could not save its state no longer calls our own bundle your copy. A broken upload gives its space back also when Push Manager is busy, and a screen reader hears why an upload failed.
- A rack that you saved in Live over ours stays also when the plugin gave Live no state. A plugin copied with its old file time is read again.
- When Push Manager hangs in a restart of Live and its guard is killed while it starts Live, Push Manager waits for that start and begins no second one.
- Home on the Push says why an app cannot start, if Push Catalog refuses it. Before, it said STARTING... for 15 seconds, and the reason was only in the log.
- Plugins page: a disk error while a plugin was read counted as "you changed it", and Push Manager left the plugin alone for ever. It now stays as it is, with a note.
- Plugins page: a plugin that was removed and installed again showed as ready before Live had loaded it.
- Plugin racks: after a power cut in the middle of a scan, racks could be there twice, the second one as "Name (2)". A damaged list of racks stopped the racks for good. If Live's list of plugins was empty for a moment, all racks were deleted and written again.
- Push Manager: a request with a small body could be sent twice when a connection broke.
- Plugins page: **Remove** now also works after an update that went in while the disk was full. Before, the plugin stayed and could not be removed from the page any more.
- Push Manager: Live stayed off until you turned the Push off and on if Push Manager itself died in the middle of **Restart Live** or of a change of the VST3 scanning switch. A second small process now waits beside Push Manager while Live is stopped, and starts Live if Push Manager is gone or hangs. If this process ends too, the next start of Push Manager brings Live back, also when the stop script still hangs. If this process or the note on the disk cannot be made, Live is not stopped, and the page says so.
- Push Manager: a start or stop script of Live that hung, or that left a program behind, blocked the Plugins page for ever, and Live stayed off. Each run now has 30 seconds.
- Push Manager: after a restart, "Live runs" was believed when the start script said so, or when any program had the path of Live in its command line (for example `tail -f`). Now only a new Live counts that is still there after 3 seconds. If there is none, Push Manager starts it again.
- Push Manager: a restart no longer goes on while the old Live is still there. If Live needs long to end, Push Manager waits for it. After 30 seconds it ends Live and the programs of Ableton that Live started.
- Push Manager: after **Restart Live** or a change of the VST3 scanning switch, Live and the Push app ran at the lowest priority until the Push was turned off and on. They now run as after a normal start.
- Push Manager: if a restart of Live failed, the **VST3 PLUGINS** card showed "Restarting Live..." for three minutes and then a green message. It now shows the reason. If Live comes later than Push Manager waits for it, the message goes away.
- Push Manager: if it was started again while Live was stopped, it first checked waiting plugins, which can take long. Live now comes first.
- Push Manager: the VST3 scanning switch read Live's `Preferences.cfg` before it stopped Live, and wrote that old copy back. Settings that Live saved in between were lost.
- Push Manager: a power cut right after a change of the VST3 scanning switch or of the plugin folders could leave an empty `Preferences.cfg` or `plugin-folders.json`. The new file is now on the disk before it replaces the old one. The backup of `Preferences.cfg` is written the same way.
- Plugin racks: a rack that you changed on the Push and saved under the same name was overwritten at the next scan, and deleted when you switched the racks off or removed the plugin. It is now yours and stays. The plugin's own rack is written beside it as "Name (2)". A rack that is empty after a power cut is written again.
- Push Manager: deleting the folder of a USB drive (`/run/media/<drive>`) deleted all files on the drive, on the Files page and in the Files tab on the Push. A drive can no longer be deleted or renamed. The files and folders on it still can.
- Push Manager: deleting a folder in which another disk was mounted emptied that disk too. The answer is now an error, and nothing is deleted.
- Push Manager: a power cut right after an upload that replaced a file could lose the old and the new file. The new file is now written out to the disk before it replaces the old one.
- Push Manager: a USB drive that was pulled out in the first 30 seconds or so after an upload, copy, rename or delete could lose the change. On a FAT drive, replaced files could not be read at all, neither the old nor the new version. The answer now comes only when the change is saved on the drive, and an error of the drive is reported. This takes longer on a slow drive.
- Push Manager: an upload that took more than 30 seconds was cut. It now ends only after 60 seconds without data.
- Push Manager: new folders from an upload belonged to root, and so did the files in them, so Live could not write there. They now get the owner of the folder they are in. Folders from earlier uploads stay as they are.
- Push Manager: two uploads or copies that made the same new folder at the same moment could leave files in it that belong to root. Folders are now made one after the other.
- Push Manager: copying a folder into itself did not end.
- Push Manager: a folder ZIP could look complete with files missing in it. If a file cannot be read, or is changed in the middle, the download now fails.
- Push Manager: an upload to a USB drive that was no longer plugged in went into the Push's memory and looked good. It now gets 409.
- Push Manager: names that start with two dots (`..x`) were refused. They now work like all other names.
- Push Manager: a broken link could not be deleted.
- Push Manager: a copy of a folder with `A.wav` and `a.wav` to a FAT drive kept only one of them, without an error. It is now refused, and the message names the file. A copy of a file that gets shorter meanwhile is refused too.
- Push Manager: USB keyboards and mice: a `modprobe` that hangs is ended after 30 seconds. Before, the request waited forever.
- Push Manager: accents in the names in a folder ZIP are right after `unzip`.
- Push Manager: a pipe or a socket in a folder stopped its ZIP download, or cut it short without an error. It is now left out.
- After Push Manager was replaced, it could show the reason why the version before had refused an update. It now looks again.
- A button press or release that came right after a SysEx message (for example the battery state) could be lost in Push Manager. The reader in `core/alsaseq` did not skip the bytes that the kernel adds after a SysEx. Found in the code and in tests, not yet seen on a Push.
- Push Catalog no longer removes `push-manager`, `push-display` or `push-catalog`. These are the base install; use `scripts/uninstall.sh`.
- Push Catalog no longer installs `push-manager`, `push-display` or `push-catalog`, even if a catalog lists them. It would have written over the base install. Use `scripts/install.sh`.
- Push Catalog no longer turns itself off when it is asked to turn itself on (`POST /api/enable?id=push-catalog`). It answers that it is running already.
- Push Catalog could not install a hack from a site that refuses Python's own name (Pung, from `pung.live`). All its requests now say `User-Agent: push-catalog/<version>`.
- Push Manager could stop when the storage was full, or when it started in the same moment as the Push app: it used a shared file (`framebuf`, `midiflt`, `midipass`) that was still too short or had no space on the disk. It now waits and tries again.
- PushForward's screens and the button filter work again by themselves after `uninstall.sh --hack push-display` and `install.sh --hack push-display`. Push Manager kept using the deleted shared files until it was restarted. It now looks every 5 seconds if the files are new, connects again, and gives the screen and the buttons back to Live.
- Push Manager connects by itself to a Push Display that is installed while it runs. Before, it connected only when something asked for the display.
- `install.sh` could report a stopped service as active.
- PushForward update: a power cut in the middle of the file swap could leave new and old files mixed. The next start of Push Manager now puts all old files back. This also works if the power fails while the old files go back.
- PushForward update: a record of an interrupted update could put old files over files installed later from a computer. It is dropped now, also by `install.sh --hack`, `--repair` and `deploy.sh`. If an old file cannot be put back, the message says so and Push Manager tries again at its next start.
- Plugin racks: a newly scanned plugin gets its rack and encoders within seconds. Live writes a new scan to the `-wal` file of its plugin database, and Push Manager watched only the main file.
- Plugin racks: a plugin whose class ID contains a zero byte (for example Vital) got a rack without parameters. The ID was cut at the zero byte.
- The VST3 scan switch works with Live 12.4. Live 12.4 has 3 fields in its `Vst3Preferences` block, not 4, so Push Manager said "unexpected Preferences.cfg layout" and could not turn scanning on.
- The hidden copy of a plugin behind **Open window** no longer crashes with plugins that report values while they play and do not check if there is a list for them.
- **Open window** with **Edit live** no longer ends at once with some plugins. The second, hidden copy of the plugin had no host to report to, and plugins that report without a check crashed. Only the window ended, never Live.
- A plugin's window no longer stands still, and then closes after a minute with "The plugin does not answer any more". A plugin that draws all the time could keep the screen program busy, so that clicks and knobs got no answer. Now each program gets its turn.
- A time limit could last much longer than it should. Each time a signal came while Push Manager waited for a helper program, for a kernel module, for the guard of Live or for data of a download, the whole time started again. Now it waits only for the rest of the time.
- After an update of Push Manager that needs another Wine or another bridge, the Plugins page said "Wine is damaged". Nothing was damaged. It now says "Wine needs an update", and the button is **Update**. "Wine is damaged" and **Repair** are only for files that are missing.
- When a server answered that it does not have a file (404), the Plugins page asked "Is the Push on the internet?". It asks this now only when no server answered. For a 404 it says that the file is not at its address, and that this is not a problem of your Push. For other answers of a server it says "Try again later."
- After `./scripts/install.sh`, `--repair` or `deploy.sh`, Live no longer asks "Live unexpectedly quit ... Would you like to recover your work?". The restart at the end stopped Live with `kill -9`. Now Live is asked to quit first. If the open Set has changes, your Push asks if you want to save them, and the script says "Look at your Push" and waits 60 seconds. Without an answer it goes on as before, and Live offers to recover the Set. Push Manager's own **Restart Live** and the installer app did this already.
- In the window of a large plugin that plays in Live (Vital), the mouse reaches the whole window. Before, it stopped 1024 pixels from the left and 768 from the top: nothing right of that or below it could be clicked.

## [0.2.1-alpha] - 2026-12-10

Push Manager gets an Advanced mode to browse `/data`, and Push Hack Home and the catalog get fixes.

### Added

- Push Manager web UI: "Advanced mode" checkbox on the home page. It adds `/data` as a root and shows hidden files, so you can browse and download from all of `/data`. It is read-only: writes and folder ZIPs stay limited to the allowed roots.

### Fixed

- Push Hack Home: every LED could stay dark after an app gave the surface back. push-manager switches the LEDs off on the way out and asks Push to repaint them, but the repaint was triggered by a 100 ms poll of the button intercept, which missed an app that held the surface for less than that. It happens when a device is loaded from Push's browser while an app stands in for the device view: the app opens on the old selection and closes again at once. The pads then stayed dark until each was played. The repaint is now asked for on every hand-back.
- `core/livedevice`: `WritePresets` removed every rack in a hack's browser folder that was not one of the hack's classes. Push's Save puts a device preset beside the rack it came from, so the user's saved presets of a hack's device were deleted the next time the hack started. Each folder now has a `.livedevice-presets` manifest (`livedevice.PresetManifest`) of the racks written there, and only those are replaced or removed. A folder from an older core loses only racks with no plugin state in them. Hacks get it with the next `core` tag.
- Push Hack Catalog: `push-catalog remove` deleted a hack's browser folders with everything in them, the user's saved presets too. It now removes only what the folders' manifests list (or, without one, racks with no plugin state), then the folders left empty.

## [0.2.0-alpha] - 2026-11-15

This release lets a hack show its sound engines as devices in Live, and adds clip selection to the PushHack Remote Script. Run `./scripts/install.sh` once on the computer: the new `push_hook.so` loads at the next Push3 restart, and the Remote Script needs a Live restart. **Pung** (a separate hack) is the first to use the new device layer.

### Added

- PushHack Remote Script: `arrangement.select_clip {track, start}` selects the arrangement clip on a track that starts at `start` (beats). The track becomes the selected track and the clip shows in Live's Detail view. Errors: `bad_track`, `bad_arg`, `no_clip`. For the Arrangement hack (clip selection, a first step toward editing). After the update, restart Live.
- `core/livedevice`: a hack can show its engines in Live as normal devices. Push's browser lists them, Push's device view edits them (each of the hack's banks is one of Push's "Bank" pages), the pads play them, and Live saves them with the Set. The engine runs in the hack's own process, so a crash in a hack does not take Live down. It includes the `livedevice` VST3 plugin (one binary for every hack), an example hack (`cmd/ldexample`) and a tool that restarts Live with no one at the Push (`tools/restart-live.sh`). Guide: `docs/live-devices.md`. Pung (Schwung modules on Push) is the first hack that uses it. Hacks get it with `core/v0.6.0`.
- Push Hack Home: an app with Live devices can stand in for Push's device view (`hack.json` `surface.device_view`). While one of its devices is selected and Push shows its device view, the app opens by itself and closes when you select something else. Device View in it shows Push's own device view; Mixer, Clip, Session, Add, Swap, Settings, Set, User and New close it and go on to Push; another track (the app's lower row and arrows, as on Push) keeps it open on a device of the app and closes it on any other. An app learns it stands in from `pmclient.SurfaceHandler.OnFocusInfo` (new). Switch it per app with Home's new `DEVICE` button or on the Display → Tabs page. On for an app that offers it.
- Push Hack Catalog: `push-catalog remove` also removes the Push browser entries of a hack that has Live devices (`hack.json`'s `live_devices`). It keeps the hack's plugin bundle, so Sets that use its devices still open.
- Catalog: **Net MIDI** (`rgeissen/push-hack-netmidi`, release `v0.1.1`, core `core/v0.5.6`). It puts the Push's MIDI on the network as Apple MIDI (RTP-MIDI), for an iPad, iPhone or Mac.

### Changed

- `docs/vst3-on-push3.md`: the guide now starts from Push Manager. It covers the VST3 scanning switch, where to copy `.vstpreset` files (the User Library), and how to load a plugin or a preset from the PLUGINS tab, the web Browser or `browser.load_plugin`. It also lists Shrub as a plugin that cannot load (needs glibc 2.38; Push has 2.35 on AbletonOS v4.2 with Live 13.0b25) and adds a check of the glibc version before you copy a plugin. The old `load_plugin:` text command in that guide is replaced by the JSON command.

## [0.1.24-alpha] - 2026-11-12

This release adds a VST3 scanning switch to the System tab and to the Shadow UI. It needs no reinstall. The switch restarts Live, so save your set first.

### Removed

- push-manager System tab: the **USB INPUT** checkbox. The routes `/api/input/usbhid` and `/api/input/usbhid/status` stay.

### Added

- push-manager: the **System** tab has a **VST3 PLUGINS** card with a button that turns VST3 scanning on or off (`GET` and `POST /api/vst3`). It changes `AreSystemPathsEnabled` in Live's `Preferences.cfg` and restarts the Push stack, because Live reads the flag only at start (tested on device 2026-11-09). A backup goes to `/data/push-hack/backup/Preferences.cfg.bak`. The page asks first, since the Live set is lost. Before Live stops, MIDI intercept goes off and the Shadow UI closes.
- push-manager Shadow UI: button 8 of the PLUGINS tab turns VST3 scanning on or off, with a two-press confirm that says Live restarts. It uses the same code as the web card.
- push-manager System tab: the PushHack Remote Script, VST3 Plugins and Push Hack update cards sit in three columns (one column on a narrow screen).

## [0.1.23-alpha] - 2026-11-12

This release shows the battery in Push Manager and fixes the power button. It needs no reinstall. The power-state SysEx and other device facts in the docs come from the notes of [Cardamien/push3-max-lab](https://github.com/Cardamien/push3-max-lab), checked on a Push 3.

### Fixed

- The power button did not give the surface back to Live on battery or below 100 %. push-manager matched only the exact message `3A 2A 64` (short press, supply plugged in, battery at 100 %). It now reads the press flags in the power-state SysEx, so a short or a long press works at any level, plugged in or not. One press fires once, although the flag repeats each second.

### Added

- Catalog: **Arrangement** (`federico-pepe/push-hack-arrangement`, first release `v0.0.11-alpha`). It shows the open Live Set's arrangement on the Push 3 screen. It needs the PushHack Remote Script.
- push-manager shows the battery in the Stats panel and in `/api/stats` (`battery.percent`, `battery.status`: `Charging`, `Plugged in` or `Discharging`). It listens to the power-state SysEx that Push3 already polls on the Live Port, so it sends nothing. The bar is blue, red at 10 % or less, and green at 100 %.
- `docs/push3-internals.md`: the power-state SysEx, the Push 3 command table, port 80 (Push web service), the USB interface classes, CPU and board, and the launcher log. They replace the old text that said battery was not readable. The source is the notes in [Cardamien/push3-max-lab](https://github.com/Cardamien/push3-max-lab) (`docs/push-hack-notes.md`). We checked each point on a Push 3 on 2026-11-09.
- `core/audiobus`: `LinkProbe` (`NewLinkProbe`, `Link`). A hack can ask whether push-audio-loopback runs in Link mode, for example to hide its "Create tracks" button.

## [0.1.22-alpha] - 2026-11-07

This release changes the look of the Push Hack Catalog page and adds audio inputs to `core/audiobus`. It needs no reinstall. **Audio Loopback 0.3.0-alpha** is a separate release in its own repository: it sends the audio of hacks to Live over Ableton Link Audio, so Live keeps the sound card of the Push as its output.

### Changed

- Push Hack Catalog: the page has the look of Push Manager (dark, one blue accent). A "Back" link at the top goes to Push Manager. The tab title is now "Catalog".

### Added

- push-audio-loopback (own repository): Link Audio output mode, the default. Each audio hack is its own Link channel and Live keeps the sound card of the Push as its output. The Audio page switches between Link and the Virtual Audio Interface, shows the number of Link peers, and has a matrix that connects Link channels to the inputs of hacks. See `docs/audio-bus.md`.
- `core/audiobus`: a hack can declare audio inputs (`OpenWithInputs`) and read them (`Client.Read`). The service writes audio into an input ring (`Server.Inputs`, `Input.Write`). Old clients and old servers still work. `abusrec` records an input to a WAV file. Tagged `core/v0.5.5`.
- `core/audiobus`: many hacks can play through the one loopback card. The mixer in push-audio-loopback adds the audio of all clients; Braids and MachineModule are the first clients. Tested on a Push 3. See [docs/audio-bus.md](docs/audio-bus.md). Tagged `core/v0.5.3`.
- `core/alsapcm`: `ReadHWParams` reads the format that Live negotiated on the loopback card. Tagged `core/v0.5.3`.
- `core/alsaseq`: `Push3` finds Push 3's Live Port by name and follows it when its client number moves (16 only while Push 3 is ALSA card 0; 20 when the loopback card is card 0). A hack that pinned `Push3ClientDefault` got no pad, button or encoder input in that case. `Refresh`, `Addr`, `Is` and `IsLivePort`; a hack calls `Refresh` before each subscribe attempt. Tagged `core/v0.5.4`.

## [0.1.21-alpha] - 2026-11-01

This release adds plugin folders to the PLUGINS tab and the web Browser, and a display mirror page. After the update, **restart Push3 once** to load the new `push_hook.so` (the mirror needs it). Folders need no restart: they read `/data/push-hack/plugin-folders.json` when the list refreshes.

### Fixed

- The startup starfield now shows after a boot or a Push3 restart. It used to run while the hook still ignored the display (its first 8 seconds), so you only saw the last frame, frozen. Push Manager now waits until Push3 is past that time. It needs no change to the hook. The starfield now runs 5 seconds, not 3.

### Added

- Plugin folders. The PLUGINS tab (Shadow UI) and the web Browser's Plugins view now group plugins in nested folders, so a long list is easy to browse. The folders are in `/data/push-hack/plugin-folders.json`. A plugin in no folder goes into a folder with the name of its vendor. In the web Browser you can put a plugin in a folder (**Folder...**) or take it out (**Remove**). New routes: `GET /api/live/plugin-tree`, `GET` and `PUT /api/live/plugin-folders`, `POST /api/live/plugin-folders/add` and `/remove`. `scripts/VST/make-plugin-folders.py` writes the file for the Airwindows effects from `Airwindopedia.txt`. The PushHack Remote Script does not change.
- `core/gfx/widgets`: the touch overlay that Push's own UI shows. `DrawTouchHeader` dims the whole screen and draws up to 8 columns (`HeaderCol`): the button function above the column (with an On/Off box when it is a switch), the knob name and its value. `DimImage` (the dim alone) and `DrawOnOffBox` (a rounded box, white with black text when on, white border when off) can be used alone. Only the drawing is in core. Each hack decides when the overlay shows.
- `GET /api/display/mirror`: a web page that shows what the Push screen shows now, with Live's own UI too. It draws single PNGs from `GET /api/display/mirror/frame` into a canvas. push-manager does no work for it while nobody watches, and it sends at most 15 pictures a second. The picture is scaled to 2x on the Push (1920x320) and shown at 960 CSS pixels wide, so it is sharp on a Retina display. It needs the new `push_hook.so`, which copies each outgoing frame into a new `mirror` shared-memory file. **Restart Push3 once** to load it; until then the routes return 503. The `framebuf` layout and `SHM_VERSION` are unchanged.

## [0.1.20-alpha] - 2026-10-28

This release updates the PushHack Remote Script to 0.5.0: a hack can now read and set a track's input and output routing, and create a named track with its routing in one call (`track.ensure`). After the update, **restart Live** to load it.

### Added

- PushHack Remote Script 0.5.0: `track.routing` reads a track's input and output routing (current and available, by name), and `track.set_routing` sets them (`input_type`, `input_channel`, `output_type`, `output_channel`). A hack can now assign a track's audio or MIDI input and output itself. A name Live does not offer returns `bad_routing` with the valid names. `track.ensure` finds or creates a named audio or MIDI track and sets its routing and monitoring in one call, so a hack (Braids, for example) can prepare its own track. A channel can be a list of names; the first one Live offers is used. Error replies can now carry a `data` detail.

### Changed

- The Shadow UI tab "Stats" is now "System". It shows two columns: CPU, memory, storage, battery and uptime on the left; Push Hack version, PushHack Remote Script state, network addresses and hotspot password on the right. The values refresh in the background, so the screen no longer stalls while it reads them.

### Changed

- The startup splash now shows a starfield flying past "Push Hack loaded...", with the Push Hack version in small text at the bottom. The text stays the same as before.
- Opening and closing the Shadow UI (the MIDI intercept chord and Shift + Set) no longer shows the "PUSH HACK" on-screen message first. The Shadow UI opens and closes at once.

## [0.1.19-alpha] - 2026-10-28

This release updates the PushHack Remote Script to 0.4.0, which removes the old text protocol and the old arrangement socket. After the update, **restart Live** to load it. It needs Push Manager 0.1.18-alpha or later (this release has it) and.

### Changed

- PushHack Remote Script 0.4.0 removes the old protocols: the Browser Bridge text commands on port 7704 and the old arrangement socket (`/tmp/push-hack-arrangement.sock`, TCP 7720). A client whose first byte is not `{` now gets `{"ok":false,"error":"old_protocol"}` and is closed. Push Manager, automation and the other Push hacks already use the JSON protocol. An older arrangement hack (before 0.0.9-alpha) or an older Push Manager (before 0.1.18-alpha) needs updating first.

### Fixed

- `./scripts/install.sh --dry-run` no longer stops services on the Push. The stop commands ran for real, even in a dry run (it stopped push-manager); they now print as `[dry-run]` like the other commands.

## [0.1.18-alpha] - 2026-10-28

This release updates the PushHack Remote Script to 0.3.0. After the update, **restart Live** to load it. Push Manager's System page says when a restart is needed.

### Added

- PushHack Remote Script 0.3.0: the controls of Ableton's Push 2 script that make sense for a hack. New namespaces `track` (mixer, routing, mute/solo/arm, create), `session` (the clip grid, launch, scenes, capture), `device` (parameters, selected device, rack chains, select, delete, move), `clip` (properties, loop, notes add/remove/read, quantize, crop, audio-to-MIDI conversion), `modes` (selection and views), `meters` (levels), and `debug` (read Live's API names). `notes` gains drum pads (with a `filled` filter), `pad_to_track`, Simpler slices, `set_simpler`, `slices_to_drum_rack` and `set_scale`. `transport` gains metronome, record, undo/redo, tap tempo and more. New topics `tracks`, `session`, `device`, `selection` and `meters`, with a minimum interval and a time budget so a big Set costs Live little. Reference: `docs/pushhack-remote-script.md`.

### Changed

- Push Manager talks to the PushHack Remote Script in JSON (`bridgeCall`), not the old text commands. A preset, sample or plugin load now waits for Live and reports why it failed (`no matching item in Live's browser`, `that browser item cannot be loaded`), instead of an enqueue ack. A plugin or preset name may now contain a colon.

## [0.1.17-alpha] - 2026-10-27

This release carries the PushHack Remote Script. The update installs it into Live's User Library (the whole `Remote Scripts/PushHack` folder, with a rollback). Update to 0.1.16-alpha first if you are on 0.1.15-alpha: the 0.1.15 update cannot install a folder it does not know. Then select **PushHack** in a control-surface slot in Live and restart Live. See the notes of 0.1.16-alpha for what PushHack does.

## [0.1.16-alpha] - 2026-10-27

This release teaches the update to install the PushHack Remote Script, but does not carry the script itself. The 0.1.15 update refuses a release that lists a folder it does not know. So 0.1.15 can update to this release, and the next release (0.1.17-alpha) brings the script. To get the script now, run `./scripts/install.sh`.

### Changed

- Browser Bridge is retired. Push Manager's Browser and Plugins tabs now need the PushHack Remote Script instead of the `browser-bridge` hack, and the web Browser button shows when PushHack is in the User Library. Browser Bridge is removed from the catalog, and Random Preset no longer lists it under `requires`. The old text commands still work on port 7704, so a hack that used them keeps working.

### Added

- `core/alsaseq`: `Client.Unsubscribe` drops a subscription `Subscribe` made, so a hack can stop reading a port without closing its client. (`core/v0.5.1`.)
- `PushHack` Remote Script (`remote-script/PushHack/`): one script for all hacks that need Live, to replace `PushHackBrowser` and `PushHackArrangement`. It listens on `127.0.0.1:7704`, on `/tmp/push-hack.sock`, and on the old arrangement socket (`/tmp/push-hack-arrangement.sock`, or TCP 7720 on Windows). It speaks JSON lines, with `hello`, `subscribe` and change-only events. Namespaces so far: `transport`, `browser` (load preset, sample, URI or plugin; list plugins; dump), `notes` (scale), `listen` (the Stacks listen track) and `arrangement`. The old Browser Bridge text commands and the old arrangement messages still work, so existing hacks keep running. `install.sh` copies it to Live's User Library, `uninstall.sh` removes it, and the Push Hack update replaces the whole folder (with a rollback) and tells you to restart Live. Select `PushHack` in a control-surface slot once. The System page has a PushHack card: installed and running version, a restart hint, and a Remove button for an old `PushHackBrowser` or `PushHackArrangement` (`GET /api/live/script`, `POST /api/live/script/remove-old`). Nothing removes an old script by itself. `make test-remote-script` runs its tests.

## [0.1.15-alpha] - 2026-10-20

### Added

- Push Hack can update itself. Push Manager checks GitHub once a day for a newer release, alpha and beta included, and never calls ableton.com. When one exists, a yellow bar shows on the web page and on the Shadow UI. On the Push, the 8th button under the screen is UPDATE, then OK or CANCEL. On the web, the System page has **Update now**, the two switches (automatic check, alpha and beta) and the last result. The install checks every file against the manifest, replaces push-manager, push-catalog and the display hook, and restarts the services. If the new push-manager does not answer with the new version, the old files come back. It does not change `/etc`, `hack.json`, hacks from the catalog, or Push3. See `hacks/push-manager/README.md`, "Push Hack update".
- Push Manager and Push Catalog know which Push Hack release they are from. The `VERSION` file at the repo root is the source, and the Makefiles stamp it into the binary. `push-manager -version` and `push-catalog -version` print it, and `GET /api/status` returns it as `hack_version`.
- A `v*` tag builds and publishes a Push Hack release on GitHub: a tarball with push-manager, push-catalog and `push_hook.so`, and a `manifest.json` with the SHA-256 of each file. Nothing is signed. `scripts/package-release.sh` makes the files, and `releasemeta.json` sets `needs_reinstall` for a release that changes `/etc`.
- `make test-manager` runs the tests of the off-device packages of push-manager.
- Help on its own goes back to Live from Push Hack Home or from any app. It acts when you let go of Help. This works in Stacks' listening mode too: Live sees that press as well and opens its help screen, so push-manager closes it with one more Help tap. In Live, Help is still Live's own Help. Apps must not use Help themselves.
- Holding Help for half a second opens Push Hack Home, as Shift + Help does, from Live, a tool or an app. It acts while you still hold Help. In Live you may see Live's help screen for that half second; push-manager closes it before Home opens.

### Fixed

- Push Hack Home or an app hid Push3's "shut down?" question after a press of the power button. The press shows as a SysEx on the Push's Live Port, and push-manager now gives the surface to Live when it sees it. After Cancel, Shift + Help opens Home again.

- Leaving an app for Live from its listening mode (the app has only the screen) left all of Live's LEDs dark until the next press. push-manager now repaints them on that path too.
- After push-manager restarted while Push Hack Home, an app or the Shadow UI held the buttons, the LEDs stayed as that screen left them. push-manager now repaints Live's LEDs once MIDI is up at start. Seen on device 2026-10-20.
- Opening Push Hack Home from Live showed Live's screen for a moment, then a black frame, before Home. Home's frame now goes up first.
- When an app gave the pads and buttons to Live but kept the screen (Stacks' listening mode), the app's pad colours stayed on pads that Live keeps dark, for example the out-of-key pads of a chromatic layout. push-manager now switches every LED off first, as it does when it gives the surface back to Live, and Live then repaints its own.

## [0.1.14-alpha] - 2026-10-19

### Added

- `core/pmclient`: `Client.Push` sends a frame the fastest way push-manager allows. It uses `PushFrame` for a 960x160 NRGBA image and `PushImage` for any other image. If push-manager answers 404 on `/api/display/frame` (an older release), it uses `PushImage` from then on. `PushFrame` now returns `ErrNoFrameRoute` in that case. A hack that redraws often calls `Push` and needs no version check.
- **Push Hack Harmony**, `core/harmony`: one app tells others what it plays (the key, the scale, the chord of the moment) over MIDI, so another app can follow it. A sender opens a port named `<App> Harmony`; a follower connects to every such port by itself. A chord change can be sent before it happens, counted in MIDI clock pulses, so the follower switches on the same clock. The package also names chords from plain notes and guesses the key. The format is open: [docs/harmony-sync.md](docs/harmony-sync.md). Stacks sends it. Released in `core/v0.4.0`.

### Changed

- Push Hack Home lights only the top pad row: one pad per entry, in its colour (white for the chosen one). Only those pads open an entry; the other pads stay dark. Before, every pad was lit, which read as something to play.

### Fixed

- push-manager no longer crashes when you install or remove a hack from the CATALOG tab while the Shadow UI is open. The Shadow UI drew the tab strip from a list that the catalog reload was still filling, found an empty entry and panicked. The crash left the MIDI intercept on and the screen taken, so Push froze until push-manager was restarted. The tab list is now built in full before it replaces the old one, and the drawing code works on a copy.
- Leaving Push Hack Home (or an app) for Live often left LEDs lit: the buttons and pads Home had lit, that Live holds off. push-manager now switches every LED off before it gives the surface back, as the Shadow UI does, and then Push3 repaints its own.

### Removed

- Catalog: Riffs, for now. Its repository is private, so the entry could not be installed.

## [0.1.13-alpha] - 2026-10-19

### Added

- push-manager can drive the Push screen over USB while Push3 is stopped. `POST /api/display/direct {"enabled": true}` claims the screen. From then on every frame push-manager writes (`/api/display/image`, Shadow UI, OSD) goes straight to the screen. `{"enabled": false}` releases it. Turn it off before you start Push3 again. It fails with 409 while Push3 is running. `GET /api/display/status` now also returns `direct`. This is the first part of a Mixxx mode. Tested on device.
- After an install, update or remove from push-manager's CATALOG tab, the Shadow UI tabs update right away. A new hack's tab shows up, and a removed hack's tab goes away, without closing and opening the Shadow UI.
- push-manager's CATALOG tab shows a download bar with MB done and total while it installs a hack. push-catalog serves the numbers at `GET /api/progress`.
- Catalog: Mixxx Mode (`itsrave/push-mixxx-mode`). DJ with Mixxx on the Push, with the screen driven through push-manager's direct mode above.
- `core/display`: `USB` (`OpenUSB`/`Set`/`Close`) sends frames to the screen's USB interface, and `ToWire` applies the screen's XOR pattern. Released in `core/v0.3.0`.
- **Push Hack Home**, one switcher for every hack that uses Push's screen, buttons and pads, and for the Shadow UI's tools. **Shift + Help** opens it from anywhere; **Shift + Help, Help** (hold Shift, tap Help twice) opens the superstar entry directly, and goes back to Live from inside it. Home shows eight entries a page under the top buttons, the starred ones first; the pad columns open them too. STAR stars an entry, Shift + STAR makes it the superstar; both are also on the web UI's Display → Tabs page. push-manager now owns the surface and lends it to one app at a time: while Home or an app owns it, `/api/display/mode`, `/api/midi/filter` and frames from anyone but the owning app get 409, and push-manager's own chords do nothing. An app that stops while it owns the surface gives it back to Home, which says so; pressing a stopped app starts it through push-catalog, and it opens when it connects. A hack becomes an app by declaring `"surface": {"label", "color"}` in `hack.json` and holding a session (`GET /api/surface/session`, server-sent events). `core/pmclient`: `Client.App`, `RunSurface`, `SurfaceStatus`, `SurfaceInput`, `SurfaceLeave`, `SurfaceOpen`, `HasSwitcher`. Released in `core/v0.3.0`.
- `push-catalog`: a hack that declares only `surface` gets a port, like one with `web_ui` or `shadow_ui`. push-manager lists only hacks with a port.
- `push-manager`: `/api/live/listen` turns a listen track on and off: a silent MIDI track whose input follows the selected track and whose output is a hack's port, so a hack gets the notes played on Push's pads, which no MIDI input carries. `core/pmclient`: `LiveListen`. Needs Browser Bridge 0.4 or later.
- `push-manager`: `GET /api/live/scale`, the Set's scale (the one Push's Scale button edits): root, name, intervals and Scale Mode. `core/pmclient`: `LiveScale`. Needs Browser Bridge 0.3 or later (`get_scale`).
- Support for hacks that own the whole Push surface:
  - `push-display`: buttons listed in the new `pass_cc` bitmap still reach Live while MIDI intercept is on (Play 85 and Record 86, for example). Push3's own LED writes are held back while intercept is on, so a hack keeps its pad colours.
  - `push-manager`: `/api/midi/filter` takes `pass_cc`. Enabling intercept through the API makes push-manager repaint Live's LEDs when it goes off. New `/api/display/frame` takes one raw frame: about 1 ms a frame on device, against about 11 ms for a PNG.
  - `core/display`: `EncodeFrame` (no allocation, 13 times faster than the general path) and `Shm.WriteFrame`. `ToBGR565` uses the fast path for 960x160 NRGBA images.
  - `core/pmclient`: `PushFrame`, `SetMidiFilterPass`, and `Status.Mode`. `MidiFilterStatus` tells whether push-manager has these features, so a hack can ask the user to update Push Hack instead of failing silently.
  - `core/push3`: `LEDButtons`, every button with an LED (push-manager's list plus the 8 scene buttons), and `IsRGBButton`, so a hack can set all of them.
  - `docs/push3-internals.md`: how Push3 writes LEDs, taking the surface on a button release, and restarting Push3 safely.
- `core/alsaseq`: raw MIDI support for ported tools. `EncodeMIDI` and `DecodeMIDI` turn raw MIDI bytes (notes, CC, program change, pressure, pitch bend, clock, start, continue, stop, song position) into sequencer events and back. `SendMIDI` sends raw bytes. `Subscribers` is the address for every port connected to yours. `SetName` names the client. New tests check the event layouts, the ioctl numbers, and the parser against a real capture from a Push 3 (`testdata/seq_clients_device_v323.txt`).
- `docs/push3-internals.md`: how a hack sends MIDI into Live and gets clock out of Live, tested on a Push 3. Live picks up a new port by itself, and a Sync switch in Push's MIDI settings sends clock to a hack's port.
- Catalog: Riffs, a riff generator and performance sequencer: six engines with 32 flavors write riffs over chord loops into six lanes, played from a block grid on Push's screen, pads and buttons. It opens from Push Hack Home (Shift + Help), so it needs push-manager and push-display with Push Hack Home.
- Catalog: Stacks, a chord-progression tool ported from Ableton Move. It uses Push's screen, pads and buttons, and plays into Live. It needs push-manager and push-display with pass-through buttons and raw frames.
- `catalog/PUBLISHING.md`: how to build a hack that has C code (cgo) as a static binary.
- `docs/push3-led-colors.md`: addendum on pad versus screen colors. It covers the incomplete named palette, the measured screen RGB for the 26 primary colors and the dim pad shades.
- `scripts/VST/je8086-syx-to-vstpreset.py` and `scripts/VST/dexed-syx-to-vstpreset.py` turn JE8086 performance dumps and Dexed cartridges into `.vstpreset` files, one per performance or voice. Both rebuild a preset the plugin saved byte for byte. The JE8086 converter also writes the 128 single patches with `--patch-template`. Tested on device: three JE8086 performances, three JE8086 patches and four Dexed voices sound like the originals.
- `scripts/VST/surge-fxp-to-vstpreset.py` converts Surge XT `.fxp` patches into `.vstpreset` files for the Push User Library, so the factory patches load from the PLUGINS tab. Tested on device with four factory patches; all 637 convert.
- `docs/vst3-on-push3.md` now covers plugins that need data files, with JE8086 (JP-8000 emulation) as the tested example: where the firmware goes on Push, and that the folder name is case-sensitive.

### Fixed

- `push-catalog`: an install or update could leave a hack stopped. The service's `stop` sent the signal and returned at once, so a hack that takes more than a second to exit still held its port when the new one started, and the new one quit with "address already in use". `stop` now waits for the hack to exit (up to 5 seconds, then `SIGKILL`). Found on a Push 3 with Stacks, which saves its state on exit. `--self-test` checks it. Hacks installed before this keep the old service script until they are reinstalled or updated.
- A hack's Shadow UI tab works again after the hack is removed and installed again through the catalog. The catalog gives it a new port, and the Shadow UI kept asking the old one until push-manager restarted.
- An install from push-manager's CATALOG tab no longer fails after 3 minutes. Large hacks (Mixxx Mode is about 170 MB) take longer over Wi-Fi. The limit is now 30 minutes.
- push-manager no longer interferes with another app that owns the screen in direct mode. While direct mode is on, the Shift+Set and Shift+Settings chords do nothing, and the Shadow UI does not open. Before, a chord in Mixxx mode cleared every LED, drew an OSD over Mixxx and opened the Shadow UI. Turning direct mode on also closes an open Shadow UI and turns MIDI intercept off, so Push3 gets its MIDI again after you switch back. This lets a hack's Shadow UI tab start an app that takes over the screen.
- Two hacks could react to one button combination: Riffs opened with Shift + Set, which is also push-manager's `browser_open` chord, so one press started the Shadow UI and Riffs at once, both drawing on the screen (device log, 2026-10-17). Push Hack Home (below) gives every app one way in, and push-manager's chords no longer fire while an app owns the surface.
- A hack's MIDI intercept or screen takeover could survive a power loss. `midiflt` is a file, and the hook read it as soon as Push3 started, so Live's "recover your work?" could not be answered. push-manager now clears both at its start. An earlier change also watched the power button; it did not work on device and is removed.
- MIDI intercept could do nothing at all. push-manager runs as root, and when it created `midiflt` before Push3 did, the file was `root`, mode 0644, and the hook (running as `ableton`) could not open it. push-manager now keeps the file at mode 0666, owned like its folder, and the hook retries the open every 2 seconds.
- `push-manager`: the comment on `/api/display/image` said it sets takeover mode; it does not.
- `core/alsaseq`: `EvStop` and `EvContinue` were swapped. The kernel uses 31 for Continue and 32 for Stop, so a hack that follows Live's MIDI clock read Stop as Continue. Checked against the kernel header and on a Push 3, where Live's Stop arrives as type 32. A new test keeps all event type numbers equal to the kernel's. Released in `core/v0.3.0`.
- `push-display`: the hook log (`/data/push-hack/logs/push-hook.log`) no longer grows without bound. Only Push3 logs that the hook loaded (each `amidi` or `sh` child used to add a line), only the first 3 display frames are logged, and the log moves to `push-hook.log.1` once it passes 1 MiB. Needs a rebuilt `push_hook.so`.
- `core/push3`: `ColorForIndex` returns the exact hardware color for all 128 indices. It used to return the nearest named entry below an unnamed index, which was wrong for 38 values (for example 67 gave the color of 66). A new test keeps the table equal to `docs/push3-led-colors.md`. Released in `core/v0.2.1`.
- push-manager: `POST /api/display/frame` also reaches the screen in direct mode (it only wrote shm and answered 503 before). Shift+Help and Home's pad columns do nothing while direct mode is on, so Push Hack Home cannot open over Mixxx mode.

### Changed

- `core/v0.3.0` is tagged. It holds the raw MIDI helpers in `alsaseq` (with the corrected Stop, Continue, Sensing and Song Position numbers), `display.USB`, `ToWire` and `EncodeFrame`, the `pmclient` surface and frame calls, and `push3.LEDButtons`. The consumer repos (automation, keyboard-visualizer, audio-loopback, braids, push-tethered-app) pin it.
- The VST scripts moved into `scripts/VST/`: `make-vst3-preset.py`, `vst3_params.py` and the preset template. Update any saved command to `./scripts/VST/make-vst3-preset.py`.

## [0.1.12-alpha] - 2026-10-04

### Added

- `docs/vst3-on-push3.md` now has a "Build a plugin from source (Docker)" section: a build script for plugins that have no Linux `.vst3`, or one built on a newer glibc than Push has. Tested with Dexed.

### Fixed

- After the Shadow UI closed, Push's button LEDs and pad grid stayed dark until you pressed a button. This happened after a chord exit and after a preset or plugin load. push-manager now repaints them when MIDI intercept turns off: it presses Shift, then the other pad mode and your current one, straight into Push3's MIDI input. You end up in the pad mode you were in.

## [0.1.11-alpha] - 2026-10-04

### Added

- PLUGINS tab in the Shadow UI and a Plugins view in the web Browser tab (next to All, Presets and Samples). They list the VST3 plugins Live has scanned, with their `.vstpreset` presets, and load the pick onto the selected track through Browser Bridge. After a load the Shadow UI closes, like it does for presets. New routes: `GET /api/live/plugins` and `POST /api/live/load` with `"type":"plugin"`. Needs a Browser Bridge version with `list_plugins` and `load_plugin`.
- `docs/vst3-on-push3.md` and `scripts/make-vst3-preset.py` — Live on Push 3 can load Linux VST3 instruments itself. The guide shows how to turn on VST3 scanning and make a preset file without a Mac. Tested with Surge XT; the generated preset is not yet confirmed on the device. The script can list a plugin's parameters (`--list-params`, using `scripts/vst3_params.py` run on Push) and write an encoder map (`--params`, by ID or by title). A map saved on a Mac works on Push. A `.vstpreset` in the User Library loads through Browser Bridge.
- `docs/scripts.md` — full flag reference for `discover.sh`, `install.sh`, `uninstall.sh`, and `hacks/push-display/deploy.sh`, moved out of README.md.
- `docs/adding-a-hack.md` — full walkthrough for a new hack, moved out of README.md.

### Changed

- The docs now describe the split-repo layout. Optional hacks live in their own repos and pin `core` to a tagged version (`core/vX.Y.Z`, currently `v0.2.0`) with no `replace`. Only push-manager keeps `replace ../../../core`. `docs/adding-a-hack.md`, `core/README.md`, `docs/architecture.md`, and `CLAUDE.md` changed. `CLAUDE.md` now links to `catalog/catalog.json` for the list of catalog hacks, and no longer names each hack.
- MANUAL.md now points to the [Push Hack Installer](https://github.com/federico-pepe/push-hack-installer) as the easiest way to install Push Hack.
- MANUAL.md's Browser Bridge and Automation setup steps (with screenshots) moved to their own repos: [push-hack-browser-bridge](https://github.com/federico-pepe/push-hack-browser-bridge) and [push-hack-automation](https://github.com/federico-pepe/push-hack-automation).

### Fixed

- `install.sh` no longer dies with "Permission denied" creating
  `<data-dir>/push-hack/hacks` on a freshly factory-reset device. It now
  retries the top-level `mkdir` as root and hands ownership to `ableton`
  instead of failing outright.
- `install.sh` per-hack directory ownership normalization was chowning to
  `${PUSH_USER}` instead of the fixed on-device runtime user. Running
  `install.sh --user root` (e.g. to work around the mkdir failure above)
  left hack directories `root`-owned, which broke push-display's hook:
  it runs as `ableton` and could no longer create `framebuf`/`midiflt`
  inside its own hack dir ("open failed" in `push-hook.log`). Now
  hardcoded to `ableton`, independent of which user the deploy script
  connects over SSH as.

## [0.1.10-alpha] - 2026-09-08

### Changed

- Catalog hacks no longer declare a `port` in their own `hack.json`.
  `push-catalog install` now assigns one automatically — the lowest free
  integer `>= 7711` — before the hack's service ever starts, keeping a
  reinstalled/updated hack's existing port stable. Only a hack that
  declares `web_ui` or `shadow_ui` gets one; a binary alone isn't enough
  (a background service with no HTTP surface, e.g. one that just loads a
  kernel module, is left with no `port` field). 7701-7710 is reserved
  for the framework (push-manager 7701, push-catalog 7702, Browser
  Bridge's fixed Remote Script socket 7704). This makes port collisions
  between catalog hacks structurally impossible, so Push Manager's
  port-conflict banner/log warning (`portConflicts()`/`warnPortConflicts()`
  in `ui_tabs.go`) has been removed as dead weight. See
  `catalog/schema.md`.

### Fixed

- `install.sh`'s default (deploy pre-built binaries, no `--build`) failed on
  a fresh clone: push-manager and push-catalog binaries were gitignored and
  never shipped, so the installer died with
  `Binary '<name>' not found ... Run make first.` Both binaries are now
  committed to git alongside push-display's already-tracked `push_hook.so`,
  so `./scripts/install.sh` works out of the box with no Go or Docker
  toolchain installed. `--build` still rebuilds from source for developers.
  Rebuild and recommit these binaries on release.

## [0.1.9-alpha] - 2026-09-07

### Added

- Push Manager's menu bar now lists other installed hacks. Any hack that
  declares `web_ui` (`{"label", "path"}`) next to its `port` in its own
  `hack.json` gets a header link to its UI — no push-manager code per hack.
  This is the same field Push Hack Catalog already reads for its "Open"
  links, so a hack that works there needs no change.
- A hack can now own a **Shadow UI tab** the same way, by declaring
  `shadow_ui` (`{"label", "path"}`). push-manager polls
  `http://127.0.0.1:<port><path>` for a small JSON view (title, rows,
  cursor, soft-button labels) and POSTs every press back as `{cc, value}`.
  The hack owns all the state; push-manager only draws. Not a pixel
  protocol — a PNG per frame would cost an encode plus a decode 30 times a
  second on a device whose job is not stealing CPU from Live. Contract:
  push-manager's README, "Shadow UI tabs from other hacks".
- **Display → Tabs** settings page in Push Manager's web UI. One ordered
  list drives both navigations, with two switches per entry: **Shadow**
  (a tab on Push's screen) and **Web** (a link in the menu bar). Reorder
  with ↑/↓ — not drag-and-drop, since this page gets used on a phone next
  to the hardware. Saving applies to a running Shadow UI immediately, and a
  tab that survives the change keeps its state. Persisted to
  `<hackdir>/ui_tabs.json`. New routes `GET`/`POST /api/ui/tabs`.
- Push Hack Catalog always has a menu-bar entry in Push Manager. The built-in
  **Catalog** entry carries the link itself (core hack, fixed port 7702), so
  it no longer depends on the installed copy declaring `web_ui` — an older
  build, or one installed under a different id, still gets a link. It stays
  an ordinary entry: switchable and movable like any other.
- Port-conflict reporting. Two installed hacks declaring the same `port`
  means only one of them can be running, and anything pointing at that port
  reaches the wrong hack or nothing. push-manager now flags it: a banner on
  Display → Tabs naming the port and every hack claiming it, a note on each
  affected row, and one line in `push-manager.log` at startup. The menu bar
  renders one link per port, earliest in the user's order winning. Nothing is
  probed over the network — the `hack.json` files say enough, and a liveness
  poller would be a running cost for a problem you fix once.
- Push Hack Catalog shows who maintains each hack and which repo it installs
  from: `github_repo` on the web cards (linked to `homepage`), and on the
  Shadow UI's CATALOG tab as the selected hack's breadcrumb. The author is
  dropped when it is just the repo owner again, so the common case reads as
  one thing rather than the same name twice.

### Changed

- Shadow UI tab positions are no longer hardcoded. A tab's top-strip button
  is its position in the user's resolved list, so tabs can be reordered or
  switched off — including the built-in ones. `browsePanelIdx` is gone; the
  Shift+Set chord looks the Browse tab up by id and does nothing if the user
  switched it off.
- `GET /api/hacks/installed` returns `[{id, name, port, web_ui?, shadow_ui?, enabled}]`
  instead of a bare array of ids. Breaking for anything that consumed the old
  shape; in-repo the only caller was Push Manager's own `app.js`.
- Push Manager's hardcoded `Catalog` header link is gone. The link is now
  built from push-catalog's own `hack.json`, like every other hack's.

### Fixed

- A hack disabled through Push Hack Catalog (service stopped, boot-autostart
  removed, files kept) no longer leaves a dead `web_ui` link in Push
  Manager's menu bar or a `shadow_ui` tab that never answers. Push Manager
  now checks the same boot-autostart signal Push Hack Catalog itself uses to
  report a hack as enabled/disabled, and drops a disabled hack's nav entry
  entirely; re-enabling it restores the entry with its saved order/switches.
  It also stops counting a disabled hack as a port claimant in the
  port-conflict scan.

## [0.1.8-alpha] - 2026-09-06

### Added

- Shadow UI's CATALOG tab gains an Enable/Disable soft-button (Bot3), matching
  the web UI's per-hack toggle — posts `/api/enable`/`/api/disable` for the
  selected hack. An installed-but-disabled hack now also shows a `[disabled]`
  tag in the on-device list.

### Fixed

- Shadow UI's CATALOG tab no longer shows every hack as not-installed. The
  0.1.7-alpha change to `/api/installed` (bare id list to `{id, enabled}`
  objects) broke `catalog_panel.go`'s decoder, which still expected a
  `[]string` and failed silently, leaving the installed set empty — so no
  hack ever rendered green or offered Remove/Update on-device, even though
  the web UI (already reading the object shape) was unaffected.

## [0.1.7-alpha] - 2026-09-06

### Added

- Push Hack Catalog gains Enable/Disable per installed hack: `POST
  /api/disable`/`/api/enable` stop+remove (or re-add+restart) boot-autostart
  while keeping the installed files and config, for saving CPU/RAM on a
  hack you're not using right now without a full remove+reinstall.
  `/api/installed` now reports `{id, enabled}` instead of a bare id list,
  determined by the hack's `/etc/rc*.d` boot-autostart link (number-agnostic
  glob — real hardware uses Debian-style `update-rc.d`, which picked `S20`,
  not the `S99` this script's own manual-symlink fallback assumes) rather
  than a running-process check: `push-display`'s own "service" patches
  `push3`'s init.d and exits, so it never has a pidfile to check, by
  design — found live, it reported "disabled" unconditionally under an
  earlier version of this check. Disabling any of the three base hacks
  (`push-manager`/`push-display`/`push-catalog`) is refused outright —
  also found live: disabling `push-catalog` from its own web UI kills the
  server the request came in on before it can respond, and recovery
  needed SSH, not something a phone-only user has.
- `catalog/catalog.json` gains entries for `push-audio-loopback` and
  `push-braids`, both now installable via Push Hack Catalog from their
  own repos:
  [federico-pepe/push-hack-audio-loopback](https://github.com/federico-pepe/push-hack-audio-loopback),
  [federico-pepe/push-hack-braids](https://github.com/federico-pepe/push-hack-braids)
  (renamed from `push-braids-host` when split out). `push-braids`
  declares `push-audio-loopback` as a `requires`, and both are listed as
  "(alpha)" — newer, less battle-tested than the rest of the catalog.
  `hacks/push-audio-loopback/` and `hacks/push-braids-host/` are removed
  from this monorepo — same as keyboard-visualizer/automation/browser-bridge
  before them; development now happens in the split repos directly, whose
  own history covers persistence, the on-screen I/O picker, and the DSP
  host itself.
- `core/alsapcm`: enumerates ALSA sound cards (`/proc/asound/cards`) and
  their playback-capable PCM devices, for hacks that let a user pick an
  audio output device.

### Fixed

- `push-catalog`'s `install_one` reported `"ok": false` on the HTTP API for
  a completely successful install whenever the hack had no `post_install`
  message — a `[ -n "$post_install" ] && info ...` test as the function's
  last statement, with no `post_install` set, made that test's own exit
  status (1) become the function's return value. Found live via a real
  install.

## [0.1.6-alpha] - 2026-08-30

### Added

- `push-catalog` supports non-service hacks via two new optional `hack.json`
  fields: `install_path` (copies the tarball's `remote-script/` payload
  there instead of `hacks/<id>/`, for hacks that don't fit the
  binary+service model, e.g. an Ableton Live Remote Script) and
  `post_install` (a one-time-setup hint surfaced in the install log — the
  daemon never drives Live's own UI). `push-catalog remove` now cleans up
  `install_path` too. See `catalog/schema.md`'s "Non-service hacks" section.
- `hack.json` gains an optional `web_ui` field (`{"label", "path"}`). Push
  Hack Catalog's own web UI reads it off an installed hack's `hack.json`
  (`push-catalog.sh`'s `catalog` op, alongside `installed_version`/`port`)
  and shows an "Open" link straight to that hack's UI — e.g. Automation and
  Keyboard Visualizer are now reachable with one tap from the same place
  you installed them, no need to know or type their port.
- Push Manager's web UI hides the preset Browser button when its
  dependency (`browser-bridge`) isn't installed (`GET
  /api/hacks/installed`), and the on-device Shadow UI does the same for its
  own Browse tab. Both are driven by one data-driven table
  (`ui_shadow.go`'s `panelDefs`, pairing each built-in Shadow UI tab with
  the hack id it depends on) rather than a hardcoded special case, so a
  future optional built-in tab gets the same install-gating for free — and
  both take effect live, without a push-manager restart, when the hack is
  installed/removed via the catalog.
- Push Manager's header carries a static Catalog link (port 7702 is
  hardcoded — push-catalog is a core hack, always installed alongside
  push-manager).
- Push Hack Catalog's web UI: catalog cards render in a 3-column
  responsive grid instead of a single stacked column, and Install/Update/
  Remove's shell output opens in a popup modal instead of a persistent log
  pane at the bottom of the page.

### Changed

- `browser-bridge` moved out of this monorepo into its own repo,
  [federico-pepe/push-hack-browser-bridge](https://github.com/federico-pepe/push-hack-browser-bridge),
  installable via Push Hack Catalog like Automation and Keyboard
  Visualizer — the framework's core install is now exactly three hacks
  (Push Manager, Push Display, Push Hack Catalog); everything else is
  optional.
- `stats.go`'s CPU breakdown (`watchedProcs`) now includes every currently
  installed hack with a binary, read live off each `hack.json`, instead of
  a hardcoded four-entry list (Ableton Index, Live, Push3, push-manager)
  that silently missed every hack split out of the monorepo (automation,
  keyboard-visualizer, push-catalog).

### Fixed

- Push Hack Catalog's output modal was visible on page load and couldn't
  be dismissed — `.modal-backdrop { display:flex }` (an author rule) beat
  the browser's built-in `[hidden] { display:none }` (a same-specificity
  user-agent rule always loses to an author rule). Added an explicit
  `.modal-backdrop[hidden] { display:none }` override.

## [0.1.5-alpha] - 2026-08-29

### Added

- `push-catalog install` now resolves a hack's `requires` before installing
  it: any required id that's itself a catalog entry and isn't installed yet
  is installed first (recursively); anything else named (the framework's
  own `push-manager`/`push-display`/`push-catalog`, or a hack not yet in
  the catalog) just gets a logged warning, since the daemon has nothing it
  could fetch for those.

### Changed

- `automation` moved out of this monorepo into its own repo,
  [`federico-pepe/push-hack-automation`](https://github.com/federico-pepe/push-hack-automation),
  now installed via Push Hack Catalog like Keyboard Visualizer. History
  preserved via `git subtree split`. Depends on `core` as a real tagged Go
  module (`core/v0.1.0`) instead of a relative `replace`. Port unchanged
  (7703).
- `catalog/catalog.json`: dropped `push-manager`/`push-display` from
  every entry's `requires` — they're the framework's own base install,
  assumed present, not something the catalog can install anyway. Added an
  `automation` entry (no `requires`). `random-preset` keeps `requires:
  ["browser-bridge"]` (a genuine catalog-to-catalog dependency).
- CLAUDE.md/README.md no longer describe hacks that live in their own
  repos (Automation, Keyboard Visualizer) — `catalog/catalog.json` is now
  the source of truth for what's installable and where its docs live.
- Push-manager OSD (intercept ON/OFF, browser-open chord) shown for 750ms
  instead of 2s — faster to dismiss.

## [0.1.4-alpha] - 2026-08-29

### Added

- `push-catalog` (renamed from `push-catalogue`, see below) can now detect
  when an installed hack is out of date: `/api/catalog` gains
  `installed_version` (read from the hack's locally installed `hack.json`)
  and `update_available` (true when it differs from the catalog's live
  `version`). The web UI shows an "update available" tag and swaps the
  Install button for Update; push-manager's on-device `CATALOG` tab shows an
  `[update: vX]` row and relabels its INSTALL soft-button to Update. Update
  reuses the existing install path (re-extract + restart the service) —
  no new command.

### Changed

- Renamed `push-catalogue` → `push-catalog` throughout (hack id, binary,
  service name `push-hack-catalog`, directory `hacks/push-catalog/`, the
  top-level `catalogue/` folder → `catalog/`, env vars
  `PUSH_CATALOGUE_REGISTRY`/`PUSH_CATALOGUE_LIB` →
  `PUSH_CATALOG_REGISTRY`/`PUSH_CATALOG_LIB`, web UI title "Push Hack
  Catalog"). Fixes the spelling; breaks any unit that already has
  `push-catalogue` installed — reinstall via `install.sh` or the old
  binary's own catalog UI pointed at the new registry URL.

## [0.1.3-alpha] - 2026-08-28

### Fixed

- `push-catalogue install` left the installed hack's directory owned by
  whatever uid/gid was baked into its release tarball (e.g. a CI runner's
  own uid) instead of `ableton:users` — `tar` run as root restores original
  ownership from the archive rather than defaulting to the current user.
  `uninstall.sh --purge` runs as the non-root `ableton` account (the Push
  has no sudo) and couldn't delete those directories. Now chowns the
  extracted hack dir to match `hacks/`'s own owner right after extraction,
  same convention push-manager's own runtime file writes already follow.
- push-manager's Shadow UI `CATALOG` tab (`catalogue_panel.go`) drew boxes
  in place of several characters — em dashes, an ellipsis, arrows/bullets in
  the bottom-strip hint — since `core/gfx/text` only has ASCII glyphs.
  Replaced with plain ASCII.

## [0.1.2-alpha] - 2026-08-28

### Added

- `push-catalogue` (`hacks/push-catalogue/`, formerly `push-store`):
  on-device homebrew-style installer (port 7702) for community hacks,
  browsable and installable from a phone or from push-manager's own Shadow
  UI (new `CATALOG` tab, `src/catalogue_panel.go`). Catalog lives at
  `catalogue/catalog.json`; each hack is an independent GitHub repo that
  publishes its own `release.json` + release tarball — the daemon always
  resolves the latest release live, no central hash-pinning. `GET
  /api/catalog` and the web UI also show each hack's author, live version,
  and last-updated date (from that hack's own `release.json`). See
  `catalogue/ARCHITECTURE.md` and `catalogue/PUBLISHING.md`.

### Changed

- `keyboard-visualizer` moved out of this repo to its own
  `federico-pepe/push-hack-keyboard-visualizer`, as the first hack
  published through the new push-catalogue model. History preserved via
  `git subtree split`. Depends on `core` as a real tagged Go module
  (`core/v0.1.0`) instead of a relative `replace`. Port moved 7702 → 7705
  to make room for push-catalogue at 7702 (next after push-manager).
- Ports: 7701 = push-manager, 7702 = push-catalogue, 7703 = automation,
  7704 = browser-bridge, 7705 = keyboard-visualizer (external repo).
- Renamed `push-store` → `push-catalogue` throughout (hack id, binary,
  directory, script, `PUSH_STORE_REGISTRY` → `PUSH_CATALOGUE_REGISTRY`,
  web UI title "Push Hack Catalogue").

### Fixed

- `push-catalogue`'s `--self-test` fixture path was one directory too
  shallow and always failed; also extended to exercise the release-fetch +
  tarball-extract path and the new catalog-enrichment op, not just catalog
  parsing.
- `push-catalogue`'s web UI: a hack's `requires` list rendered unescaped,
  a stored-XSS gap if a malicious catalog entry were ever merged.
- `push-catalogue`'s generated init.d service used `start-stop-daemon -b`,
  which silently drops the invoking shell's log redirection once it
  detaches on this device's busybox — a store-installed hack ran correctly
  but wrote nothing to its log file. Switched to the same `nice`-backgrounded
  pattern the framework's own `install.sh` template already uses. Found via
  an on-device install, not by reading the code.
- keyboard-visualizer's first GitHub Actions release (v0.1.0) built cgo-enabled
  and dynamically linked against the CI runner's glibc — Go only disables cgo
  automatically when cross-compiling to a *different* OS/arch than the build
  host, so a linux/amd64 runner building for linux/amd64 doesn't get that for
  free. Binary built cleanly but couldn't even exec on Push 3. Fixed with
  explicit `CGO_ENABLED=0`; documented in `catalogue/PUBLISHING.md` so future
  hack authors don't hit the same trap.

## [0.1.0-alpha] - 2026-08-26

Retroactive baseline: this is the first tagged release, covering everything
from the initial commit (2026-07-29) through the point semantic versioning
was introduced. Dates below are per-change, not per-release — there was no
prior tag to diff against.

### Added

- `keyboard-visualizer`: a Live-sourced piano keyboard hack rendered on
  Push's screen, plus a mobile web view with chord detection. Documents
  and detects its `push-manager`/`push-display` dependency.
- `core/`: extracted as a shared Go module so both this repo and
  `push-tethered-app` reuse it via a `go.mod` `replace` instead of a fork —
  `push3` (button map, LED palette, geometry, encoder math), `gfx`/`gfx/text`
  (drawing + font rendering), `display` codec, `httpx`, `hackcfg`, `sse`
  (generic broker for automation and keyboard-visualizer), `pmclient`
  (push-manager's display/tempo HTTP API), and `alsaseq` (read loop, output
  path, port enumeration, boot-settle wait).
- `core/gfx/widgets`: a shared, Shadow-UI-style component framework —
  `KVRow`, `ListView`/`RenderList`, `SoftButton` (with `.Group` and a visual
  grouping cue), `DrawPadGrid`, `DrawKnob`/`DrawKnobFull`/`DrawKnobArc`
  (plus `Knob.Color`, `Knob.Bipolar`, `Knob.ValueScale`), `DrawFader`,
  `DrawEnvelope`, `DrawMeterV`, `DrawListCols`/`DrawScrollbarH`, and
  `DrawStatusBar`. All four existing panels (Stats, Midi, File, Browser)
  were migrated onto it, replacing ad hoc per-panel drawing and
  string-matching. `core/gfx/layout` adds the 8-column grid and
  top/bottom bar content rect the design system lays out against.
  Decisions recorded as they were made in `DESIGN.md`.
- Typography: opt-in outline fonts (`text.NewFace`/`DrawWith`/`WidthWith`)
  and integer nearest-neighbor upscaling (`text.DrawScaled`/`WidthScaled`)
  alongside the original bitmap face; the basic/styled fonts were replaced
  with Tamzen (bitmap-style default) and Helvetica Neue (opt-in styled
  weights), and a Push LED palette RGBA lookup was added alongside.
- `push-manager`: a USB Input checkbox to load/unload the `usbhid` kernel
  module on demand.
- `push3-internals`: research notes from GPL source review and live SSH
  sessions on Push 3's USB architecture, including IPC socket findings.

### Fixed

- `push3.NamedColors` — every entry in the table was wrong; corrected
  against the real device.
- Push 3's touch-sensor map corrected; the jog wheel is now recognized by
  `IsEncoderCC`.
- `gfx/text` truncation now marks a cut with `"..."` instead of U+2026 —
  the bitmap face has no glyph for it and was drawing a missing-glyph box.
- `gfx/text` Face access is now serialized (`faceMu`) — concurrent renders
  from more than one caller could corrupt the shared rasterizer's internal
  buffers and crash.
- `core/display/shm.go` restricted to a `linux` build tag; display geometry
  moved to `core/display` and stale CW/CCW comments fixed.
- `install.sh` no longer depends on `jq`/`python` (pure-bash JSON handling);
  `python3` detection fixed on Windows.
- `ensureMidiFilt` no longer caches a permanent-failure result forever;
  remaining tracked `build/` binaries untracked.

### Changed

- Shadow UI and keyboard-visualizer render loops bumped to ~30fps.
- The under-screen soft-button strip widened to all 8 buttons.
- Design system visual polish: `DrawArc`/`drawLine` anti-aliased by
  default, knob stroke thickened, and widget colors resolved through
  `push3.Palette`/`ColorForIndex` (`Theme`/`groupColors`) instead of raw
  RGB literals — the same palette-invariant `push-tethered-app` later
  adopted for its own design system.

[Unreleased]: https://github.com/federico-pepe/ableton-push-hack/compare/v0.1.0-alpha...HEAD
[0.1.0-alpha]: https://github.com/federico-pepe/ableton-push-hack/releases/tag/v0.1.0-alpha
