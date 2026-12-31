# Run Linux VST3 plugins on Push 3

Live on Push 3 can load Linux VST3 plugins itself. You do not need a hack,
a virtual sound card, or MIDI routing. Tested on 2026-10-03 with Surge XT on
AbletonOS v3.23 (Live 12.4.15b5). The plugin loaded, and the pads played it
through the normal Push audio path.

The normal way to install a plugin is the **Plugins** page of Push Manager. It
needs no SSH: see [The Plugins page](#the-plugins-page). To do the same by hand,
see [Install by hand](#install-by-hand).

A hack can also bring its own sound engines into Live as VST3 devices,
without a third-party plugin: see [Live devices from hacks](live-devices.md).

**Install only plugins that you trust.** A plugin runs inside Live and can take over the whole Push. AbletonOS allows this
also without this software.

## The Plugins page

Open `http://push.local:7701` in a web browser and press **Plugins** at the top.
The page lists the plugins that are on the Push. **Add...** brings in a new one: any
plugin that you downloaded from its maker. Press a row to open it. It then shows the plugin's
preset sets.

Tested on a Push 3 Standalone (AbletonOS 3.23, Live 12.4.17, 2026-12-22): Vital and
Surge XT were installed from nothing, with one restart of Live. Live listed both
plugins and their presets. There were no audio dropouts during the installs. A preset
that was added while Live was running showed up within a few seconds. Surge XT was then
removed: Live started normally, and a preset set that the user had added stayed. Not
tested: a removal while the open Set surely uses the plugin, **Manage**, and a power cut
during a job.

### Install a plugin

1. Download the plugin from its maker's site. Press **Add...** and choose the file, or drop it
   on the page.
2. Wait. The page shows each step. **Cancel** stops the job within about a second,
   and Push Manager takes back what the job did.
3. Save your Set. Then press **Restart Live**. The open Set closes. The screen
   comes back after about 30 seconds.
4. On the Push, select a MIDI track and open **Add Device > Plugins**. The plugin is
   there, with its presets.

Push Manager loads the plugin once, outside Live. A
plugin that does not load is not installed. Each preset is also tried in the
plugin. A preset that does not load is left out, and the page says how many.

An install also turns on two things that a plugin needs to show up on Push, if
they are off:

- Push's own **Plugins** category (see [below](#pushs-own-plugins-category)). It
  shows after the next restart. It needs Push Display.
- **Racks and encoders on Push** (see [below](#encoders-without-a-rack)). It puts
  the plugin's parameters on the encoders after Live has scanned the plugin.

### Add your own files

Press **Add...** and choose files or a folder. You can also drop them on the page.

| You add | What happens |
|---|---|
| A Linux plugin: a `.vst3` folder, or a `.zip`, `.deb`, `.tar.gz`, `.tar.xz` or `.tar` file that holds one | It is checked and installed. Then press **Restart Live** |
| A Windows plugin: a `.vst3`, or an installer (`.exe` or `.msi`), also in a `.zip` | It is installed when [Windows plugins](#windows-plugins) are on. If not, the page says so |
| A Mac plugin | It is refused. The page says that Push needs the Linux version |
| `.vital`, `.vitalbank` | Presets for Vital |
| `.fxp` | Presets for Surge XT. An `.fxp` of another plugin is not known |
| `.h2p` | Presets for Diva. An `.h2p` of another u-he plugin is not known |
| `.vpreset` | Presets for Valhalla Supermassive. A `.vpreset` of another Valhalla plugin is not known |
| `.vstpreset` | Presets for the plugin that is named in the file |
| Another file | It is not used, and the page says so |

- An archive can hold plugins and presets together. An archive inside an archive is
  not opened.
- Presets go in only when their plugin is installed. It can be a plugin that you
  copied by hand. If it is missing, the page says which plugin the presets need, when
  it knows the name.
- A preset that is in the User Library already is not added again, only counted. "The same" means
  the same plugin and the same content. The name can differ.
- A plugin that is installed already does not change.

### Presets just show up

Presets need no restart. Live finds new files in the User Library while it runs.
They are under **Add Device > Plugins**, then the plugin. Push shows one long list,
so each name starts with the style: `<Style> - <Preset>`.

The files are here:

```
/data/Music/Ableton/User Library/Plugin Presets/<Plugin>/<Set>/<Style> - <Preset>.vstpreset
```

Each set has a **Remove** button in the opened row. It works at once, with no
restart. A preset that you changed stays. Presets that were in your library before
stay too. If another set on this page also counts a preset of this set, the file stays
where it is and belongs to that other set from then on.

After you remove a set that came with the plugin, the row says only **Installed**.
**Get presets** in the opened row brings the set back.

### Presets in the plugin's own browser

Live needs `.vstpreset` files, but the browser in a plugin's own window reads the maker's format. So
Push Manager also writes each new preset in that format, where the plugin looks:

| Plugin | Folder |
|---|---|
| Vital | `/data/.local/share/vital/<Set>/Presets/<Style>/` |
| Surge XT | `/data/Documents/Surge XT/Patches/<Set>/<Style>/` |
| Surge XT, when its `.deb` is added | all its data (patches, wavetables, skins; 380 MB) in `/data/.local/share/surge-xt/` |
| Valhalla Supermassive | `ProgramData/Valhalla DSP, LLC/ValhallaSupermassive/Presets/User/<Set>/` on Wine's drive C, if the installer did not bring the preset |

- They are made from the `.vstpreset` files: the sound is the same, small things in the file can differ.
- A file that is there already never changes, and Push Manager writes through no link.
- Sets from before this version get their files by themselves, five minutes or more after the Push
  was turned on, while no job runs and Live does not restart. Sets that are not on the Plugins page do
  not change.
- A preset that is there already, from you or the maker, gets no second file. Yours stays yours:
  **Remove** does not take it away.
- A file that you delete there does not come back. To get all of a set again, remove the set and add it.
- **Remove** takes the files of a set away, and the removal of a plugin all files of its sets. A file
  that you changed stays.
- Diva (`.h2p`) and other plugins get no such files. Use **Presets** in the
  [window](#a-plugins-own-window).

A window that is open shows new files only after it was opened again.

### When Live must restart

Live looks for plugins only when it starts. So these changes wait for a restart:

- a new plugin
- a plugin that replaces another copy (**Manage**)
- a plugin that you remove

Push Manager never restarts Live for this by itself. You press **Restart Live**, and
you confirm it. The open Set is lost if you did not save it. If VST3 scanning is off
and an installed plugin needs it, this restart also turns it on.

If you turn the Push off and on, Live finds a new plugin too. But a plugin that
replaces another one, or that goes away, needs **Restart Live**.

Push Manager moves plugins only while Live is stopped, for 20 seconds at most. A
plugin with no time left stays as it is, and the page says so. It changes when you
press **Restart Live** again.

### Remove a plugin

Press **Remove**. Nothing happens until you press **Restart Live**. Before that,
**Keep it** takes the removal back. If something is missing, **Keep it** asks first
and then downloads it. For a plugin with no **Keep it**, add its file again.

| At the restart | |
|---|---|
| The plugin | Goes away. If you changed its files, it stays and Push Manager does not manage it any more |
| Preset sets that came with it | Go away when Live is back. A preset that you changed stays |
| Preset sets that you added | Stay. Each has its own **Remove** |

> **Warning: choose No.** After every **Restart Live**, Live can ask to recover your
> work, because the restart stops it hard. If you saved your Set, choose **No**. If you
> removed a plugin, always choose **No**: Live can crash when it recovers a Set that
> used a plugin that is gone. A saved Set that uses the plugin opens without it.

### A plugin that you copied by hand

It shows as **Installed, copied by hand**. Push Manager does not change it and has
no **Remove** for it. You can still add presets for it.

If Push Manager can download this plugin, the row has a **Manage** button. After you
confirm, it downloads its own version. When you press **Restart Live**, that version
takes the place of yours. From then on the plugin is like one that you installed on
the page.

Your own copy is not deleted. It goes to:

```
/data/push-hack/plugins/replaced/
```

The page shows the full path. A second copy gets a number, such as
`Vital (2).vst3`. Push Manager never deletes or overwrites these copies.
To delete them, use SSH. `./scripts/uninstall.sh --purge` deletes the folder
`/data/push-hack/`, but first it moves your copies to
`/data/push-hack-replaced-plugins/` and shows the path.

#### Put your own copy back

**Remove** does not bring your copy back: it only takes Push Manager's version away.
To use your copy again, for example Vital:

1. Press **Remove** on the row, then **Restart Live**. The preset sets that came with
   Push Manager's version go too.
2. Wait until the row no longer shows **Remove**. Then move your copy back over SSH:

   ```bash
   ssh root@push.local 'mv -nT "/data/push-hack/plugins/replaced/Vital.vst3" /data/.vst3/Vital.vst3'
   ```

   If your copy has a number, give it its old name:
   `mv -nT ".../replaced/Vital (2).vst3" /data/.vst3/Vital.vst3`.
3. Turn the Push off and on, so that Live finds it. The page shows no **Restart Live**
   button for a plugin that you copied by hand.

The row then says **Installed, copied by hand** again.

### A plugin's own window

**Open window** shows a plugin's own window in the web page, on a computer or a phone. Use it to
type a serial number, to log in, or to look at the plugin's presets and settings.

1. Press **Open window** at an installed plugin. The first time in a browser, your Push shows a PIN.
2. Type the PIN in the page. Also the first time, Push Manager downloads a program of 15 MB for the
   picture, so the Push must be on the internet.
3. Use the window with the mouse, or touch it. To type, press on a text field of the plugin first.
   On a phone, use the text field below the window: **Send text**, **Enter**, **Delete**.
4. Press **Close**.

**Presets**, above the picture, lists all presets of this plugin in your User Library, with a search.
Press one, and the plugin loads it, also a plugin that has no browser. With **Edit live**, the plugin in your Set
loads it too.

With **Edit live**, and for a plugin that is in your Set, the window is the plugin's own window: the one of
the plugin that plays. What you change there is the sound, at once. The window's code runs inside Live then, as in every
other host. If a plugin's window crashes, Live ends with it: save your Set before you open the window of a plugin that
you do not know yet. The window draws fast while you use mouse or keys in it, and slowly when you do not: a value
that you change with a knob on the Push shows in the window 1 to 3 seconds later.

For a Windows plugin whose window is a web page (see below), and for a plugin that is not in your Set, the window is a second copy of the plugin. A Windows plugin that was in Live before this version of Push Manager was installed also gets a second copy, until you press **Restart Live** once. With
**Edit live** it changes the plugin in your Set too. If the plugin is not
in your Set, the changes stay in the window. What the
plugin saves on the disk, such as a preset or a serial number, is saved in the same place as from
Live. Some plugins look for it only when they load: restart Live, or load the plugin again.

**Edit live.** The window changes the plugin in your Set: a knob, a preset. This is on for every plugin that Push Manager
installed, from the **Restart Live** that brings the plugin in. A plugin that you installed with an older Push Manager gets it
at the next restart. For a plugin that you copied by hand it is off: unfold its row, turn on **Edit live** and press **Restart Live**. What you turn on the Push moves in the window too.
If the plugin is in your Set more than once, the page asks which one: the numbers follow the order in
which Live loaded them. Turn the switch off in the unfolded row and restart Live, and Live has the plugin itself again. If your Set loads another
sound while you hold a knob in the window, let it go and press it again.

When you add a plugin, Push Manager also tries it with **Edit live**. If it does not load that way, the switch is off for it, and
the page says so. "Off" stays when you remove the plugin and install it again.

A plugin with a serious error can end Live with **Edit live** where it would not without it: Live
then also does what the window asks for.

**Everybody in your network can open Push Manager, and what you type is not encrypted.** The PIN
only keeps others out of the window. Type passwords only in a network that you trust.

The window closes by itself after 15 minutes without use, 30 seconds after you leave the page, and
when the plugin crashes or needs too much memory. Live runs on.

**Windows plugins** have the button too, when Wine is set up on the Push. In the window and in Live the
plugin uses the same drive C, so a licence file, a preset or a settings file from the window is there
in Live too. What it saves in the Windows registry, for example a serial number, is there in its next
window at once. Live gets it when you press **Restart Live**: the Plugins page says so after you close the
window. The window is as large as the plugin wants it. Many Windows plugins can be made larger
at their lower right corner.

**Windows that are a web page.** Some Windows plugins draw their window with Microsoft's WebView2, which does not
run on the Push. Your browser shows that page instead, in the same place of the window. There is nothing
to turn on, and it works the same for every plugin of this kind. Only the browser that has the window can open
the page. A plugin that wants the finished picture of the page, not the page, cannot work this way: then the
window says so, and you use the knobs on the Push.

#### Sign in with a web page

Some plugins open a web page to sign in. The Push has no web browser, so the page comes to you:

1. Start the sign-in in the plugin's window. A bar above the picture shows the name of the web site.
2. Check the name. Then press **Open page**, and sign in there, in your own browser.
3. Many plugins see it by themselves after some seconds. Then you are done.

With some plugins, the browser shows an error at the end, such as "localhost refused to connect". The
sign-in worked, but its answer went to your computer, not to the Push. There are two ways:

- **Paste the address.** Copy the whole address from the address bar of the browser. It starts with
  `http://localhost:` or `http://127.0.0.1:`. Paste it in the bar above the plugin and press **Give it to the plugin**.
- **Let the installer app do it** (Mac or Windows PC, on the same computer as the browser). Before you
  press **Open page**, open the app and press **Sign in to a plugin**. The bar in the web page says when
  the app is ready. Leave the app on this page until the plugin has its answer. If the app says that
  another program uses the port, paste the address.

**The address that you paste is like a password for a short time.** Do not show it to others. Push Manager
does not write it into its log. It gives it only to the plugin of this window, and only while the plugin waits
for it.

| Does not work | |
|---|---|
| Sign-ins that end with a link such as `makername://...` | Your browser gives such a link to a program on your computer. The Push never sees it. Look for a sign-in with a code or a licence file |
| iLok | Not covered |
| Plugins that show the maker's web site inside their own window | The page is opened as above, with **Open page**. If the plugin waits to see where that page ends, it does not notice |
| Plugins that start a browser by its full path | Not covered. Nothing opens |
| Web pages that an installer opens | Not covered |

Tried only with a made-up plugin and a made-up web site, not with a real maker, and not yet on a Push.

#### What to know

Zoom, and copy and paste, do not work yet.
A window gets only the processor time that Live leaves. The graphics chip of the Push draws it if it
can. Without the chip, a plugin that draws all the time, such as Vital, moves slowly.
Tried on one Push 3 with Vital. Most checks ran in a container on a computer, with Surge XT and Vital.

### Windows plugins

Tested on one Push 3 with Valhalla Supermassive.

Push can also run 64-bit VST3 plugins made for Windows, with Wine and yabridge. This is off at first.

1. At the end of the Plugins page, under **Windows plugins**, press **Turn on**. It downloads about 270 MB
   from `winehq.org`, `launchpad.net`, `github.com` and our own address, and needs 2.6 GB on the Push.
2. Press **Add...** and choose the maker's Windows download: a
   `.vst3`, or an installer (`.exe` or `.msi`), also in a `.zip`. Its presets come too, if Push Manager
   can read them.
3. Press **Restart Live**.

An installer is a program, and it runs on your Push. Add only files from the maker's own site.

Many Windows plugins draw their window with Direct3D. For them, **Turn on** also brings a Vulkan
driver for the graphics chip of the Push, and DXVK, which draws Direct3D with it. Push Manager asks
the driver at each of its starts. If the driver does not answer, plugins draw as before. If you
turned Windows plugins on with an older version, the page says "Wine needs an update": press
**Update** to get both. Seen on a Push 3 with Serum 2.

Push Manager first runs an installer without its window. If that is not possible, or if it brings no
VST3 plugin, the page says **This installer needs you**:

1. Press **Open it**. The installer's window opens in the page. The first time, the Push shows a PIN.
2. Click through it. Keep the folders that it offers, and choose VST3 if it asks.
3. When it ends, Push Manager looks for new VST3 plugins. If it does not end by itself, press **Done**.

**Close** leaves the installer open, and **Open it** brings you back. **Cancel** on the Plugins page ends
it. It also ends when nobody uses it for 15 minutes, when you restart Live, and when less than 1.5 GB is
free on the Push.

If you cancel an installer, if it fails, or if it brings no plugin, its VST3 plugins go, and the page shows
what else it made, with the folders and their size. **Delete...** removes them,
**Keep** forgets the list. Only files and folders that are new since the installer started are in it. But
look at the names: a plugin that runs in Live can make a folder at the same time. The list also goes when
the next installer brings a plugin, because that one can need the files. **Turn off and delete everything** removes the whole drive.

**Sleep when silent.** A Windows plugin that gets and makes no sound for 20 seconds sleeps, so that Push has
more power for the others. It wakes at once when you play a note, send sound into it, turn a parameter, or
start or stop Live. You do not hear this. It does not sleep while a note is held, while you
edit it in its window (**Edit live**), or while Live exports.

Some plugins start to play by themselves after a long silence, for example a pattern in the middle of
a song. If such a plugin stays silent, open its row on the Plugins page and turn off **Sleep when
silent**. Then load the Set again. Plugins made for Linux do not have this.

**Turn off** has two choices. Both work at the next **Restart Live**, and Sets that use a Windows plugin
then open without it.

- **Turn off**: the Windows plugins leave Live's folder, but stay on the Push. Turn them on again, restart
  Live, and they are back. Wine stays too.
- **Turn off and delete everything**: the plugins, the presets that came with them and Wine are deleted.
  Presets that you added stay. This also deletes the settings, licenses and presets that you saved in
  these plugins, because they are on Wine's drive.

| Does not work | |
|---|---|
| 32-bit plugins | The page says so |
| Plugins that hide a licence in Windows' own parts of the registry (`Microsoft`, `Classes`), or take one back with **Log out** | Only what a plugin adds or changes in its own part (`Software\Maker`) reaches Live |
| Plugins with iLok | Not covered |
| Installers that only download the plugin, or that need .NET or a browser window inside | Not tried. Look for the maker's full ("offline") installer, a `.zip` or a `.vst3` |
| Services and programs that an installer sets up to start with Windows | They stay on Wine's drive, and Wine can start them with the next Windows plugin. Push Manager does not look for them. **Turn off and delete everything** removes them |
| An installer that brings only VST2, AAX, CLAP or 32-bit plugins | The page says what it brought |
| **Open window** and **Edit live** | Work too. The window has its own copy of the Windows registry: a serial number that a plugin keeps there works in its next window at once, and in Live after **Restart Live** |
| Your own yabridge beside it | Take it away first: there can be only one |

If the page says "Wine is damaged", press **Repair**. If it says "Wine needs an update", press **Update**: this version of Push Manager needs another Wine or another bridge than the one on your Push. Nothing is broken, and your Windows drive stays. Until then, no Windows plugin that waits goes in.

### If you uninstall this software

`./scripts/uninstall.sh` leaves the plugins in `/data/.vst3/` and all presets in the User
Library. Live can still use them. To remove them too, use the page before you uninstall.

### Limits

- Free space: 3 GB on `/data` before a job starts, and again before each big step.
- Size: there is no fixed limit. An upload can use all free space but the last 3 GB, and
  what an archive unpacks all but the last 1 GB. A ZIP needs room for itself and for the files in it, and for a
  short time a second copy of the plugin. Nothing is loaded into memory: all of it goes to
  the disk piece by piece.
- One upload: 20,000 files at most. It ends after 6 hours, or after 1 minute with no data.
- All archives of one job: 20,000 files at most when unpacked. One archive has 30 minutes.
- While Live is stopped for a restart, there are 20 seconds to check the plugins that wait. A
  `.vst3` of about 9 GB or more can be too large for that. It then stays as it was, and the
  page says so. The samples that an installer puts on the Windows drive do not count.
- One job at a time. No restart of Live during a job.
- An archive with a link, a password, or a path that leaves its folder is refused. A
  `.deb` must hold `data.tar`, `data.tar.gz` or `data.tar.xz`.
- One preset file: 64 MB at most. One `.vitalbank`: 5,000 files at most.
- The plugin must work with glibc 2.35 (see [Tested plugins](#tested-plugins)).
- Push Manager does not look for newer versions of a plugin.
- A plugin that needs a licence or data files gets only its `.vst3`. Copy the rest
  yourself: see [Plugins that need data files](#plugins-that-need-data-files) and
  [Diva](#diva-u-he).

### If something goes wrong

| The page says | What to do |
|---|---|
| Installed, some presets missing | Open the row and press **Get presets** |
| Its files are gone | Somebody deleted the plugin by hand. Install it again or add its file again, or press **Remove** |
| ... could not be replaced: the new files are gone. Install it again. | Press **Install** or **Manage** if the row has it. If not, press **Remove**, then **Keep it**: this downloads the plugin again |
| Plugins are switched off in Live | VST3 scanning is off. The page says what turns it on |
| Live could not be started again | Wait a minute and load the page again: if Live came late, the message is gone. If not, turn the Push off and on |
| Live could not be stopped, so no plugin changed | Wait a minute: Live may still come back. Press **Restart Live** again. If it says the same, turn the Push off and on, then press it again |
| Live could not be restarted safely, so nothing was changed | Live still runs. Press the button again. If it says the same, the disk of the Push can be full: delete something, or turn the Push off and on |
| ... could not be read, so it did not change. Press Restart Live again. | The disk gave an error for a file of this plugin. Nothing was changed. Press **Restart Live** again. If it says the same, remove the plugin and install it again |
| Push Manager is starting this part again | Wait a moment and press the button again. Nothing was changed. After **Add...**, add the files again |
| Push Manager is still starting | Wait a minute. If Push Manager was stopped while Live was off, it brings Live back first |
| Plugin scanning could not be switched on | Turn on **Scanning** under **VST3 Plugins** in **System**. The page gives the reason |

**Live does not come up after an install.** Push Manager runs without Live, so the page
still works. Open it on your computer, press **Remove** on the new plugin, then **Restart
Live**.

## What works and what is not tested

| Item | Status |
|------|--------|
| Linux VST3 instrument scanned and loaded | Works (Surge XT) |
| Plugin plays from the pads | Works |
| Preset made on a Mac, copied to Push | Works |
| `.vstpreset` in the User Library, loaded through PushHack | Works (Surge XT) |
| `.vstpreset` in the User Library, in Push's own **Plugins** category | Works (Vital, 245 presets) |
| `.adg` preset made by `make-vst3-preset.py` (no Mac) | Written, **not yet confirmed on the device** |
| Parameters on the encoders, from a preset with a saved map (`.adg` made on a Mac) | Works |
| Parameters on the encoders without a saved map | Works with the switch **Racks and encoders on Push** (Valhalla Supermassive, Vital). See [Encoders without a rack](#encoders-without-a-rack). Without the switch: no parameters. `-_PluginAutoPopulateThreshold=16` did not help. |
| Parameter list read from the plugin (`--list-params`) | Works on Push (Surge XT, 2855 parameters; IDs match the Mac file) |
| Parameter map written by `make-vst3-preset.py --params` | Same XML as the Mac file, **not yet confirmed on the device** |
| CPU load while playing | Not measured. Idle Push uses about 13% (Live) and 6% (Push3). |
| VST3 effects | Airwindows effects load and run on an audio track. Dragonfly Reverb scans. `make-vst3-preset.py` makes instruments only. |
| VST2 (`.so` files) | Does not work with the system-paths flag. See below. |

## Tested plugins

| Plugin | Result on Push |
|--------|----------------|
| Vital 1.5.5 (instrument) | The official Linux build loads and plays, with encoder pages and presets. Use 1.5.5: the 1.6.0 and 1.6.2 builds need glibc 2.38, Push has 2.35. |
| Surge XT 1.4 (instrument) | Scans, loads, plays, presets and encoder map work |
| Dragonfly Reverb 3.2.10 (Early Reflections, Hall, Plate, Room; effects) | All four scan and are listed. Load them on an **audio** track. |
| Dexed 1.0.1 (instrument) | The official Linux download does **not** load: it needs glibc 2.38 and Push has 2.35. Built from source on Ubuntu 22.04 it scans and is listed. |
| JE8086 2.2.25 by The Usual Suspects (JP-8000 emulation, instrument) | Scans, loads and plays once its firmware is in the right folder. See [Plugins that need data files](#plugins-that-need-data-files). Factory performances load as presets. |
| Airwindows effects (all 532; effects, audio) | All scan and are listed. OrbitKick, TapeDelay2 and VerbSevens load, run and sound right. See [Airwindows effects as VST3](#airwindows-effects-as-vst3). |
| Diva 1.4.8 by u-he (instrument) | Scans, loads and plays once its license file is in place. See [Diva (u-he)](#diva-u-he). |
| Shrub (Linux x86_64 download) | Does **not** load. It needs glibc 2.38. The scanner log says `version 'GLIBC_2.38' not found`. No older build and no source were available, so it cannot be fixed. |

Rule of thumb: use a plugin built on Ubuntu 22.04 (glibc 2.35) or older. The
error in `PluginScanner.txt` for a build that is too new is
`version 'GLIBC_2.38' not found`. If a plugin has no Linux x86_64 `.vst3`, or
its build is too new, build it yourself. See
[Build a plugin from source](#build-a-plugin-from-source-docker).

An update of Live or of AbletonOS does not change this. Push has glibc 2.35 on
AbletonOS v4.2 with Live 13.0b25 (checked 2026-11-14). To read the version on
your Push, run `ssh root@push.local '/lib/libc.so.6 | head -1'`.

Before you copy a plugin by hand, look at the highest glibc version that it needs. On a
Linux computer or in a container, run:

```bash
objdump -T Plugin.vst3/Contents/x86_64-linux/Plugin.so \
  | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1
```

The result must be 2.35 or lower. Push has no `ldd` and no `objdump`. The Plugins
page does this check for you: it loads the plugin once before it installs it.

## How it works

1. Live scans these folders for `.vst3` bundles: `~/.vst3`, `/usr/lib/vst3`,
   and `/usr/local/lib/vst3`. On Push, `~` for the `ableton` user is `/data`,
   so use `/data/.vst3`.
2. Scanning is **off** in Push's stock `Preferences.cfg`. The `Vst3Preferences`
   block has a flag, `AreSystemPathsEnabled`, set to 0. Live then runs
   `PluginManager: Scan start` and `Scan end` with nothing between them.
3. After you set the flag to 1, the scanner process loads each plugin and
   records it in `/data/.local/share/Ableton/Live Database/Live-plugins-1.db`.
   The scanner log is `PluginScanner.txt` in the Live config folder.
4. Push's own browser does not list plugins by default (see [Push's own Plugins
   category](#pushs-own-plugins-category)). A saved `.adg` that names the plugin
   still loads, because Live finds the plugin by its class ID.
5. Push Manager asks the PushHack Remote Script for the list of scanned plugins
   and their `.vstpreset` files. It shows them in the PLUGINS tab and in the web
   Browser, and it loads the one you choose on the selected track. The PushHack
   Remote Script must run. The System tab shows if it does.

## Install by hand

You do not need this section if you use [the Plugins page](#the-plugins-page). It is
for a plugin that the page cannot install, or if you prefer SSH.

You need SSH access as `root@push.local`, and Push must be idle.

> **Warning:** Scanning changes Live's `Preferences.cfg` and restarts Live. The
> Live set is lost, so save it first. Push Manager makes a backup of the file
> before it changes it. The steps below never write to `/opt`, `/boot`, or `/etc`.

A plugin that you copy this way shows on the Plugins page as **Installed, copied by
hand**.

### 1. Check that the plugin fits

The plugin must be a Linux x86_64 `.vst3`. The system on Push has glibc 2.35
and these libraries: libstdc++, libfreetype, libfontconfig, libX11 and
related X11 libraries. A plugin that needs a newer glibc or a library that is
not on Push will fail to scan. There is no package manager on Push.

### 2. Copy the plugin

```bash
ssh root@push.local 'mkdir -p /data/.vst3 && chown ableton:users /data/.vst3'
scp -r "Surge XT.vst3" root@push.local:/data/.vst3/
ssh root@push.local 'chown -R ableton:users /data/.vst3'
```

If scanning is on already, restart Live now. Do not delete or replace a plugin while
Live runs, and do not change a plugin that Push Manager installed: use the page for it.

### 3. Turn on VST3 scanning

The **Restart Live** button of the Plugins page turns scanning on when a plugin that Push Manager installed needs it. It does not do this for a plugin that you copied by hand.

The easy way: open the **System** tab of Push Manager and press **Turn on** in the **VST3 PLUGINS** card, or press button 8 (the last button under the screen) in the PLUGINS tab of the Shadow UI and press it again to confirm. Both do the steps below, turn on [Push's own Plugins category](#pushs-own-plugins-category), and restart the stack. The Live set is lost. To do it by hand, use the commands that follow.

Live reads the flag only at start, and a change to the file while Live runs has no effect (tested 2026-11-09). So stop the Push stack first, change the file, and start the stack again. In two tests Live did not write its own value back to the file when the stack stopped.

```bash
ssh root@push.local 'mkdir -p /data/push-hack/backup'
ssh root@push.local 'python3 - <<EOF
import glob, os, shutil
p = max(glob.glob("/data/.config/Ableton/Live */Preferences.cfg"), key=os.path.getmtime)
shutil.copy2(p, "/data/push-hack/backup/Preferences.cfg.bak")
os.system("/etc/init.d/push3 stop"); 
d = bytearray(open(p, "rb").read())
k = b"\x0fVst3Preferences"
o = d.rfind(k) + len(k)
assert d[o:o+4] in (bytes([4,0,0,0]), bytes([3,0,0,0])) and d[o+4] == 0, "unexpected layout"
d[o+4] = 1
open(p, "wb").write(d)
print("patched", p)
EOF'
ssh root@push.local '/etc/init.d/push3 start'
```

The byte after `Vst3Preferences` plus a 4-byte count is
`AreSystemPathsEnabled`. The count is the number of fields in the block: 4 in
Live 12.3 and older, 3 in Live 12.4 (tested on 12.4.17, 2026-12-22). The script
stops if the bytes are not what it expects. Push Manager also checks, for a
count of 3, that the first field Live lists for the block is
`AreSystemPathsEnabled`.

To undo this, stop the stack, copy the backup over `Preferences.cfg`, remove
`/data/.vst3`, and start the stack.

### 4. Check the scan

After about 30 seconds, look for the plugin in the PLUGINS tab of the Shadow UI
or in the **Plugins** list of the web Browser. To read the scanner log, use the
file of the newest Live version:

```bash
ssh root@push.local 'grep -A8 "VST3: found" "$(ls -d /data/.config/Ableton/Live*/ | tail -1)PluginScanner.txt"'
```

The `ls` sort is by name, so it can pick the wrong folder when a beta and a
release exist side by side. If the log has no match, list the folders with
`ls /data/.config/Ableton/` and give the folder name by hand.

You should see a line such as `VST3: found: Surge XT` with a `device-class-id`.
The `device-class-id` is the plugin's class ID. A scan failure appears as
`VST3: not a plugin` or `Failed to load`.

### 5. Make a preset

Most people can skip this step. Push's own **Plugins** category lists the plugin (see
[Push's own Plugins category](#pushs-own-plugins-category)), and so does Push Manager.
You need an `.adg` only if you want the plugin as a preset file in the User Library.
Use either way.

**Without a Mac (script):**

```bash
./scripts/VST/make-vst3-preset.py --from-device push.local --install
```

The script reads each scanned VST3 instrument from Live's plugin database,
writes one `.adg` for each, and copies them to
`/data/Music/Ableton/User Library/Presets/Instruments/VST3/`. If you know the
class ID, you can skip the device:

```bash
./scripts/VST/make-vst3-preset.py --name "Surge XT" \
    --uid abcdef01-9182-faeb-566d-624153675854
```

The preset has no saved patch. The plugin starts with its own default sound.

**With a Mac:** Install the same plugin on the Mac. Put it on an empty MIDI
track and click the save icon in the device title bar. Copy the `.adg` to the
User Library on Push. This saves the plugin's current patch too.

### 6. Load it on Push

Select the track first. A load always goes to the selected track. Use an audio
track for an effect and a MIDI track for an instrument.

**From Push Manager (no SSH):** see [Plugin presets](#plugin-presets-vstpreset)
for the PLUGINS tab and the web Browser.

**From Push's own browser:** open **Add Device > Plugins**, if [that category is
on](#pushs-own-plugins-category). For an `.adg` file, open the Browser on Push, go to User Library, then
Presets, then Instruments, and load the `.adg` preset on a MIDI track.
To see every scanned plugin there, see [Plugins in Push's own browser](#plugins-in-pushs-own-browser).

### Optional: map parameters to the encoders

The switch **Racks and encoders on Push** fills the encoders for every plugin (see
[Encoders without a rack](#encoders-without-a-rack)). Read on only if you want your own
map in an `.adg` file.

Without that switch, a plugin loaded without a saved map shows no parameters on Push's
encoders.
`-_PluginAutoPopulateThreshold=16` in `/data/settings/Options.txt` did not
change this. Live accepts the line, but it had no effect in our test.

A preset that holds a parameter map works. The map is a list of VST3
parameter IDs in the preset's `ParameterSettings` element. Push shows them in
this order, 8 per page.

1. On a Mac, load the plugin and open Configure in the device title bar.
   Click the parameters you want. Save the device as an `.adg`.
2. Copy the `.adg` to Push, as in step 5.

To make the map without a Mac, list the plugin's parameters and pick some.
The script loads the plugin on Push, reads its parameter list, and prints it.
It never opens audio and never shows a window.

```bash
./scripts/VST/make-vst3-preset.py --from-device push.local --name "Surge XT" \
    --list-params --filter cutoff
```

Then write the preset. Give each parameter as an ID or as its exact title
(case does not matter). Push shows them in this order, 8 per page:

```bash
./scripts/VST/make-vst3-preset.py --from-device push.local --name "Surge XT" --install \
    --params "A Filter 1 Cutoff,A Filter 1 Resonance,A Osc 1 Pitch"
```

Parameters that are a list of choices (`list` in the output) are written as
`PluginEnumParameter`. All others are `PluginFloatParameter`. Add `:enum` to
an ID to force the list type. Without Push, give IDs and `--uid` by hand and
no titles.

## The preset file

An `.adg` is gzip-compressed XML. The plugin is a `Vst3Preset` element
inside an instrument rack:

- `Uid` has `Fields.0` to `Fields.3`. These are the class ID's 16 bytes, read
  as four big-endian signed 32-bit integers. For
  `abcdef01-9182-faeb-566d-624153675854`, `Fields.0` is `0xABCDEF01`, which is
  `-1412567295`.
- `DeviceType` is `1` for an instrument.
- `Name` is the display name.
- `ProcessorState` is the saved patch. The generated preset leaves it empty.
- `ParameterSettings` is the encoder map. It has one `PluginParameterSettings`
  per parameter, with `Index`, `VisualIndex` and `ParameterId`.
- The file reference has a Mac path when saved on a Mac. Push ignores it.

The template is `scripts/VST/templates/vst3-instrument.adg.xml`. The schema is
in `/opt/push3/products/live/Live/AppLive/Resources/Schema/` on Push
(`Vst3PluginInfo`, `Vst3Preset`, `PluginDevice`).

## Airwindows effects as VST3

Airwindows publishes its Linux plugins only as VST2 (`.so`), which Push does not
load. Its only official VST3 is "Airwindows Consolidated", one plugin with a screen
that Push cannot show. So we build one VST3 for each effect.

Tested on 2026-11-01 (AbletonOS v3.23, Live 12.4.15b7). The build project is
outside this repository: `~/Developer/airwindows-vst3` (README.md and CLAUDE.md
there). How it works:

- A small stand-in for Steinberg's VST2 `audioeffectx.h` lets the Airwindows code
  compile unchanged. One generic VST3 wrapper (VST3 SDK 3.8.0, MIT licence) runs
  each effect. Parameters are the Airwindows parameters, 0 to 1.
- The build runs in an Ubuntu 22.04 container. The result needs glibc 2.34 or lower
  (Push has 2.35). The fast build is a cross build on an arm64 container: all 532
  effects build in about 2.5 minutes. An emulated x86 build gives the same result but is much
  slower.
- **Check before you install.** Steinberg's `validator` passes 532 of 532 effects
  (47 tests each). It found one bug in our wrapper (the processor did not name its
  controller class). An AddressSanitizer run found one upstream bug that matters:
  `X2Buss` writes past its arrays above 352.8 kHz. Four Console effects
  (`ConsoleHChannel`, `ConsoleHPre`, `ConsoleX2Channel`, `ConsoleX2Pre`) read
  index -1 of an array, `PunchyGuitar` can use more poles than its arrays hold, and
  `Ditherbox` reads a flag that is never set. We patched all six in our build
  (the Airwindows source is not changed), and they pass the same check and the
  validator.

Install:

```bash
cd out-all && tar -cf - Reverb.vst3 Tape.vst3 | ssh root@push.local \
    'cd /data/.vst3 && tar -xf - && chown -R ableton:users /data/.vst3'
```

One `tar` stream is more reliable than many `scp` calls (one `scp` of a 22 MB plugin
dropped the connection once). Then stop and start the Push stack. On our Push a
plain `/etc/init.d/push3 restart` did not restart Live; use `stop`, a pause, then
`start`. Live scans at start.

What we installed: first 161 effects from the Airwindopedia categories Ambience,
Amp Sims, Distortion, Effects, Lo-Fi, Reverb and Tape, then the other 371 (all 532).
They appear in `PluginScanner.txt` as `device:vst3:audiofx` with no error, and Live
ran without a crash. Live scans 50 plugins and restarts the scanner, so the full
scan took 8 passes, about 15 seconds. Load an effect on an **audio** track. For
parameters on the encoders, see [Encoders without a rack](#encoders-without-a-rack).

Checked by ear on a Push: a sample of effects from many categories, with normal Live CPU.
Not tested: `.adg` presets with a parameter map for Airwindows effects.

## Build a plugin from source (Docker)

Many plugins ship no Linux `.vst3`, or ship one built on a new distribution.
You can build it in an Ubuntu 22.04 container. Its glibc is 2.35, the same as
Push, so the result loads. You need Docker. On an Apple Silicon Mac the
container runs as x86_64 under emulation (`--platform linux/amd64`). This is
slow: the Dexed build below took more than 20 minutes.

We tested this recipe with **Dexed 1.0.1**. Other plugins need other
packages and a different target name, so treat it as a starting point.

1. Save this as `build.sh`. Change `REPO`, `TAG` and `TARGET` for your plugin.
   JUCE plugins use the CMake target `<Name>_VST3`.

   ```bash
   set -eo pipefail
   export DEBIAN_FRONTEND=noninteractive
   REPO=https://github.com/asb2m10/dexed.git
   TAG=v1.0.1
   TARGET=Dexed_VST3
   BUNDLE=Dexed.vst3

   apt-get update -qq
   apt-get install -y -qq git cmake build-essential pkg-config \
     libasound2-dev libfreetype-dev libfontconfig1-dev libx11-dev \
     libxcursor-dev libxext-dev libxinerama-dev libxrandr-dev \
     libgl1-mesa-dev libjack-jackd2-dev libcurl4-openssl-dev ca-certificates
   git clone --depth 1 --branch "$TAG" --recurse-submodules \
     --shallow-submodules "$REPO" /src
   cd /src
   cmake -S . -B build -DCMAKE_BUILD_TYPE=Release
   # The link step can fail under a parallel build ("write jobserver: Bad
   # file descriptor"). The second, serial run only redoes the link.
   cmake --build build --target "$TARGET" -j4 || true
   cmake --build build --target "$TARGET" -j1
   cp -r "$(find build -type d -name "$BUNDLE" | head -1)" /out/
   ```

2. Run it:

   ```bash
   mkdir -p out
   docker run --rm --platform linux/amd64 \
     -v "$PWD/build.sh:/build.sh:ro" -v "$PWD/out:/out" \
     ubuntu:22.04 bash /build.sh
   ```

3. Check the result before you copy it. The highest `GLIBC_` version must be
   2.35 or lower:

   ```bash
   objdump -T out/Dexed.vst3/Contents/x86_64-linux/Dexed.so \
     | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1
   ```

4. Copy the whole `.vst3` folder to Push and restart Live, as in
   [Install by hand](#install-by-hand), step 2.

Notes:

- The `.vst3` is a folder. The file inside it,
  `Contents/x86_64-linux/<Name>.so`, is the plugin. Copy the folder, not the
  `.so`.
- The packages in step 1 are the ones JUCE needs. The JACK header
  (`libjack-jackd2-dev`) is only for compiling. The Dexed binary does not link
  against JACK.
- A plugin whose code has no Linux build at all (a Windows-only or Mac-only
  plugin) cannot be built this way.
- Check the plugin's licence before you copy a build you made to other people.

## Plugins that need data files

Some plugins need files that are not in the `.vst3`, such as a ROM or samples.
Live runs as the `ableton` user, whose home is `/data`. So a path that a
plugin's guide gives as `~/.local/share/...` is `/data/.local/share/...` on
Push. Push also has a case-sensitive file system, so the folder name must match
exactly what the plugin uses.

Tested with **JE8086**, a JP-8000 emulation. It makes no sound without the
firmware that you get from Roland (the JP-8000 update files,
`_00001.mid` to `_00008.mid`). The firmware is not part of this project and
must not be committed to the repository. Steps:

1. Copy `JE8086.vst3` to `/data/.vst3/` and restart Live, as in [Install by hand](#install-by-hand).
2. Load JE8086 once. The plugin creates
   `/data/.local/share/The Usual Suspects/JE8086/` with a `roms` folder.
3. Copy the 8 firmware files into that `roms` folder.
4. Load JE8086 again on a fresh track. The plugin reads the ROM only when it
   starts, so an instance that was loaded before you copied the files stays silent.

The plugin's guide names the folder `je8086` in lower case. On Linux the plugin
really uses `JE8086`. Files in the lower-case folder were ignored and the plugin
was silent. If a plugin is silent, look at the folders it created under
`/data/.local/share/` and `/data/.config/` to see the exact names it uses.

## Plugin presets (`.vstpreset`)

A `.vstpreset` file holds one patch for one plugin. The file starts with the
text `VST3`, a version number, and the plugin's class ID as 32 hex digits. This
ID says which plugin the file belongs to. Live reads it and lists the preset
under that plugin.

### Where to put the files

The easy way is **Add...** on [the Plugins page](#add-your-own-files). It puts the files
in the right place, tries them in the plugin, and can remove them again.

To do it by hand, copy the files into the **User Library** on Push:
`/data/Music/Ableton/User Library/`. Live indexes them in about 40 seconds with
no restart. Use a folder of your own, for example
`/data/Music/Ableton/User Library/Surge XT Factory/`. A folder keeps the files
apart from Live's own presets. Live finds the files in sub-folders too.

```bash
scp -r "My Presets" root@push.local:"/data/Music/Ableton/User Library/"
ssh root@push.local 'chown -R ableton:users "/data/Music/Ableton/User Library/My Presets"'
```

- Live must scan the plugin that the preset belongs to. Turn on VST3 scanning
  first. A preset for a plugin that Live does not scan does not load.
- The name of the file is the name of the preset in Push Manager. Two presets
  of one plugin must have different names, because Push Manager finds a preset
  by name. A script that makes many files can use `<Category> - <Patch>`.
- A file in `~/.vst3/presets/<Vendor>/<Plugin>/` was **not** indexed in our test.
  Use the User Library.
- You can make a `.vstpreset` in Live on a Mac (save the plugin's preset from
  the device). Some plugins can also export one. For a plugin that cannot, see
  [Presets for another plugin](#presets-for-another-plugin).

### Load a preset from Push Manager

Push's own browser shows the presets when the Plugins category is on (see
[Push's own Plugins category](#pushs-own-plugins-category)): **Add Device > Plugins**,
then open the plugin. Tested on 2026-12-22 with Vital and 245 presets (Live 12.4.17).
Without that category, use Push Manager. Select a track first. The plugin and its preset load
on the selected track.

**Shadow UI (on the Push):** open the **PLUGINS** tab. A plugin that has presets
shows `(N presets)` after its name.

1. Move to the plugin. Press the jog wheel or D-pad right to open it. The first
   row is `(default patch)`. The presets follow it.
2. Move to a preset. Press the jog wheel or **Load** (button 1). The preset
   loads on the selected track.
3. Press **Back** (D-pad left or button 2) to return to the plugin list.

**Load** on a plugin in the list loads the default patch at once. A plugin with
no presets also loads when you press the jog wheel. Press **Refresh** (button 3)
about 40 seconds after you copy new files.

**Another preset for a plugin that is in the Set already (on the Push):** select the
plugin in Live and open the **PRESETS** tab. It loads a preset into this plugin and
does not add a new one. The pads go on playing. It needs **Edit live** for the plugin.
See "Presets of the selected plugin" in
[hacks/push-manager/README.md](../hacks/push-manager/README.md).

**Web (`http://push.local:7701`):** open the **Browser** tool. The **Plugins**
list is above the preset rows. Each plugin has **Load**, which loads the default
patch. A plugin that has presets also has a menu with **Load preset**. Type in
the search box to find a plugin by name.

**HTTP:** `POST /api/live/load` is for Live's own presets. For a plugin, call
`GET /api/live/plugins` for the list. The PushHack Remote Script loads one with
`browser.load_plugin`:

```
-> {"id":1,"ns":"browser","cmd":"list_plugins"}
-> {"id":2,"ns":"browser","cmd":"load_plugin","plugin":"Surge XT","preset":"Surge-Bass1"}
```

An empty or missing `preset` loads the default patch. The command returns when
Live has loaded the item, or with an error such as `not_found`. See
[pushhack-remote-script.md](pushhack-remote-script.md).

Tested on 2026-11-14 (AbletonOS v3.23, Live 12.4b17). Live listed all 1877
`.vstpreset` files in the User Library, in nested folders: Dexed 1052, Surge XT
633 and JE8086 192. `load_plugin` with the plugin `Surge XT` and the preset
`Basses - Attacky` loaded the preset on an empty MIDI track. We did not test the
PLUGINS tab and the web Browser steps on this unit.

### If a preset does not show

- The plugin must be in the list. If it is not, read the scanner log
  ([step 4](#4-check-the-scan)).
- The file must have the extension `.vstpreset`, and its class ID must match the
  plugin. A preset made for another plugin or another version can be listed
  under the wrong plugin or not at all.
- The PushHack Remote Script must run. The PLUGINS tab and the web list are
  empty without it.

## Plugin folders

With 100 plugins or more, the plugin list is long. Push Manager can group plugins in
folders, in the PLUGINS tab of the Shadow UI and in the web Browser. The folders are in
the file `/data/push-hack/plugin-folders.json`. The file format and the rules are in
`hacks/push-manager/README.md`, section "Plugin folders". A plugin that is in no
folder is grouped by its vendor, so the list works with no file.

To make a file for the Airwindows effects, use the generator. It reads the category
lines of `Airwindopedia.txt` and writes one folder for each category. It keeps the
order of the file, which lists the best effects first.

```bash
./scripts/VST/make-plugin-folders.py \
    --airwindopedia ~/Developer/airwindows/Airwindopedia.txt \
    --plugins-dir ~/Developer/airwindows/plugins/LinuxVST/src \
    --out resources/VST/Airwindows/plugin-folders.json
scp resources/VST/Airwindows/plugin-folders.json root@push.local:/data/push-hack/plugin-folders.json
ssh root@push.local 'chown ableton:users /data/push-hack/plugin-folders.json'
```

The file lists all 510 effect names in 22 categories. A folder with no installed
plugin is hidden, so you can install more effects later and the folders fill. Check
the destination first: `scp` replaces a file you already made. To add folders by hand,
use **Folder...** in the web Browser, or edit the file over SSH.

## Plugins in Push's own browser

Push Manager can write one rack for every VST3 plugin Live has scanned. The racks
sit in the User Library, under `Presets/Instruments/Plugins` and
`Presets/Audio Effects/Plugins`. Each rack maps up to 64 parameters of its plugin
to the encoders, 8 per page. It skips hidden, read-only and bypass parameters, and empty slots such
as `M1: -` or `Reserved1`. A plugin with 32 parameters or fewer keeps its own order. For
a bigger one, such as a synth, Push Manager looks for the usual controls by name and
makes these pages: filter and amp envelope, oscillator 1, 2 and 3, mixer, filter envelope
and filter 2, LFO 1 and 2, glide and output. If it finds fewer than 8 controls, it uses
the plugin's first 32 parameters. A parameter that changes the preset is first, when the
plugin has one. Surge XT, Vital and Valhalla Supermassive do not have one. No plugin has an order of its own in the code.

Turn it on in the web UI: System page, VST3 PLUGINS card, **Racks and encoders on Push**.
It is off by default, also after an update. An install on the Plugins page turns it on.
When it is on, Push Manager checks Live's
plugin database every 3 seconds and updates the racks when it changed. **Rebuild**
runs it now. The racks follow `plugin-folders.json`: a plugin in a folder shows in that
folder, and a folder edit starts a run within a few seconds. Turning it off removes every file Push Manager wrote. A rack you saved there
yourself stays, also when you changed one of these racks and saved it under the same name.
The plugin then gets its own rack beside yours, as "Name (2)".

Tested on a Push 3 with AbletonOS 3.23 and Live 12.4.17 (2026-12-22), with Surge XT
1.3.4 and Surge XT Effects:

- Live's plugin database names the plugins `device:vst3:instr:<id>` and
  `device:vst3:audiofx:<id>`. Each plugin gets its rack in the right folder.
- On the Push, **Add Device > User Library > Presets > Instruments > Plugins** lists
  the rack, and it loads the plugin on the track.
- The helper that reads the plugins runs with a small environment (no
  `LD_LIBRARY_PATH`) and works.

### Push's own Plugins category

Push's Add Device list has a **Plugins** category of its own. The Push app hides it
when it runs with no Live window (`faceless`), which is always the case on the
standalone Push. The display hook can show it. It needs Push Display. These turn it on,
and it shows after the next restart of the Push app:

- an install on the Plugins page
- **Scanning**, when you turn it on in the **VST3 PLUGINS** card
- the installer app and `./scripts/install.sh`, if a plugin is in `/data/.vst3`

To turn it on by hand, make one file, then
restart the Push app and Live (the open Set is lost, so save it first):

```bash
ssh root@push.local 'touch /data/push-hack/hacks/push-display/show-plugins'
ssh root@push.local '/etc/init.d/push3 stop; sleep 2; /etc/init.d/push3 start'
```

To hide it again, delete the file and restart. The log says what happened:
`grep browser: /data/push-hack/logs/push-hook.log`. `Plugins category on` means that it
works. This line comes only after the first press of
**Add**.

Tested on Live 12.4.17 (2026-12-22): on a MIDI track, **Add Device > Plugins** lists
Surge XT and Surge XT Effects, and Surge XT loads from the list and plays.

How it works: `hacks/push-display/README.md`.

### Encoders without a rack

A plugin loaded from the Plugins category shows "No parameters mapped" unless Live has
a default parameter list for it. The switch **Racks and encoders on Push** writes that
list for every plugin, with the same parameters as the rack.
It works for a plugin you load after the file is there. A plugin that is already in
the Set does not change. Live needs no restart.

The file is the one Live on a computer writes with "Save as Default Configuration":

```
/data/Music/Ableton/User Library/Defaults/Plug-In Configurations/VST3s/<Vendor>/<Plugin>/Default.appc
```

- Live removes `GmbH`, `Ltd.`, `Inc`, `Inc.` or `LLC` from the end of the vendor name
  (with the comma before it): `Valhalla DSP, LLC` becomes the folder `Valhalla DSP`.
- Your own file always wins. To choose the parameters yourself, set the plugin up in
  Live on a computer, save its default configuration, and copy the `Default.appc` to
  the same path on the Push. The parameter IDs must be the same in both versions of the
  plugin.
- Push Manager keeps a hash of each file it wrote in
  `/data/push-hack/pluginracks/configs.json`. It changes or removes a file only when
  the hash still matches.
- Live's option `_PluginAutoPopulateThreshold=-1` in `Options.txt` does not fill the
  encoders on Push (tested 2026-12-22).

Tested on Live 12.4.17 (2026-12-22) with Valhalla Supermassive: the encoders show the
parameter names.

## Diva (u-he)

Diva 1.4.8 for Linux loads and plays on Push (glibc 2.28 at most). Tested on
2026-12-03.

- Run the plugin's `install.sh` on a computer, or copy by hand: the whole `Diva`
  folder to `/data/.u-he/Diva`, and a `.vst3` folder with the `.so` at
  `Contents/x86_64-linux/Diva.so` in `/data/.vst3`. Copy the `.so`, do not link it.
- The license is a plain text file with two lines: your name, then your serial.
  There is no newline at the end. Put it at
  `/data/.u-he/Diva/Support/com.u-he.Diva.user.txt`, owned by `ableton:users`.
  Without it, Diva plays as a demo (crackling). Load Diva on a new track after
  you copy the file: an open instance does not read it again.
- Where to get the file: the Linux plugin writes it when you enter the serial.
  Authorize Diva on a Linux computer and copy `~/.u-he/Diva/Support/com.u-he.Diva.user.txt`.
  These did **not** work on Push: the Mac file `com.u-he.Diva.plist` (in
  `/data/.u-he/` or in `Support/`), and the same two values as `KEY=value` lines
  (plain or base64). Push VST Installer writes this file too, but it did not
  run on our Mac.
- **Add...** on the Plugins page takes `.h2p` patches. The manual way is
  `scripts/VST/diva-h2p-to-vstpreset.py`. Diva keeps its
  state as the patch text with a `#pgm=<file>.h2p` first line, so the state is
  that line plus the unchanged `.h2p`. The script rebuilds a `.vstpreset` that
  Live saved, byte for byte, from its state. Class ID:
  `D39D5B69D6AF42FA1234567844695661`.

```bash
./scripts/VST/diva-h2p-to-vstpreset.py /Library/Audio/Presets/u-he/Diva \
    --out out-diva --install push.local
```

## Convert Vital presets (`.vital`) to presets

The Plugins page does this conversion for you: press **Add...** and choose the files. The
script is the manual way, from a computer.

The Linux download of Vital has no presets, and Vital has no parameter that changes the
preset. `scripts/VST/vital-to-vstpreset.py` turns `.vital` and `.vitalbank` files into
`.vstpreset` files:

```bash
./scripts/VST/vital-to-vstpreset.py "My Vital presets" --install push.local
```

They go into `Vital Presets` in the User Library, with names `<Style> - <Preset>`. The
state in the file is the preset's JSON inside a small header. The script makes the same
bytes as Vital 1.5.5 does for its own start sound. We loaded 245 presets from two free
packs into Vital on a Push, outside Live, and all of them kept their settings.

## Convert Surge XT patches (`.fxp`) to presets

The Plugins page does this conversion for you: press **Add...** and choose the files. The
script is the manual way, from a computer.

Surge XT ships its factory patches as `.fxp` files. Push can load a
`.vstpreset`, so `scripts/VST/surge-fxp-to-vstpreset.py` converts them. It needs
no Live and no Surge. We read the layout from a `.vstpreset` that Live saved for
Surge XT:

- A `.fxp` is a 60-byte `CcnK` header followed by the patch data (it starts
  with `sub3`).
- The `.vstpreset` state chunk (`Comp`) is that same patch data, then 16 zero
  bytes and the text `JUCEPrivateData`. Surge loads both with the same code.
- The rest of the `.vstpreset` is `VST3`, a version number, the plugin class
  ID, an empty `Cont` chunk, an `Info` chunk with plugin metadata, and a chunk
  list.

```bash
./scripts/VST/surge-fxp-to-vstpreset.py \
    "/Library/Application Support/Surge XT/patches_factory" \
    --out resources/VST/SurgeXT/presets --subdir "" --folders
```

`--folders` keeps the category folders (Basses, Pads ...). `--install push.local`
copies the result to the User Library on Push instead. File names are
`<Category> - <Patch>` because PushHack finds a preset by name, and two
categories can have a patch with the same name. All 637 factory patches convert.
Four of them (a bass, an FX, a pad and a polysynth) were loaded on Push and
sounded right. The factory files are an older Surge format. Surge upgrades them
when it loads them.

The recipe is specific to Surge. Another plugin has another state format. To do
the same for it, save one patch as `.vstpreset` in Live and compare its `Comp`
chunk with the plugin's own patch file.

## Convert JE8086 performances (`.syx`)

The JE8086 plugin keeps its state as MIDI System Exclusive messages: the
temporary performance, as Roland DT1 messages at address `01 00 xx xx`. A
`.syx` performance dump holds the same messages at `03 pp xx xx`.
`scripts/VST/je8086-syx-to-vstpreset.py` swaps them into a preset that the plugin
saved once:

```bash
./scripts/VST/je8086-syx-to-vstpreset.py Factory_presets.syx \
    --template Chariot.vstpreset --out resources/VST/JP8086/presets/Performances
```

What changes from the dump to the state:

- The address `03 pp xx xx` becomes `01 00 xx xx`.
- Each tone message (251 bytes) gets one extra `0x00` data byte, so it has 240
  data bytes.
- The checksum is recomputed.

Everything else (the system message, the plugin header, the trailing data) is
copied from the template. Converting the first factory performance, "Chariots",
gave a file that is byte for byte the preset the plugin saved. All 64 factory
performances convert, and three of them (Whisper, Wicked, Water Orchestra) were
loaded on Push and sound like the originals.

The factory dump has 192 entries: 64 performances and 128 single patches
(messages at `02 00 xx 00`). The plugin loads a patch into the **Upper** part of
the current performance: the performance data and the Lower tone stay as they
were, and only the tone at `01 00 40 00` changes. So a patch preset is a preset
the plugin saved after you selected a patch, with that one tone replaced. Save
one patch from the plugin as a second template (here `Split.vstpreset`) and add
`--patch-template`:

```bash
./scripts/VST/je8086-syx-to-vstpreset.py Factory_presets.syx \
    --template Chariot.vstpreset --patch-template Split.vstpreset \
    --out resources/VST/JP8086/presets
```

This writes `Performances/` (64 files) and `Patches/` (128 files). A patch tone
is converted like a performance tone (address, extra `0x00` byte, checksum). Two
patches share a name with a performance ("Feedback Lead", "Stargate"). Those two
files get a ` (patch)` suffix, because PushHack loads a preset by name.

The patch manager data at the end of the state holds an MD5 of the loaded
performance or patch: the MD5 of the dump's data bytes (each message cut to its
data, joined). The script refreshes it. The bank and program numbers next to it
are only labels of the patch manager. The script leaves them as in the template,
and they do not change the sound.

Converting "Chariots" (a performance) and "Spit'n Slide Bs" (a patch) gave files
that are byte for byte the presets the plugin saved. Three performances and
three patches were loaded on Push and sound like the originals.

## Convert Dexed cartridges (`.syx`)

A Dexed cartridge is a 32-voice DX7 dump (4,104 bytes). Dexed saves its state as
XML that holds the whole loaded cartridge and the current voice, both as JUCE
base64 text, plus the voice number:

```xml
<dexedState ... currentProgram="N" ...>
  <dexedBlob base64:sysex="4104.<cartridge>" base64:program="161.<voice>"/>
```

`scripts/VST/dexed-syx-to-vstpreset.py` makes one preset per voice: the same
cartridge, `currentProgram` set to N, and voice N unpacked from the DX7's packed
128-byte form to Dexed's 161-byte layout (the last 6 bytes are 0 in a saved
state). JUCE's base64 is the size, a dot, then 6-bit groups taken from the low
bits of each byte, with the alphabet `.A-Za-z0-9+`.

```bash
./scripts/VST/dexed-syx-to-vstpreset.py Cartridges \
    --template "Say Again.vstpreset" --out resources/VST/Dexed/presets
```

Rebuilding the template's own cartridge and voice gives the template back byte
for byte. 33 cartridges (1,056 voices) converted. Four voices (a piano, a
harpsichord, pipes and a pad) were loaded on Push and sounded right. File names
are `<Cartridge> - <slot> <voice>`, so they stay unique for PushHack.

## Presets for another plugin

The same steps work for any plugin whose patches exist as files:

1. Save one patch from the plugin as a `.vstpreset` in Live. This is the template.
2. Read its `Comp` chunk. The three container chunks (`Comp`, `Cont`, `Info`) are
   the same for every plugin, as in `vstpreset()` in the scripts.
3. Find which part of `Comp` changes with the patch, and how it relates to the
   plugin's own patch file. A second saved patch helps.
4. Write the conversion, and check that it rebuilds the template byte for byte.

## VST2

VST2 does not load. `Vst2Preferences` has the same flag as VST3, and also a
custom folder. We tested both on 2026-10-04 with a Dragonfly Reverb VST2 `.so`:

- **System paths flag only:** the scanner log shows no VST2 line at all.
- **Custom folder `/data/.vst2` plus the flag:** the log shows
  `VST2: scanning plugins in "/data/.vst2" (custom)` and then
  `VST2: finished scanning plugins`, with no `check plugin at path` line. The
  scanner listed no file in that folder. We tried the names `Name-vst.so` and
  `Name.vst`.

So Live reads the VST2 folder, but finds nothing in it. The Linux VST2 scan
may be a stub in this build. We did not find a file name that works. Use VST3.

The custom path is a string inside `Preferences.cfg`: a 4-byte length in
characters, then UTF-16LE text. It sits after the two flag bytes of
`Vst2Preferences`.

## Known limits

- macOS plugins do not load, and the Plugins page refuses them. Windows plugins need [Wine](#windows-plugins).
- A plugin's own window cannot show on the 960x160 screen.
- Plugins run inside Live, so a heavy plugin uses Live's audio CPU time.
- A Push OS update can replace `Preferences.cfg` or reset the flag. If the plugin is no
  longer scanned, turn scanning on again ([step 3](#3-turn-on-vst3-scanning)).
