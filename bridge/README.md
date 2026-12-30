# Our build of yabridge

[yabridge](https://github.com/robbert-vdh/yabridge) by Robbert van der Helm lets Live use Windows VST3 plugins. Each plugin runs in its own process, under Wine. Live talks to it through a library, `libyabridge-vst3.so`.

In yabridge 5.1.1, Live crashes when a plugin's process ends. In our build Live keeps running. This folder holds our patches and the scripts to build and test them. It holds no source of yabridge and no program. Push Manager installs it, together with Wine (`docs/architecture.md`, "Wine and yabridge").

## What we changed

Version: `5.1.1-SLUG-9`, with `SLUG` from `brand.env` in place of the word, from yabridge's main branch of 8 November 2026 (after the tag 5.1.1). This newer code works with Wine 9.22 and later, the tag 5.1.1 does not. The changes are of 24 to 29 December 2026.

**`patches/0001-live-through-a-lost-process.patch`**

- All calls from Live to a plugin go through one place in `Vst3PluginBridge`, which catches errors of the connection. After the first one the process counts as lost, and all later calls return at once: a failure for normal calls, silence for audio.
- Errors in callbacks from the plugin no longer end Live.
- If the process ends while the plugin loads, the plugin fails to load. Before, yabridge ended Live on purpose.
- A new instance gets a new process. The old instances stay silent until you delete them.
- yabridge sometimes took a process for dead while it was still starting, and then ended Live. Now it asks the system in a safe way.
- Programs that a plugin starts no longer keep yabridge's connections open. Before, Live could wait forever.

**`patches/0002-ignore-x11-errors.patch`**

- An X11 error (a failed drawing request, for example) no longer ends the plugin's process. The first 20 are logged.

**`patches/0003-keep-the-last-state.patch`**

Before, a Set saved after a plugin's process ended held an empty state for it, and the sound was gone from the file. Now a lost plugin gives back its last state.

- The last state is what Live got from the last `getState`, or what the plugin took in the last `setState`. The processor and the controller each have their own.
- Changes after that (a turned knob, another program) are not in it. yabridge cannot know them without asking the plugin.
- A state that a living plugin refused does not count.
- A state that Live gives to a lost plugin counts, also if the process ended inside that call. So a Set that crashes its plugin while loading keeps its sound. The call itself still fails. An empty state does not replace a kept one.
- `setComponentState` does not count: it gives the controller a copy of the processor's state, not its own.
- After a second `initialize`, the old state is gone.
- Only the bytes are kept, not the attributes of the stream.
- If there never was a state, `getState` fails.

**`patches/0004-no-editor-by-default.patch`**

Live opens the editor of each plugin on a screen that nobody sees. Some plugins freeze when it closes (see below). So plugins have no editor now: `createView` gives nothing and does not ask the plugin. `openHelp` and `openAboutBox` fail, because they open windows too. A window that a plugin opens by itself still opens.

To bring the editor back, write a `yabridge.toml` in the folder of the plugins, or in a folder above it:

```toml
["Dexed.vst3"]
editor_enabled = true
```

`["*"]` is for all plugins. yabridge reads the file when the plugin's process starts.

Push Manager writes such a file into `/data/.vst3-linked/`, for the plugins behind our live link. Live gets no editor from the link, so only the link opens one, when the page shows the plugin's window.

Plugins made with some versions of JUCE 8, such as Dexed, freeze when their editor closes. JUCE has a thread that waits for the screen with `IDXGIOutput::WaitForVBlank()`. In Wine 9.21 this function does nothing and gives an error. After an error the thread only sleeps and tries again, and never sees that it should end. JUCE waits for that thread without a limit. This also happens with plain yabridge. With the editor on, such a plugin is ended 60 s after its editor closes (next patch). Live stands still until then, and after that all its instances are silent. Since patch 22 gives the plugin that signal, this freeze was not seen again: on 2026-12-26 the test with Dexed and its editor ran without the two waits.

**`patches/0005-kill-a-frozen-plugin.patch`**

A plugin that lives but does not come back from a call made Live wait forever. Now yabridge ends the plugin's process, and all goes on as after a crash. This silences all instances of that plugin.

| Calls | Limit |
|---|---|
| Load the plugin, make an instance, `initialize`, `setState`, `getState`, `setComponentState`, `setupProcessing`, `setActive`, `setIoMode`, `notify`, `createView`, `attached`, program and unit data | 120 s, because they may read many samples from a slow card |
| Close an instance or its editor, and all other calls to an editor | 60 s, because they wait for the plugin's window thread, which may still load something |
| All other calls | 10 s |
| `process` | 10 s for one block. 60 s for the first block after a call of the first kind, because the plugin may still load in the background. 60 s in an export, because then the window thread does it |

- While a call with a longer limit runs, the time of the others does not count: they may wait for it.
- While the plugin waits for an answer of Live, the time does not count. But no single call may take more than 120 s of such time: Live may be waiting for the plugin in turn, and then nobody would ever go on.
- yabridge counts seconds with a timer and does not compare clock times. So a computer that sleeps, or a debugger that stops Live, does not end a plugin. It also does not count while the plugin's process is stopped (`SIGSTOP`, gdb). It does not notice a stop in `winedbg`.
- When a plugin freezes in `process`, all audio of Live stands still until the limit is over (up to 12 s, or 62 s for a first block). After that the plugin is silent and the rest plays on.
- To delete an instance that is frozen in `process` takes 60 s: that call waits for the frozen block, and it has the longer limit.
- When Live unloads a plugin, its process has 10 s to end.
- For plugin groups (`group` in `yabridge.toml`) only loading has a limit.

**`patches/0006-stop-waiting-for-a-plugin-that-does-not-load.patch`**

- When Wine cannot load a plugin's DLL, loading fails. Before, Live waited forever.

**`patches/0007-survive-errors-in-callbacks.patch`**

- An error in a callback of a living plugin only fails that callback. Before, all instances of the plugin went silent. This happened when a plugin asked for a new size while Live closed its editor, or changed a parameter of an instance that Live had just deleted.
- Only an error of the connection means that the process is lost.
- yabridge forgets an editor when Live deletes it. Before, it could use its memory after that.

**`patches/0008-retry-after-a-signal.patch`**

- A signal that interrupts a call no longer means that the process is lost. yabridge tries again.
- An old `errno` no longer uses up all files of Live. The library that removes yabridge's folder opened it again and again if `errno` was still `EINTR` from an earlier call.

**`patches/0009-clean-up-after-a-lost-process.patch`**

- When a process is lost, a thread of yabridge reaps it and closes its connections right away. Before, a zombie and 8 open files stayed until Live unloaded the plugin. The audio thread does not wait for this.

**`patches/0010-new-process-for-a-new-try.patch`**

- If the process ends before Live asks for the plugin's factory, the next try starts a new process. Before, the plugin stayed broken until Live unloaded it.
- `setHostContext` after a loss goes to the new process.

**`patches/0011-errors-instead-of-exceptions.patch`**

- When the system refuses a thread, a socket or shared memory, Live gets an error and does not end. If there is no memory for the audio, `setActive` fails and the plugin is silent. The next `setActive` tries again.
- A stream of Live that takes or gives fewer bytes than asked no longer ends Live.
- Some checks (`assert`) of yabridge did real work, so it could not be built without them. That work is now outside of the checks, and our build has no checks (`NDEBUG`). A failed check would end Live. yabridge's own release has them on, and so has `--plain`.
- If `/dev/shm` is full, Live can still end: the system refuses the memory only when it is used.

**`patches/0012-look-up-audio-sockets-safely.patch`**

- The audio thread finds its connection safely while Live adds or removes other instances. A connection that is not there fails one call, and the process does not count as lost. The lock is held only for the search in the list.

**`patches/0013-close-every-file-of-a-lost-process.patch`**

- After a loss, yabridge also closes the files of its network library. Only its log stays open, one file for each lost process, until Live unloads the plugin.

**`patches/0014-more-time-for-the-window-thread.patch`**

- Adds the limit of 60 s. Before, closing one instance after 10 s ended the process when another one was still busy on the window thread.

**`patches/0015-do-not-count-time-in-the-host.patch`**

- Adds the rule for time in which the plugin waits for Live.

**`patches/0016-free-only-our-own-memory.patch`**

- If the system refuses more memory for the audio, yabridge later frees only what it really has. Before, it could free memory of Live.

**`patches/0017-no-lock-while-the-host-runs.patch`**

- yabridge holds no lock of the editor while code of Live runs. Before, two threads could wait for each other forever. Only with the editor on.

**`patches/0018-errors-of-streams.patch`**

- If a stream of Live refuses the plugin's state, `getState` says so. Before, it reported success.

**`patches/0019-kill-a-plugin-frozen-in-process.patch`**

- Adds the limit for `process`. The audio thread only adds to a counter. A timer looks at the counters once a second, one for each instance.

**`patches/0020-more-time-for-the-first-block.patch`**

- Adds the 60 s for the first block after a call that loads (such as `setState` or `setActive`) of any instance of the plugin. Only the first one: a plugin that starts to load later, and then holds up a block for more than 10 s, is still ended.

**`patches/0021-do-not-wait-for-a-replaced-window.patch`**

- When Live gives an editor a new window while the plugin still waits for an answer from the old one, the plugin gets an error. Before, Live stood still for 60 s and then the plugin was ended. Only with the editor on.

**`patches/0022-send-the-refresh-signal.patch`**

- Plugins made with JUCE 9 draw only after `IDXGIOutput::WaitForVBlank` has said that the screen was refreshed. Wine does not have this function (not in 9.21, not in 11.0): it always fails, and the plugin's window stays black. When an editor opens, we put a function of our own in its place, for this process only. It answers 60 times per second. Nothing happens if the plugin does not use DXGI, or if Wine has the function.

**`patches/0023-keep-compiled-shaders.patch`**

- Wine's Direct2D compiles all of its own shaders again for each new render target or device context (`d2d_device_context_init`). Some plugins make a new one each time they draw, and their window then used 60 to 70 % of a processor core on a Push. When an editor opens, Direct2D's call of `D3DCompile` goes to a function of our own, for this process only, that keeps the results. In the test, a new render target needs 0.5 ms and not 39 ms. The plugin's own calls stay as they are. Nothing happens if the plugin does not use Direct2D.

**`patches/0025-let-silent-plugins-sleep.patch`**

- Live asks each plugin for audio all the time, also when the plugin is silent, and many plugins need as much time for silence as for sound. Now a plugin that got and made no sound for some time sleeps: yabridge gives Live silence and does not ask the plugin.
- It falls asleep after 20 s, or after the time that the plugin gives as its tail, if that is longer. Silent means: each sample that goes in is below -180 dB (the plugin can amplify it), and each one that comes out below -120 dB. A plugin that starts to sound again by itself after a gap, such as an echo, must be silent for 4 times its longest gap.
- It wakes in the same block, so nothing is lost: when a note, a sound or a changed parameter comes in, when Live starts or stops, and after each call that can change the plugin, such as `setState`. The calls that only ask are in a list (`only_asks` in `vst3.h`). A call that is not in the list wakes all instances of that plugin.
- It never sleeps while a note is held, in an export, while an editor of the plugin exists, or if its tail has no end.
- What can go wrong: a plugin plays by itself after a long silence, for example a pattern that starts in the middle of a song. For such a plugin the user turns sleep off. Then there is an empty file `awake/X.vst3`, beside the folder that yabridge's folder is in. yabridge looks for it at each `setActive`.
- Measured on a Push 3 outside of Live, for one block of 128 samples (2902 us), awake and asleep: Shrub 235 us and 12 us, Crystalline 216 and 7, TONE3000 98 and 18, Serum 2 56 and 4. The first block with a note after sleep: Shrub 336 us, Serum 2 1279 us (awake 258 and 926).

## Build

You need Docker and git.

```bash
bridge/build.sh OUT           # with our patches, into OUT/yabridge
bridge/build.sh --plain OUT   # 5.1.1 without them, to compare
```

The build runs in Ubuntu 22.04 with Wine Staging 11.0. The same source gives the same bytes. `sources.txt` has the address, commit and SHA-256 of each source. The Wine packages and their SHA-256 are in `Dockerfile`, and one SHA-256 for the list of all Ubuntu packages. The build stops if a package is not the right one, or is not there any more. The first run downloads about 1 GB and takes some minutes.

The build reads `brand.env`. The version in the programs has its `SLUG`, and the file `CHANGES` has its `NAME` and `HOME_URL`. With another name the build gives other bytes.

Always use the files of one build together: the two libraries, `yabridge-host.exe` and `yabridge-host.exe.so`. The copy of `libyabridge-chainloader-vst3.so` in each plugin's folder must be from this build too.

There is no 32-bit, VST2 or CLAP support in this build.

## Pack

```bash
bridge/pack.sh OUT FILE.tar.gz   # packs OUT/yabridge into one file
```

The same files give the same bytes, with the same version of Python and zlib. The script prints the size and the SHA-256. Push Manager takes only the file that it knows: write both numbers into `hacks/push-manager/daemon/src/winplugins/host.rs`, and change `VERSION` there. The file itself is not in this repo. Put its address into `BRIDGE_URL` in `brand.env`. Push Manager takes the name of the file from the end of this address.

Push Manager does not use the `yabridge-host.exe` of the build. This is a start script, and Push Manager writes its own.

## Test

```bash
bridge/test.sh OUT                    # all cases
bridge/test.sh OUT audio call:process # only these
VERBOSE=1 bridge/test.sh OUT child    # with the log of each failed case
BRIDGE_PLUGINS=FOLDER bridge/test.sh OUT   # also with the .vst3 bundles in FOLDER
```

`test/host.cpp` is a small VST3 host. `test/plugin.cpp` is a small Windows plugin. The host kills the plugin's process with `kill -9` at a chosen moment, makes the call, and then checks that a new instance plays. Each case runs in its own process, under Wine and a virtual screen.

| Case | What happens |
|---|---|
| `plain` | Nothing is killed |
| `call:<name>` | The process is killed just before this call |
| `all` | The process is killed, then all calls run |
| `audio` | The process is killed while audio plays. The case also measures the time of each block and counts memory requests |
| `threads` | The process is killed while several threads make calls |
| `two` | Two instances of one plugin and one of another. The other one must keep playing |
| `making`, `load:<ms>` | The process is killed while an instance is made, or while the plugin loads |
| `die:<name>` | The plugin ends its own process inside this call |
| `storm`, `resize` | The process is killed during many callbacks, or while it asks for a new size |
| `child` | The plugin started a program that lives on |
| `reload` | Loading fails, then the host tries again |
| `state:<name>` | What `getState` of a lost plugin gives, byte for byte |
| `freeze:<name>` | The plugin never comes back from this call. `freeze:exit`: its process is stopped when Live unloads it. `freeze:process`, `freeze:first`: in a later block, or in the first one after `setState`. `freeze:beside`: in `process`, while another instance plays. `freeze:callback`: the host waits for the plugin and the plugin for the host |
| `slow:<name>` | A slow plugin, a slow host, a stopped process and a sleeping computer: nothing may be killed |
| `noeditor` | The editor is off: no view, and no new window on the X server |
| `vblank` | The screen's refresh signal comes when an editor is open (`WaitForVBlank`). JUCE 9 draws only then |
| `direct2d:early`, `direct2d:late` | A new render target of Direct2D for each drawing: the picture is right and, when Direct2D was there before the editor, the target is made at least 3 times faster than without our help |
| `xerror` | 100 X11 errors in the plugin's process |
| `noload`, `missing` | The plugin's DLL refuses to load, or a DLL that it needs is not there. With `:next`: only in the process that comes after a loss |
| `factory`, `context` | The process ends before the host asks for the factory, or before it calls `setHostContext` |
| `closeresize`, `late:<name>` | The plugin asks for a new size while its editor closes, or makes a callback for something that the host has deleted |
| `closeinside` | The host changes the editor's window, or makes a second editor (`:second`), inside of a resize |
| `newframe` | The host gives the editor a new window while the plugin waits for an answer from the old one |
| `eintr`, `eintr:main` | Signals hit the audio thread or the main thread all the time |
| `eintr:unload` | `errno` is still `EINTR` when yabridge cleans up |
| `leftovers` | 7 processes are killed. No zombie, thread or shared memory may stay, and at most one file each |
| `adding` | Audio plays while the host adds and removes other instances |
| `refused:<name>` | The system refuses a thread, shared memory or a socket |
| `streams` | A stream of the host that gives only a few bytes at a time, one that is full, and one that refuses all |
| `crash` | A real crash (a bad pointer) in `process` |
| `sleep:<name>` | A silent plugin sleeps, and nobody hears it. `rest`, `note`, `input`, `turn`, `calls`, `play`: when it falls asleep and what wakes it. `held`, `echo`, `noise`, `endless`, `offline`, `window`, `awake`: when it must not sleep. `two`: another instance sleeps on. `lost`: its process ends while it sleeps |

With `--plain` most cases fail. `plain` and the `slow` cases show that the rest still works, so they pass.

The plugins in `BRIDGE_PLUGINS` run without an editor, as they do on a Push. Only `call:attached` and `plain, editor` open it.

## License

yabridge is free software under the GNU General Public License, version 3 or later. So are our patches. The build puts these files next to the programs: the license (`COPYING`), the licenses of the libraries inside them (`NOTICES`), and what we changed and where the source is (`CHANGES`). Keep them together.

Who gives this build to others must also offer its source. The source is: the sources listed in `sources.txt`, plus this folder at the same commit. A release must carry these source archives (`bridge/fetch.sh FOLDER` collects them) or link to them next to the program.
