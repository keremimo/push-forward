# <!-- brand -->PushForward<!-- /brand -->: the manual

This is a simple getting started guide that explains how to install, uninstall, configure and use **<!-- brand -->PushForward<!-- /brand -->**. The rest of this manual calls it "this software".

It is based on Push Hack by Federico Pepe and contributors. Some add-ons still write "Push Hack" or "Push Manager" in their texts. They mean this software too.

Please remember that this software is **unofficial**. Ableton, Live and Push are trademarks of Ableton AG. This project is not made, supported or approved by Ableton.

**Use it at your own risk**.

If you need help, join our [Discord server](https://discord.gg/8y6aYxy9nU). The code is on [GitHub](https://github.com/keremimo/push-forward).

## Before we start
1. This software works *only* with Push 3 Standalone.
2. Make sure that Push is updated to the latest version available. It has been tested on:
    * Beta release: **2.4.5b8** (aka Live 12.4.5b8)
    * Stable release: **2.4.3** (aka Live 12.4.3)
3. Our screen on the Push runs only on AbletonOS versions that we have tested. Today that is 3.23. On another version the screen stays off until you say yes, see [Start without our screen](#start-without-our-screen).
4. Before you update the software of your Push, read [Before an AbletonOS update](#before-an-abletonos-update).

These instructions are written for users of the macOS operating system. Windows users, see the [Windows section](#windows-users) below before starting.

## Installing

You install from a computer. Do you have the original Push Hack on your Push? Then read [Coming from Push Hack](#coming-from-push-hack) first.

**With the installer app (easiest).** Download the app for your computer from the [Releases page](https://github.com/keremimo/push-forward/releases): there is one for macOS and one for Windows. Open it and follow its steps: it asks you to accept that you use PushForward at your own risk, finds your Push, connects to it with a code, and installs. The same app updates, repairs and uninstalls. It always installs the version that is in it: when a newer one is out, it says so and shows a button to the download page. The Mac app is signed and checked by Apple: unpack the ZIP file and open the app. The Windows app is not registered with Microsoft yet, so Windows warns you at the first start: press **More info**, then **Run anyway**.

**With the scripts in this folder.** The rest of this part is for them.

Your computer and Push 3 Standalone must be connected to the same Wi‑Fi network. Make sure the connection is **stable** and that it doesn't drop during installation. If you're concerned about network reliability, you can enable the hotspot directly on Push from the settings and connect to it instead.

At the end of the installation, Live and the Push app restart once. Save your work first. If the open Set has changes, your Push asks if you want to save them: answer there within a minute. Without an answer the installation goes on, and Live offers to recover the Set when it is back.

* Go to http://push.local/pair to pair your computer with Push.
* Download this software and unzip it
* Open your Terminal (`Applications > Utilities > Terminal`)
* Go to the downloaded folder:
    
    You can type `cd ~/Downloads/push-hack` or simply `cd `(with a space at the end) and then drag and drop the unzipped folder into the Terminal and then press `ENTER`
* Now type: `./scripts/install.sh` and press `ENTER` and then follow the on-screen instructions.

If you never connected to your Push via SSH the installation script will automatically create an SSH key for you. Follow the instruction provided by the script. Make sure that you add your SSH key to http://push.local/ssh and then press `Shift`+`Select`+`Preferences` (gear icon) on your Push.

### Open Push Manager

After the installation, open `http://push.local:7701` in a browser on your computer.

On a phone, or if `push.local` does not work: on your Push, hold **Help** for half a second. Home opens. Open **SYSTEM** there, and press button 5 below the screen (`WEB PAGE QR`). Scan the code with the camera of your phone. The address is on the screen too, if you want to type it. The phone must be in the same network as your Push. Any other button takes the code away.

To watch the screen of your Push in the browser, go to **Display**, then **Mirror**.

### When you ask for help

Send us a support report with your question. It is one ZIP file with the versions, the state of our programs, the list of your add-ons and the end of our logs. No names of Sets, files or networks, no serial numbers and no passwords are in it.

- **From a computer:** open **System** in Push Manager, press **Make a report**, then **Download**.
- **From the Push, with a phone:** open **SYSTEM** on your Push, as above, and press button 7 (`REPORT`). After a few seconds a QR code is on the screen. Scan it: the phone saves the file.

The page shows the same QR code, if you want the file on your phone. A report is gone after one hour. Make a new one then.

## Windows users

The install/uninstall scripts are bash scripts — they don't run in PowerShell or `cmd.exe`. Use **[Git for Windows](https://git-scm.com/download/win)**, which includes **Git Bash**.

1. Install Git for Windows (default options are fine).
2. Download this software and unzip it.
3. Open **Git Bash** (not PowerShell, not Command Prompt).
4. Go to the downloaded folder, e.g.: `cd "/c/Users/<you>/Downloads/push-hack"`
5. Run `./scripts/install.sh` and follow the on-screen instructions.

No other tools needed — the scripts don't depend on `jq`, `python`, or anything else outside Git Bash's built-in coreutils.

**Note on `python`/`python3` on Windows:** Windows ships fake `python`/`python3` stubs that just open the Microsoft Store instead of running Python, even if you don't have Python installed. If `command -v python3` seems to "find" something but it fails when run, that's why — installing `jq` sidesteps the issue entirely.

## Uninstalling

To uninstall, connect your computer and your Push 3 to the same WiFi network as instructed above.

Browse to the downloaded folder and run the uninstall script:

`./scripts/uninstall.sh`

This also removes the add-ons that you got from the Catalog. It does not remove the plugins that you installed on the Plugins page, or their presets. To remove them too, use the Plugins page before you uninstall.

If you want to remove ALL the data, add the --purge flag

`./scripts/uninstall.sh --purge`

This deletes the folder `/data/push-hack`. Your own plugins that Push Manager replaced (with **Manage**) are not deleted: the script moves them to `/data/push-hack-replaced-plugins` and shows the path. The installed plugins and their presets stay here too, but not the Windows plugins that you installed on the Plugins page: they cannot run without that folder.

## Coming from Push Hack

You have the original Push Hack by Federico Pepe on your Push. Install this software over it, once, from a computer: run `./scripts/install.sh`, see [Installing](#installing). An update by button from the original to this software is not possible.

- The script says what it found on your Push and asks before it goes on.
- Your add-ons, their settings and your plugins stay. Add-ons made for the original are meant to work here too. The original calls them hacks.
- The programs of the original are replaced: Push Manager, Push Catalog, the screen, and the PushHack Remote Script. There are never two of them side by side. **The last installer wins.**
- Live and the Push app restart once at the end. Save your work first.

Do not use the original's Push Hack Installer, or its update button, while you want to keep this software. It would put the original back.

### Going back

1. Did you press **Prepare for update**? Then press **Turn it back on** in Push Manager first, and turn your Push off and on. The original does not know this note, and your add-ons would stay off.
2. Install the original over this software, as its manual says. Your add-ons stay.

The original has no check before each start and no **Plugins** page. Your plugins and presets stay. We have not tested Windows plugins and **Edit live** without our Push Manager. So before you go back, remove Windows plugins on the **Plugins** page, turn **Edit live** off for the others, and press **Restart Live**.

To remove everything instead of going back, use **our** `./scripts/uninstall.sh`, not the one of the original. The original's script can say that all is clean while the screen still runs, and with `--purge` it deletes plugins of yours that **Manage** put aside.

In all cases: turn your Push off and on before an AbletonOS update.

## Updating

This software can update itself. This is different from an update of Push's own software (see [Before an AbletonOS update](#before-an-abletonos-update)).

### How you know that an update exists

Push Manager asks GitHub once a day if a newer release exists. A yellow bar then shows:

- On the web page, at the bottom of every tab.
- On the Push screen, at the bottom of the Shadow UI. The bar shows only while the Shadow UI is open.

The right-most button under the screen shows UPDATE. Its light is yellow. In the tabs PLUGINS and PRESETS this button does something else: open another tab first.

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
- A message shows the result: "... updated to ..." or "failed and was rolled back".

If the new version does not start, Push Manager puts the old version back. The update takes about 20 seconds.

### Turn the check off, or hide the bar

Open the System tab. In the card **... UPDATE** with the name of this software:

- Clear **Check for updates automatically** to stop all calls to GitHub.
- Clear **Include alpha and beta releases** to see stable releases only.
- Press **Dismiss** in the yellow bar to hide it for that version. A newer release shows it again.

### When the update is not possible

- **The release is not signed by us, or is older than one your Push has seen.** Push Manager does not offer it. The card on the System tab says why. Nothing was changed. `install.sh` can still install any version.
- **"This version needs the installer on a computer".** The new version changes files that only the installer can write. The yellow bar shows this text and has no button to install. Get the new version on your computer and run `./scripts/install.sh`.
- **The release has a new display hook.** The update refuses until you restart Push. Push Manager never restarts Push itself, because that ends your Live session.
- **The display hook file changes.** Push Manager puts the new file in place. Push loads it at the next restart.

The update changes only Push Manager, Push Catalog, the display hook, the check that runs before each start, and the PushHack Remote Script. It does not change add-ons that you installed from the Catalog.

The original Push Hack does not update to this software. See [Coming from Push Hack](#coming-from-push-hack).

## Before an AbletonOS update

AbletonOS is the software of your Push. Never start an AbletonOS update while our screen is running. The Push can freeze in the middle of the update.

Push Manager warns you when it can. If Ableton offers an update for your Push, the Push shows "ABLETONOS UPDATE OFFERED" for some seconds after you turn it on. The yellow bar in the browser says it too, with the button **Prepare for update**. Do not wait for this warning: it does not come for every update, for example when your Push stays on for days. No warning does not mean that no update is there.

If an update runs already and you did not prepare, let it finish. Never turn the Push off in the middle. If the screen is black for 5 minutes after it, turn the Push off and on. Until the update has ended, Push Manager does not restart Live and does not install anything.

You have two ways to get ready.

**The sure way: uninstall first.** We have not seen a real AbletonOS update with **Prepare for update** yet. So this is still the safest way.

1. Run `./scripts/uninstall.sh` (see [Uninstalling](#uninstalling)). The script must end with "Uninstall complete". If not, do not start the update. Do what the script says, then run it again.
2. Turn your Push off and on with its power button.
3. Start the update in Push's settings.
4. After the update, install again with the installer app, or run `./scripts/install.sh`. It may ask you to trust a new key, see [After an AbletonOS update](#after-an-abletonos-update).
5. Install your add-ons from the Catalog again. The uninstall removes them, and their settings can be lost.

**The short way: Prepare for update.** Before the update it needs no Terminal, but you need a phone or a computer with a browser for the check in step 5. Your add-ons stay on the Push.

1. Save your work in Live.
2. In a browser, open Push Manager (`http://push.local:7701`) and go to **System**. In the box **AbletonOS update**, press **Prepare for update**, then **Continue**.
   On the Push you can do the same: press **Shift + Help**, open **System**, and press the first button under the screen (**PREPARE UPDATE**). Press it again within 8 seconds.
3. Your add-ons stop now.
4. Turn your Push off and on with its power button. **Do not skip this.** Our screen is still running until you do.
5. On a phone or a computer, open Push Manager in a browser again. The yellow bar must say: "Ready for an AbletonOS update. ..." The Push itself cannot show this, because our screen is off now.
6. Start the update in Push's settings.

If the bar says "Push Manager does not answer", wait: the page asks again by itself. Do not start the update until it says "Ready". If the bar says "Not ready", or you see an error, do not start the update. Do what the bar says. If it does not change to "Ready", use the sure way.

**You changed your mind.** Before step 4, press **Cancel**. After step 4, press **Turn it back on**, then turn your Push off and on.

**The Push froze, stays black or shows "error 19".** This can happen if you forgot all of this. We saw "error 19" once: the update was complete, only the restart hung.

1. Wait 10 minutes. Never turn the Push off while it shows the progress of the update.
2. Hold the power button until the Push turns off. Wait a few seconds. Turn it on again.
3. Check in Push's settings that the update is installed. Then go on with [After an AbletonOS update](#after-an-abletonos-update).

If it does not start after that, ask Ableton's support. A factory reset deletes your Sets on the Push.

## After an AbletonOS update

This is for you if you did not uninstall first. The update removes the part that starts this software. Your Push works as Ableton made it, and the Push Manager page does not open. Your files and add-ons are still on the Push.

1. Connect your computer and your Push to the same Wi-Fi.
2. Save your work in Live. Live restarts once at the end.
3. Get the newest installer app from the [Releases page](https://github.com/keremimo/push-forward/releases) and open it. An older app would put its older version on your Push.
4. The app asks if you just updated or reset your Push, because the Push has a new key. If you did, press **Yes, go on**. If not, press **No**: another device may be using its name. It can then ask you to connect again with a code.
5. It says "AbletonOS was updated". Press **Repair**, then **Repair now**. Wait until it says "Repaired".

If the app says that we did not test this AbletonOS version, everything else comes back and the screen stays off. This is the safe answer. You can turn the screen on later in Push Manager with **Turn on anyway**. If a show is coming up, leave it off.

**With the scripts.** Open the Terminal, go to the folder of this software, and run `./scripts/install.sh --repair`. The script may ask you two things:

- **"Trust the new key? [y/N]"** The Push has a new SSH key. This is normal after an update or a reset. Type `y`. If you did not update or reset your Push, type `n`: another device may be using its name. If the script then asks you to add your SSH key to the Push again, follow its steps.
- **"AbletonOS ... is new to ... Turn ... screen on anyway? [y/N]"** Nobody has tested our screen on this version. If you type `n`, everything else comes back and the screen stays off. This is the safe answer. You can turn the screen on later in Push Manager. If a show is coming up, type `n`.

If the script says that files are missing or damaged, run `./scripts/install.sh`, then `./scripts/install.sh --repair`.

## Start without our screen

Before each start, a check decides if our screen is safe to load. If it is not, your Push starts as Ableton made it. Live works. Your plugins load. Missing are our screens on the Push (Home, System, Files and more), add-ons that draw on the screen, and the **Plugins** category in **Add Device**.

### Do it yourself

Use this if the screen is frozen or something else is wrong.

1. Turn the Push on.
2. Turn it off again within one minute.
3. Do this three times in a row.

The next start is without our screen. If the Push does not react, hold the power button until it turns off.

To get the screen back, press **Try again** in Push Manager. Then turn the Push off and on.

### When it happens by itself

- You turned the Push off within a minute of turning it on, three times in a row.
- Live or the Push app stopped several times shortly after a start. Turn the Push off and on once. That start is without the screen.
- The AbletonOS version is new to us. Today that is every version but 3.23.
- You pressed **Prepare for update**.
- A part of this software is missing or broken, or its notes could not be saved.

### What the messages mean

Open Push Manager in a browser. A yellow bar at the top says why the screen is off. Where the table has "...", the bar has the name of this software, or more text. After you press a button, turn your Push off and on with its power button.

| Message | What it means | What to do |
|---|---|---|
| "Ready for an AbletonOS update. ... screen is off." | You pressed **Prepare for update** | Do the update. Or press **Turn it back on** |
| "Not ready yet: turn your Push off and on with its power button. ..." | You pressed **Prepare for update**, and the Push was not turned off and on since. Our screen can still be running | Turn the Push off and on. Do not start the update before the bar says "Ready". Or press **Cancel** |
| "Not ready yet: the Push app does not run. ..." | The Push is still starting | Wait a moment |
| "Not ready: ... cannot check if its screen is off. ..." | The check failed | Do not start the update. Use the sure way, see [Before an AbletonOS update](#before-an-abletonos-update) |
| "An AbletonOS update is offered. ..." or "The update page of your Push was opened. ..." | An update can start soon, and our screen is still on | Press **Prepare for update**, see [Before an AbletonOS update](#before-an-abletonos-update). If you do not want the update, do nothing |
| "An AbletonOS update runs. ..." | It is being written now | Let it finish |
| "Live or the Push app stopped several times, so ... screen is off." | Something kept crashing, or three short starts in a row | Press **Try again**. If the bar names new plugins, you can first remove them on the **Plugins** page |
| "This AbletonOS version is new to ..., so its screen is off." | Nobody has tested the screen on this version | Wait for a newer version of this software, or press **Turn on anyway**. It counts for this one version |
| "... screen is off: its state could not be saved. ..." | The check could not write its notes | See in **Files** if the storage is full. Free some space, then press **Try again** |
| "... screen is off: a part of it is missing or broken. ..." | A file is missing or damaged | Open the installer app and press **Repair**, or run `./scripts/install.sh` from your computer |
| "Some or all of your add-ons are still off." | **Prepare for update** did not finish, or not every add-on could be turned on again. It can also stand after another message | Press **Turn add-ons back on** |
| "... screen is off (a word)." | A reason that this page does not know | Press **Try again** |

If the bar says "will be off after the next start", the screen is still on now.

If Push Manager does not open, run `./scripts/uninstall.sh` from your computer.

## Plugins

**Install only plugins that you trust.** A plugin runs inside Live and can take over the whole Push.

The **Plugins** page of Push Manager (`http://push.local:7701`, then **Plugins**) installs VST3 plugins and their presets on the Push.

1. Press **Install** on a plugin, or **Add...** for your own Linux plugins and preset files. Wait until it is done.
2. Press **Restart Live**, here or on your Push (Push Manager, tab **SYSTEM**, button 3, twice). The open Set closes. If it has changes, your Push asks if you want to save them. The screen comes back after about 30 seconds.
3. On the Push, open **Add Device > Plugins**.

Presets that you add later need no restart. To take a plugin away, press **Remove**, then **Restart Live**.

If Live does not come up after an install, the page still works: press **Remove** on the new plugin, then **Restart Live**.

### Another preset, on the Push alone

1. In Live, select the plugin. A rack with the plugin in it is good too.
2. Open Home (hold **Help**) and choose **PRESETS**.
3. Turn the jog wheel and press it to load. The screen stays open and the pads play the plugin, so you hear each one.

- **UNDO** brings back the sound from before the first load.
- **FOLDERS** shows the folders of the plugin's presets. **BACK** goes up.
- **SAVE** keeps the sound of now as a new preset, for example "Vital 1".
- **LIVE** closes the screen.

PRESETS shows the preset files of the User Library. It cannot show sounds that are only inside the plugin's own browser: load such a sound once in the plugin's window, then press **SAVE**. If the screen says that Edit live is off, turn it on in Push Manager, **Plugins**, and restart Live.

### A plugin's own window, on the Push

The screen of the Push can show the window that the plugin has on a computer. This needs the add-on **Plugin Window**: install it from the Catalog. Without it, nothing of this section happens. Four pads are the mouse: one is a pointing stick, as the one between the keys of some laptops, and three are its buttons. A mouse on the USB port of the Push works too.

1. In Live, select the plugin, so that the Push shows its parameters.
2. Press **Device View**. The plugin's window comes. The first time, this needs some seconds.
3. Use the four lit pads at the bottom right as the mouse (see the table). All other pads play, as before.
4. Press **Device View** again for the parameters of the Push.

| | Second pad from the right | Pad at the right edge |
|---|---|---|
| **Second row from the bottom** | Wheel (blue) | Right button (red) |
| **Bottom row** | Left button (green) | Stick (white) |

- **Stick:** put a finger on the pad and push it a little to one side. The pointer goes that way, and it goes on for as long as the finger stays there. Push farther and the pointer is faster. Let the finger come back, a little or all the way, or lift it: the pointer stands. Put the finger on the middle of the pad, so that it has room to each side.
- **Left button** and **Right button:** the mouse button is down for as long as a finger presses the pad. Hold the left button and use the stick: that is a drag.
- **Wheel:** hold this pad and push the stick up or down. A short press of it alone is the middle mouse button.
- Knob 3 sets the speed of the stick, in 9 steps.
- Knob 4 sets its acceleration, in 5 steps: how much faster the pointer gets as you push farther. Turn it to the left for less. The screen says the step.
- You can leave the finger on the stick between two moves, or lift it after each one. A finger is read from the moment it lands. Only a finger that lies still and then presses is read a moment later: it gets flat first.
- Sideways a pad feels a finger only when it is some millimetres away from where it landed: about half of *In Tune Width* in the setup of the Push, so 5 mm with 10 mm. Up and down it feels it at once. For a small step sideways, turn knob 1.
- The pointer shows what the mouse does: amber with the left button down, red with the right one, blue while the stick is the wheel.
- **A real mouse:** plug a mouse into the USB port of the Push. While a plugin's window shows, the pointer follows it, and its buttons and its wheel work as on a computer. Knob 5 sets its speed, in 9 steps: turn it to the left for a slower pointer. You can use the pads and the mouse at the same time. Outside of a plugin's window the mouse does nothing.

- The screen shows a part of the window, and the part follows the pointer. Button 3 **ZOOM** shows more of the window, or less.
- Knobs 1 and 2 move the pointer too. The jog wheel is the mouse wheel too. A press on it is a click.
- Button 1 **CLICK** is the left mouse button, button 2 **RIGHT** the right one. Button 4 **HOLD** keeps the left one down until you press it again. So you can drag a knob of the plugin with one finger.
- Button 8 **LIVE** closes the window too.
- A menu or a list of the plugin can be longer than its window. Move the pointer into it: the picture follows. Beside the menu the screen is black.
- If the plugin asks a question somewhere else, the picture goes there by itself.
- When you leave, an open menu closes by itself, and a question gets the answer Cancel. If the plugin still waits for an answer, the next press of **Device View** shows that window again, with the line "Close the plugin's menu first." Answer it there.
- You cannot type text here. For a serial number, use **Open window** on the **Plugins** page.
- One window at a time. While the Push shows a plugin's window, the web page shows none: press **Device View** on the Push first. While the web page shows one, the Push shows none.
- The plugin needs **Edit live** (see below). After the update, restart Live once: then the pads can be shared. Until then only the knobs move the pointer, and buttons 1 and 2 click.

### A plugin's own window, in a web page

**Open window** on the **Plugins** page shows the window that the plugin has on a computer: its presets, its settings, the place for its serial number. The first time in a browser, the Push shows a PIN. Type it in the web page.

- The window changes the plugin in your Set. If the plugin is not in your Set, the changes stay in the window.
- If a plugin makes trouble, unfold its row, turn off **Edit live** and press **Restart Live**. For a plugin that you copied by hand, it is off until you turn it on.
- To type, press on a text field of the plugin, then use your keyboard or the text field below the window.
- **Everybody in your network can open Push Manager, and what you type is not encrypted.** Type serial numbers and passwords only in a network that you trust.
- The first time, Push Manager downloads a program of 15 MB for it, so the Push must be on the internet.
- The window closes by itself after 15 minutes without use, or 30 seconds after you leave the page.

**The plugin wants to open a web page to sign in.** A bar above the plugin shows the name of the web site.

1. Press **Open page** and sign in there.
2. If the browser shows an error at the end, look at its address bar. Does the address start with `http://localhost:` or `http://127.0.0.1:`? Copy the whole address, paste it in the bar above the plugin and press **Give it to the plugin**.
3. The installer app can do step 2 for you: open it on the same computer **before** step 1, and press **Sign in to a plugin**. Leave it open until the plugin is signed in.

Do not show the copied address to others: for a short time it is like a password. Sign-ins that end with a link such as `makername://`, and iLok, do not work.

The full guide is in [docs/vst3-on-push3.md](docs/vst3-on-push3.md).

## How full your Push is

Open Home (hold **Help**). The bar at the bottom right, `LOAD`, shows how much of its time Live needs for the sound. The thin line in the bar is the peak.

- Green: all is well.
- Yellow, from 60 %: take care with more plugins.
- Red, from 85 %, or when the peak reaches 100 %: the sound can break up. Freeze a track, or remove a plugin.

**SYSTEM**, on the Push or in Push Manager on the web page, shows the same number and the track that costs the most. This needs the PushHack Remote Script (see "PushHack Remote Script"). After an update from an older version, restart Live once.

Your Push also shows a short message when the battery is at 20 % and at 10 %, when memory or the disk is nearly full, and when the Push is very hot. Each message comes once, and again only when it gets worse. After about 5 minutes on battery, **SYSTEM** says how many minutes are left.

## A Push 2 beside the Push 3
A Push 2 on the USB-A port of your Push can control the same Live, with a view of its own: another track, another clip, other devices. This needs the add-on **Push 2**: install it from the Catalog. The PushHack Remote Script must be on in Live, see the next section.

1. Install **Push 2** from the Catalog.
2. Plug the Push 2 into the USB-A port. After you switch on the Push, wait about 30 seconds.
3. Plug in the power supply of the Push 2, if you have it. The USB port alone cannot feed all its lights: without the supply the lights are dim, and the Push 2 can switch off for a moment.

What each button does is in the [guide of the add-on](https://github.com/keremimo/push-forward-push2#readme).

## Additional Set up
Some add-ons required additional set up to work properly. Please follow these instructions.

### PushHack Remote Script
Push Manager's preset browser, plugin list, scale and tempo features, and several add-ons, talk to Live through the **PushHack** Remote Script. It installs with this software. You select it once in Live:

1. On Push, open **Settings > MIDI** (or Live's **Preferences > Link, Tempo & MIDI**).
2. In an empty slot under **Control Surface**, choose **PushHack**. Leave Input and Output set to None.
3. Restart Live.

The **System** page in Push Manager shows if PushHack is installed and running. It also lists the old **PushHackBrowser** and **PushHackArrangement** scripts if they are still there, with a Remove button for each. The old Browser Bridge add-on is no longer needed.

### Automation add-on
The **Automation** add-on is not installed by default — install it from the Catalog. For the setup steps and screenshots, see its own repo: [push-hack-automation](https://github.com/federico-pepe/push-hack-automation).
