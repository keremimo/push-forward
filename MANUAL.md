# Push Hack Manual

This is a simple getting started guide that explains how to install, uninstall, configure and use **Push Hack**.

Please remember that this hack is **unofficial**, and this project is <ins>**NOT**</ins> approved, endorsed or supported by Ableton. 

**Use this hack at your own risk**.

I don't provide support for this but if you need help, join the [Discord Server](https://discord.gg/8y6aYxy9nU).

## Before we start
1. The Push Hack works *only* with Push 3 Standalone.
2. Make sure that Push is updated to the latest version available. This hack has been tested on:
    * Beta release: **2.4.5b8** (aka Live 12.4.5b8)
    * Stable release: **2.4.3** (aka Live 12.4.3)
3. Push Hack's screen runs only on AbletonOS versions that it knows. Today that is 3.23. On another version the screen stays off until you say yes, see [Start without Push Hack](#start-without-push-hack).
4. Before you update the software of your Push, read [Before an AbletonOS update](#before-an-abletonos-update).

These instructions are written for users of the macOS operating system. Windows users, see the [Windows section](#windows-users) below before starting.

## Installing

You have two ways to install Push Hack:

1. Use the [Push Hack Installer](https://github.com/federico-pepe/push-hack-installer) — a cross-platform app that guides you through pairing and installation. This is the easiest option.
2. Use the included scripts, as described below.

Your computer and Push 3 Standalone must be connected to the same Wi‑Fi network. Make sure the connection is **stable** and that it doesn't drop during installation. If you're concerned about network reliability, you can enable the hotspot directly on Push from the settings and connect to it instead.

At the end of the installation, Live and the Push app restart once. Save your work first.

The Push Hack Installer does not set up the check that runs before each start (see [Start without Push Hack](#start-without-push-hack)). Use the scripts to get it.

* Go to http://push.local/pair to pair your computer with Push.
* Download the Push Hack and unzip it
* Open your Terminal (`Applications > Utilities > Terminal`)
* Go to the downloaded folder:
    
    You can type `cd ~/Downloads/push-hack` or simply `cd `(with a space at the end) and then drag and drop the unzipped folder into the Terminal and then press `ENTER`
* Now type: `./scripts/install.sh` and press `ENTER` and then follow the on-screen instructions.

If you never connected to your Push via SSH the installation script will automatically create an SSH key for you. Follow the instruction provided by the script. Make sure that you add your SSH key to http://push.local/ssh and then press `Shift`+`Select`+`Preferences` (gear icon) on your Push.

## Windows users

The install/uninstall scripts are bash scripts — they don't run in PowerShell or `cmd.exe`. Use **[Git for Windows](https://git-scm.com/download/win)**, which includes **Git Bash**.

1. Install Git for Windows (default options are fine).
2. Download the Push Hack and unzip it.
3. Open **Git Bash** (not PowerShell, not Command Prompt).
4. Go to the downloaded folder, e.g.: `cd "/c/Users/<you>/Downloads/push-hack"`
5. Run `./scripts/install.sh` and follow the on-screen instructions.

No other tools needed — the scripts don't depend on `jq`, `python`, or anything else outside Git Bash's built-in coreutils.

**Note on `python`/`python3` on Windows:** Windows ships fake `python`/`python3` stubs that just open the Microsoft Store instead of running Python, even if you don't have Python installed. If `command -v python3` seems to "find" something but it fails when run, that's why — installing `jq` sidesteps the issue entirely.

## Uninstalling

To uninstall the Push Hack, connect your computer and your Push 3 to the same WiFi network as instructed above.

Browse to the downloaded Push Hack folder and run the uninstall script:

`./scripts/uninstall.sh`

This also removes the hacks that you got from the Catalog. It does not remove the plugins that you installed on the Plugins page, or their presets. To remove them too, use the Plugins page before you uninstall.

If you want to remove ALL the data, add the --purge flag

`./scripts/uninstall.sh --purge`

This deletes the folder `/data/push-hack`. Your own plugins that Push Manager replaced (with **Manage**) are not deleted: the script moves them to `/data/push-hack-replaced-plugins` and shows the path. The installed plugins and their presets stay here too, but not the Windows plugins that you installed on the Plugins page: they cannot run without that folder.

## Updating Push Hack

**This version has no update address.** It never looks for updates and offers none. The System tab says "This build has no update address". To get a newer version, run `install.sh` from a computer. The steps below are for versions with an update address.

Push Hack can update itself. This is different from an update of Push's own software (see [Before an AbletonOS update](#before-an-abletonos-update)).

### How you know that an update exists

Push Manager asks GitHub once a day if a newer release exists. A yellow bar then shows:

- On the web page, at the bottom of every tab.
- On the Push screen, at the bottom of the Shadow UI. The bar shows only while the Shadow UI is open.

The right-most button under the screen shows UPDATE. Its light is yellow.

### Install the update from the Push

1. Open the Shadow UI.
2. Press UPDATE (the right-most button under the screen).
3. Press OK (the second button from the right) to install. Press CANCEL (the right-most button) to stop.

The right-most button opens the question and also cancels it. A double tap on that button does not install anything. The question closes by itself after 15 seconds.

### Install the update from the web page

1. Open the System tab.
2. Press **Update now**, or press **Update** in the yellow bar.
3. Confirm in the dialog.

### What happens during the update

- The screen goes dark for a few seconds. Live and the audio keep running.
- Apps that use the Push screen (for example Stacks) go back to Live.
- The web page reloads by itself when the new version runs.
- A message shows the result: "Push Hack updated to ..." or "failed and was rolled back".

If the new version does not start, Push Manager puts the old version back. The update takes about 20 seconds.

### Turn the check off, or hide the bar

Open the System tab. In the card **Push Hack update**:

- Clear **Check for updates automatically** to stop all calls to GitHub.
- Clear **Include alpha and beta releases** to see stable releases only.
- Press **Dismiss** in the yellow bar to hide it for that version. A newer release shows it again.

### When the update is not possible

- **The release is not signed by us, or is older than one your Push has seen.** Push Manager does not offer it. The card on the System tab says why. Nothing was changed. `install.sh` can still install any version.
- **"This version needs the installer on a computer".** The new version changes files that only the installer can write. The yellow bar shows this text and has no button to install. Get the new version on your computer and run `./scripts/install.sh`.
- **The release has a new display hook.** The update refuses until you restart Push. Push Manager never restarts Push itself, because that ends your Live session.
- **The display hook file changes.** Push Manager puts the new file in place. Push loads it at the next restart.

The update changes only Push Manager, Push Catalog, the display hook, the check that runs before each start, and the PushHack Remote Script. It does not change hacks that you installed from the Push Hack Catalog.

Push Hack versions that were installed before this feature do not update themselves. Install once with `install.sh`.

## Before an AbletonOS update

AbletonOS is the software of your Push. Never start an AbletonOS update while Push Hack's screen is running. The Push can freeze in the middle of the update.

You have two ways to get ready.

**The sure way: uninstall first.** We have not seen a real AbletonOS update with **Prepare for update** yet. So this is still the safest way.

1. Run `./scripts/uninstall.sh` (see [Uninstalling](#uninstalling)). The script must end with "Uninstall complete". If not, do not start the update. Do what the script says, then run it again.
2. Turn your Push off and on with its power button.
3. Start the update in Push's settings.
4. After the update, run `./scripts/install.sh`. It may ask you to trust a new key, see [After an AbletonOS update](#after-an-abletonos-update).
5. Install your hacks from the Catalog again. The uninstall removes them, and their settings can be lost.

**The short way: Prepare for update.** Before the update it needs no Terminal, but you need a phone or a computer with a browser for the check in step 5. Your hacks stay on the Push.

1. Save your work in Live.
2. In a browser, open Push Manager (`http://push.local:7701`) and go to **System**. In the box **AbletonOS update**, press **Prepare for update**, then **Continue**.
   On the Push you can do the same: press **Shift + Help**, open **System**, and press the first button under the screen (**PREPARE UPDATE**). Press it again within 8 seconds.
3. Your hacks stop now.
4. Turn your Push off and on with its power button. **Do not skip this.** Push Hack's screen is still running until you do.
5. On a phone or a computer, open Push Manager in a browser again. The yellow bar must say: "Ready for an AbletonOS update. Push Hack's screen is off." The Push itself cannot show this, because Push Hack's screen is off now.
6. Start the update in Push's settings.

If the bar says "Push Manager does not answer", wait: the page asks again by itself. Do not start the update until it says "Ready". If the bar says "Not ready", or you see an error, do not start the update. Do what the bar says. If it does not change to "Ready", use the sure way.

**You changed your mind.** Before step 4, press **Cancel**. After step 4, press **Turn it back on**, then turn your Push off and on.

If you forgot all of this and the Push froze or stays black after an update: hold the power button until the Push turns off. Wait a few seconds. Turn it on again. Then check in Push's settings that the update is installed.

## After an AbletonOS update

This is for you if you did not uninstall first. The update removes the part of Push Hack that starts it. Your Push works as Ableton made it, and the Push Manager page does not open. Your files and hacks are still on the Push.

1. Connect your computer and your Push to the same Wi-Fi.
2. Save your work in Live. Live restarts once at the end.
3. Open the Terminal, go to the Push Hack folder, and run:

   `./scripts/install.sh --repair`

The script may ask you two things:

- **"Trust the new key? [y/N]"** The Push has a new SSH key. This is normal after an update or a reset. Type `y`. If you did not update or reset your Push, type `n`: another device may be using its name. If the script then asks you to add your SSH key to the Push again, follow its steps.
- **"AbletonOS ... is new to Push Hack. Turn Push Hack's screen on anyway? [y/N]"** Nobody has tested Push Hack's screen on this version. If you type `n`, everything else comes back and the screen stays off. This is the safe answer. You can turn the screen on later in Push Manager. If a show is coming up, type `n`.

If the script says that files are missing or damaged, run `./scripts/install.sh`, then `./scripts/install.sh --repair`.

## Start without Push Hack

Push Hack checks before each start if its screen is safe to load. If it is not, your Push starts as Ableton made it. Live works. Your plugins load. Missing are Push Hack's screens on the Push (Home, System, Files and more), hacks that draw on the screen, and the **Plugins** category in **Add Device**.

### Do it yourself

Use this if the screen is frozen or something else is wrong.

1. Turn the Push on.
2. Turn it off again within one minute.
3. Do this three times in a row.

The next start is without Push Hack's screen. If the Push does not react, hold the power button until it turns off.

To get the screen back, press **Try again** in Push Manager. Then turn the Push off and on.

### When it happens by itself

- You turned the Push off within a minute of turning it on, three times in a row.
- Live or the Push app stopped several times shortly after a start. Turn the Push off and on once. That start is without the screen.
- The AbletonOS version is new to Push Hack. Today Push Hack knows version 3.23.
- You pressed **Prepare for update**.
- A part of Push Hack is missing or broken, or its notes could not be saved.

### What the messages mean

Open Push Manager in a browser. A yellow bar at the top says why the screen is off. After you press a button, turn your Push off and on with its power button.

| Message | What it means | What to do |
|---|---|---|
| "Ready for an AbletonOS update. Push Hack's screen is off." | You pressed **Prepare for update** | Do the update. Or press **Turn it back on** |
| "Not ready yet: turn your Push off and on with its power button. ..." | You pressed **Prepare for update**, and the Push was not turned off and on since. Push Hack's screen can still be running | Turn the Push off and on. Do not start the update before the bar says "Ready". Or press **Cancel** |
| "Not ready yet: the Push app does not run. ..." | The Push is still starting | Wait a moment |
| "Not ready: Push Hack cannot check if its screen is off. ..." | The check failed | Do not start the update. Use the sure way, see [Before an AbletonOS update](#before-an-abletonos-update) |
| "Live or the Push app stopped several times, so Push Hack's screen is off." | Something kept crashing, or three short starts in a row | Press **Try again**. If the bar names new plugins, you can first remove them on the **Plugins** page |
| "This AbletonOS version is new to Push Hack, so its screen is off." | Nobody has tested the screen on this version | Wait for a newer Push Hack, or press **Turn on anyway**. It counts for this one version |
| "Push Hack's screen is off: its state could not be saved. ..." | The check could not write its notes | See in **Files** if the storage is full. Free some space, then press **Try again** |
| "Push Hack's screen is off: a part of it is missing or broken. ..." | A file of Push Hack is missing or damaged | Run `./scripts/install.sh` from your computer |
| "Some or all of your hacks are still off." | **Prepare for update** did not finish, or not every hack could be turned on again. It can also stand after another message | Press **Turn hacks back on** |
| "Push Hack's screen is off (a word)." | A reason that this page does not know | Press **Try again** |

If the bar says "will be off after the next start", the screen is still on now.

If Push Manager does not open, run `./scripts/uninstall.sh` from your computer.

## Plugins

The **Plugins** page of Push Manager (`http://push.local:7701`, then **Plugins**) installs VST3 plugins and their presets on the Push.

1. Press **Install** on a plugin, or **Add...** for your own Linux plugins and preset files. Wait until it is done.
2. Save your Set, then press **Restart Live**. The open Set closes. The screen comes back after about 30 seconds. If Live asks to recover your work and you saved, choose **No**.
3. On the Push, open **Add Device > Plugins**.

Presets that you add later need no restart. To take a plugin away, press **Remove**, then **Restart Live**.

If Live does not come up after an install, the page still works: press **Remove** on the new plugin, then **Restart Live**.

### A plugin's own window

**Open window** shows the window that the plugin has on a computer: its presets, its settings, the place for its serial number. The first time in a browser, the Push shows a PIN. Type it in the web page.

- The window changes the plugin in your Set. If the plugin is not in your Set, the changes stay in the window.
- If a plugin makes trouble, unfold its row, turn off **Edit live** and press **Restart Live**. For a plugin that you copied by hand, it is off until you turn it on.
- To type, press on a text field of the plugin, then use your keyboard or the text field below the window.
- **Everybody in your network can open Push Manager, and what you type is not encrypted.** Type serial numbers and passwords only in a network that you trust.
- The first time, Push Manager downloads a program of 15 MB for it, so the Push must be on the internet.
- The window closes by itself after 15 minutes without use, or 30 seconds after you leave the page.

The full guide is in [docs/vst3-on-push3.md](docs/vst3-on-push3.md).

## Additional Set up
Some hacks required additional set up to work properly. Please follow these instructions.

### PushHack Remote Script
Push Manager's preset browser, plugin list, scale and tempo features, and several hacks, talk to Live through the **PushHack** Remote Script. It installs with Push Hack. You select it once in Live:

1. On Push, open **Settings > MIDI** (or Live's **Preferences > Link, Tempo & MIDI**).
2. In an empty slot under **Control Surface**, choose **PushHack**. Leave Input and Output set to None.
3. Restart Live.

The **System** page in Push Manager shows if PushHack is installed and running. It also lists the old **PushHackBrowser** and **PushHackArrangement** scripts if they are still there, with a Remove button for each. The old Browser Bridge hack is no longer needed.

### Automation Hack
The **Automation** hack is not installed by default — install it from the Push Hack Catalog. For the setup steps and screenshots, see its own repo: [push-hack-automation](https://github.com/federico-pepe/push-hack-automation).
