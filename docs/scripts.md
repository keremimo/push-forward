# Scripts

This page lists the shell scripts in `scripts/` and `hacks/push-display/`. Use them to probe, deploy, and remove hacks on Push.

| Script | Purpose |
|--------|---------|
| `./scripts/discover.sh` | Probe Push OS — init system, paths, processes, ports |
| `./scripts/install.sh` | Build and deploy all hacks, or one hack, and register the service |
| `./scripts/uninstall.sh` | Remove all hacks and services |
| `./scripts/package-release.sh` | Build the release files into `dist/` |
| `./scripts/sign-release.sh` | Build the release of this commit and sign it. Only for the owner |
| `scripts/restart-live.sh` | Runs on the Push: restart Live with no one there, answer Yes when it offers to recover the Set, and free the memory that the old Live left. `--leftovers`: only that ([live-devices.md](live-devices.md), "Test") |
| `hacks/push-display/deploy.sh` | Build and deploy `push_hook.so` on its own, without the rest of the framework |

## A new SSH key

After an AbletonOS update or a reset the Push can have a new SSH key. Each script then says so and asks "Trust the new key? [y/N]". Without a yes it stops, and nothing is changed. If you did not update or reset your Push, answer no: another device may be using its name.

With `--yes` or `--dry-run` the scripts do not ask. They stop, and you run the script once without that flag. A Push that this computer has never seen needs no answer.

## discover.sh

```bash
./scripts/discover.sh
./scripts/discover.sh --host 192.168.1.67
```

| Flag | Effect |
|------|--------|
| `--host <address>` | Connect to this address instead of `push.local` |
| `--user <name>` | SSH as this user |
| `--key <path>` | Use this SSH key |

## install.sh

```bash
./scripts/install.sh
./scripts/install.sh --hack push-manager --build
./scripts/install.sh --repair
./scripts/install.sh --dry-run
```

| Flag | Effect |
|------|--------|
| `--host <address>` | Connect to this address instead of `push.local` |
| `--user <name>` | SSH as this user |
| `--key <path>` | Use this SSH key |
| `--hack <id>` | Deploy only this hack |
| `--build` | Build from source. Default: deploy the pre-built binary |
| `--bench` | Allow a bench build, see below. For tests only |
| `--repair` | Bring this software back after a system update, see below. Not together with `--hack` or `--build` |
| `--dry-run` | Print the actions without doing them |
| `--yes` | Skip the confirmation prompt. It is not a yes to a new SSH key or a new AbletonOS version |

When it deploys `push-manager` (or all hacks), `install.sh` also copies `remote-script/PushHack` to `/data/Music/Ableton/User Library/Remote Scripts/PushHack`. You then pick `PushHack` in a control-surface slot in Live's Preferences (Input and Output: None) and restart Live. If it finds an old `PushHackBrowser` or `PushHackArrangement`, it warns and leaves it alone.

`push-display` is handled by `./scripts/install.sh`. It copies `push_hook.so` and the start check (`start-guard`, `guard-watch`, `known-os`). Its `service.initd` puts the line that asks the start check into Push3's init script, and restarts Push3 once. If the Push has no `timeout` program, the line is left out, and our screen is off after the next start. The script says so: turn the Push off and on, and use `uninstall.sh` before an AbletonOS update. For a standalone re-deploy of `push-display`, use `deploy.sh` below.

If a VST3 plugin is in `/data/.vst3`, an install of `push-display` (or all hacks) also turns on Push's own **Plugins** category: see [vst3-on-push3.md](vst3-on-push3.md#pushs-own-plugins-category). `--repair` does not change it.

A full install does not turn the screen on again if you pressed **Prepare for update** before, or if Live or the Push app stopped several times. It says so at the end. After **Prepare for update**, `./scripts/install.sh --repair` brings the screen and your hacks back.

It says what it finds on the Push: this software with its version, or the original "Push Hack by Federico Pepe". For the original it asks once: "Your add-ons, plugins and files stay. Its programs are replaced. Go on? [y/N]". `--yes` means yes. A build of ours from before 2026-12-23 counts as the original.

It stops before it touches the Push if `CATALOG_URL` in `brand.env` is empty or missing, because the Catalog would have no list. This does not stop `--repair`, or `--hack` with another hack than `push-catalog`.

It installs the program in the hack's own folder, for example `hacks/push-manager/push-manager`. A copy in `build/` counts only if there is no other one, or with `--build` if it is newer.

A bench build has a version that ends in `-bench`. Everybody has the key for its updates. So `install.sh` stops before it touches the Push if a program is a bench build. Give `--bench` to install it all the same.

Before it copies anything, it removes what an interrupted update of this software left behind (`/data/push-hack/update/pending.json` and `staging/`). Otherwise Push Manager could put old files over the new ones. `--hack`, `--repair` and `deploy.sh` do the same. They copy only some of the files, so they then ask you to run the full `./scripts/install.sh`.

### After a system update: `--repair`

An AbletonOS update removes our startup files and leaves `/data`. `./scripts/install.sh --repair` brings them back:

1. It checks that Push Manager, the Catalog and `push_hook.so` are on the Push and work. If not, it names them, changes nothing, and asks for a full install.
2. If the AbletonOS version is new to us, it asks "Turn ... screen on anyway? [y/N]". Without a yes, everything else is repaired and the screen stays off. `--yes` is not a yes to this question.
3. It copies the start guard and the list of known versions, and ends **Prepare for update**.
4. It puts back the services of Push Manager, the Catalog and `push-display`, and turns on the hacks that were on.
5. It restarts Live and the Push app once. Live is asked to quit first, as in an install.

It copies no programs and deletes no hacks. If a hack cannot be turned on, it does the rest, says so at the end, and exits with an error. If Live or the Push app stopped several times before, the screen stays off, and it says so. If the connection is lost, run it again: it is safe to repeat.

## uninstall.sh

```bash
./scripts/uninstall.sh
./scripts/uninstall.sh --purge --yes
```

| Flag | Effect |
|------|--------|
| `--host <address>` | Connect to this address instead of `push.local` |
| `--user <name>` | SSH as this user |
| `--key <path>` | Use this SSH key |
| `--hack <id>` | Remove only this hack |
| `--purge` | Also delete the `/data/push-hack/` data directory. Your own plugins that Push Manager replaced are kept, see below |
| `--yes` | Skip the confirmation prompt. It is not a yes to a new SSH key |

Before an AbletonOS update, the script must end with "Uninstall complete". It says this only when no running Push app has our screen. Otherwise it ends with an error and tells you to turn your Push off and on and run it again. With `--hack`, it says only that this one hack is removed.

`uninstall.sh` also removes the `PushHack` folder from Live's User Library (with `--hack push-manager`, or with no `--hack`). It leaves other Remote Scripts alone. Clear the `PushHack` slot in Live's Preferences afterward.

`uninstall.sh` leaves the plugins in `/data/.vst3/` and their presets in the User Library, with and without `--purge`. To remove them too, use the Plugins page before you uninstall. One thing is different with `--purge`: Windows plugins that Push Manager installed go too, and so does `/data/.local/share/yabridge` if it is a link into `/data/push-hack/`. They cannot run without the Wine in there. One that you changed stays, and the script says so. Live is stopped for that. The preset files that Push Manager put into the folders of Vital and Surge XT, for the browser in their window, go too (`lib/originals-out.sh`): only the ones in `plugins/originals.json` that you did not change.

`--purge` first stops Push Manager. If `/data/push-hack/plugins/replaced/` holds plugins (your own copies that **Manage** replaced), it moves them to `/data/push-hack-replaced-plugins` and prints the path. If that name is in use, it takes `-2`, `-3` and so on. If the move fails, the script stops and deletes nothing. Then it deletes `/data/push-hack/` as root.

## hacks/push-display/deploy.sh

```bash
hacks/push-display/deploy.sh
hacks/push-display/deploy.sh --no-build
```

| Flag | Effect |
|------|--------|
| `--no-build` | Deploy the pre-built `push_hook.so`. Skip the Docker build |
| `--remove` | Remove `push-display` instead of deploying it |

See [`hacks/push-display/README.md`](../hacks/push-display/README.md) for the full deploy and risk notes for this hack.

## package-release.sh

This script builds the release files into `dist/`. Git does not track `dist/`. The workflow at GitHub and `sign-release.sh` run this script. You can also run it by hand to see the output.

```bash
scripts/package-release.sh [v0.1.15-alpha]
```

The script does these steps:

1. It reads `VERSION` and `brand.env`. If you give a tag, the script stops when the tag is not `v` plus `VERSION`.
2. It runs `make` in `hacks/push-manager` and `hacks/push-catalog`.
3. It takes `hacks/push-display/push_hook.so` as committed. That file builds through Docker.
   It adds the folder `remote-script/PushHack/`, unless `releasemeta.json` has `"include_remote_script": false`. Version 0.1.16-alpha left it out because the 0.1.15 updater cannot install a folder it does not know. Version 0.1.17-alpha and later include it, and `releasemeta.json` no longer sets the key.
   It adds the start check of `push-display`: `known-os`, `guard-watch` and `start-guard`. They have their own entries in the manifest, like every other file.
4. It writes `dist/<SLUG>-<version>.tar.gz`, with `SLUG` from `brand.env`.
5. It writes `dist/manifest.json`.
6. It prints one number as its last line: the SHA-256 of the sorted list of file hashes.

The number is the same for every build of the same source, on a Mac and at GitHub. For that, the Makefiles build in Docker, in images with a fixed hash, and with `--locked`. The archive itself differs each time, because it has times in it. The number does not cover the other fields of the manifest.

The manifest holds these fields:

- `version`.
- `shm_protocol`, from `SHM_VERSION` in `crates/push-shm/src/lib.rs`.
- `layout`, from `releasemeta.json`.
- The SHA-256, size and path of each file.
- The name, size and SHA-256 of the tarball.

The script does not sign anything. The tarball has no user name, no `._` files and no Mac attributes in it.

For a test build with another version, set `PUSH_HACK_VERSION=0.1.99-alpha`. The Makefiles also read this variable. Never use it for a real release.

`layout` is a number for what our scripts put in `/etc`. `install.sh`, `install.sh --repair` and `deploy.sh` write the same number into the service scripts on the Push. Raise it by one in `releasemeta.json` when a release needs something new under `/etc`. A Push with a smaller number then does not install the update by itself and asks for the installer. Never make it smaller. Keep it on a line of its own: `install.sh` reads the file by lines, and `package-release.sh` stops if it reads another number. Without a good number, `package-release.sh`, `install.sh` and `deploy.sh` stop before they do anything.

`make test-scripts` tests this script on a copy of the repo, with stand-in programs. It also runs these tests:

- `release_keys_test.sh`: which update keys the Makefile of push-manager builds in.
- `sign_test.sh`: `sign-release.sh`, see below.
- `programs_test.sh`: the committed programs have the version in `VERSION`, and are no bench builds. `push-manager` is built from the sources of now, and is 16 MB at most, so that nothing grows without notice. The test also changes one byte in files that are built into it, on a copy, and expects that `program-sources.sh check` sees it.

## sign-release.sh

This script builds the release of the current commit and signs it. It is for the owner, on the owner's Mac. It needs Docker, Rust, Python 3 and minisign 2 (`brew install minisign`).

```bash
EXPECT=<number from GitHub> scripts/sign-release.sh
```

Without an argument, minisign signs with its own Ed25519 key, `~/.minisign/minisign.key`. You can give one or more private key files instead. Then there is one signature by each. Use this while we change from one key to another. Keep private keys outside the repo.

The script clones the tagged commit into a private folder in the temp folder. It builds, checks and signs there, and copies the finished files to `dist/` at the end. So a commit, a changed file or another build in your folder meanwhile does not get into the release. The private folder is removed at every end, also after an error or Ctrl-C, also if you press Ctrl-C twice.

Your git hooks do not run in the private folder. Git variables in the environment, such as `GIT_DIR`, are ignored. `MINISIGN_CONFIG_DIR` can be a path from the current folder.

At the start, the script removes the signatures of an older release from `dist/`. So if it stops, `dist/` has no signed release.

The script stops before the build if:

- `PUSH_HACK_VERSION`, `PUSH_HACK_RELEASE_KEYS` or `PUSH_HACK_UPDATE_URL` is set, or `VERSION` ends in `-bench`.
- `UPDATE_URL` in `brand.env` is empty.
- `CHANGELOG.md` has no part `## [<version>]`.
- something is not committed.
- a private key is missing or is inside the repo, or any other `*.key` file is there, also one that git ignores. Only the test keys may be there, and keys in what cargo downloaded (`build/cargo/registry/`): some crates have public ones.
- the tag `v<version>` is missing or is on another commit.
- `layout` in `releasemeta.json` is missing, or is smaller than in any other `v*` tag of the repo. A release from before the number counts as 0.

It stops after the build, and before minisign asks for a password, if:

- the committed `push-manager` or `push-catalog` is not what the source makes.
- the program has no keys built in, or one of the test keys.
- `EXPECT` is not the number of this build.

Right before and right after minisign signs, the script checks the files again: the manifest is the one from the build and has this version, the archive is the one in the manifest, and the files in the archive have the number of this build. If something changed, it stops and keeps no signature.

Then it checks the signature with the same code and keys as Push Manager (`crates/release-check`). The keys must be in the `push-manager` in the archive. If the key is not built into this version, it deletes the signature and stops.

At the end `dist/` has the archive, `manifest.json` and `manifest.json.<number of the key>.minisig`. The script uploads nothing. It prints the next steps. minisign asks for the password itself. The script never sees it.

Without `EXPECT` it signs too, but says that nothing was compared.

`scripts/test/sign_test.sh` tests all this in a clone, with keys that it makes and throws away. It uses a stand-in for minisign. To test with the real one: `MINISIGN=/path/to/minisign bash scripts/test/sign_test.sh`.

## box.sh

This script runs one command in a new Docker container, on a copy of the files. The Makefiles use it for tests and for the build of `push_hook.so`. The files go in as a tar archive, because a mounted folder on a Mac can show old files for a moment after a change. The files belong to root in the container, and the command runs as the user `nobody` (as root with `BOX_USER=root`, for builds). The arguments are at the top of the script.

## rust-program.sh and program-sources.sh

`rust-program.sh` builds a program of the Rust workspace for the Push, in Docker. It can also run the tests of a package there, or clippy. The commands are at the top of the script.

A program is always built from nothing, so that the same sources give the same bytes. Tests and clippy keep what they built, so that nothing is built twice: the next stage of `test-rust`, and the next run, build only what changed. What they keep is in Docker volumes, not in a folder of your computer: `push-hack-rust-<number>-amd64` and `-arm64` for the build (the number stands for the folder of the repo, so two copies of the repo never share one), and `push-hack-rustup-<number>-...` for the parts of the toolchain that the image does not have. `scripts/rust-program.sh --forget` removes them. Do that if a test result looks like it comes from old code. `make test-all` does it first, so the tests before a release start from nothing.

`program-sources.sh` prints the SHA-256 of all that push-manager is built from: `hacks/push-manager/daemon`, `window` and `src/ui`, `hack.json`, `VERSION`, `brand.env`, `keys/`, the crates `push-draw`, `push-map`, `push-midi`, `push-rack`, `push-screen` and `push-shm`, the Python helpers in `src/plugins/helper/` and `src/pluginracks/plugin_info.py`, the rack template `scripts/VST/templates/vst3-instrument.adg.xml`, the root `Cargo.toml` and `Cargo.lock`, and `rust-program.sh`. `make -C hacks/push-manager` writes this number and the SHA-256 of the program itself into `push-manager.sources`. `make -C hacks/push-manager plugin-link` writes the same two numbers for `crates/plugin-link` and `plugin-link.so` into `daemon/src/plugins/plugin-link.sources`, and `make -C hacks/push-manager web-view` those for `crates/web-view` into `daemon/src/plugins/window/web-view.sources`. With `check` the script compares all. If one differs, `programs_test.sh` fails. This also happens after a change in `Cargo.toml` or `Cargo.lock` for another program. Then run `make -C hacks/push-manager` and commit both files.

For tests that need more rights, `rust-program.sh` takes two variables: `BOX_OPTIONS` (more options for `docker run`) and `TEST_ARGS` (for `cargo test`). `make -C hacks/push-manager test-rust` uses them for the tests with real drives. These need `--privileged`, because of loop devices, and run one at a time: a `sync` in one test writes out what another test wants to find not written yet.

`NATIVE=1` runs tests and clippy on the processor of this computer, not as x86-64 programs. On a Mac with Apple silicon that is three times as fast, because nothing goes through Rosetta. Our code has nothing in it that depends on the processor. So there are two targets:

- `make -C hacks/push-manager test-rust`: all tests, native. Use it while you work.
- `make -C hacks/push-manager test-rust-long`: tests that take minutes, with `#[ignore]` and a name that begins with `slow_`. Now one: a file of over 4 GB in a ZIP. `make test-all` runs it.
- `make -C hacks/push-manager test-rust-push`: the tests as x86-64 programs, as on the Push. `make test-all` runs both before a release. Under Rosetta it leaves out the tests of restarts and scripts (`live::guard`, `run::`): they start many processes at once, and Rosetta can freeze a program there for minutes. It leaves out the test of memory too (`many_connections_need_little_memory`): Rosetta adds about 9 MB to each process. A Push has no Rosetta.

For tests and clippy, the crates that we use are built with optimization (`[profile.dev.package."*"]` in the root `Cargo.toml`), our own code is not. A test that packs a file of 4 GB into a ZIP took two minutes without it. The programs do not use this profile.

The release check on GitHub builds the programs again. If the result is not the committed ones, it stops.

## bridge/build.sh and bridge/test.sh

`bridge/build.sh OUT` builds our version of yabridge in Docker. `bridge/test.sh OUT` kills the processes of Windows plugins in many ways and checks that the host lives on. See [bridge/README.md](../bridge/README.md).

## Measure the finished push-manager

`hacks/push-manager/test/measure.py` and `load.py` show memory, processor time, and how long others wait for the
disk. They run as root on Linux, also on a Push while no Set plays. The README there explains them.

## contract_test.sh

```sh
make test-hacks                                     # the committed programs
scripts/test/contract_test.sh PUSH_MANAGER          # another build
scripts/test/contract_test.sh PUSH_MANAGER CATALOG  # and another Push Catalog
```

It checks what community hacks rely on: see [contract.md](contract.md). You need Docker. It takes half a minute, and stops itself after two minutes.

## name_test.sh

```bash
bash scripts/test/name_test.sh
```

This test checks that the product's name is only in `brand.env`. It builds a copy of the repo with another name, runs `install.sh` there against a made-up Push, and lists every line that still has the old name. Lines that may keep it are in `scripts/test/old-name-allowed.txt`, each with a reason. The test needs Go, `make` and Python 3, and takes 15 seconds. `push-manager` is not really built. With `FULL=1` it is (Docker, 7 minutes), and the test looks for the old name in it.

**A new name:** change `brand.env`, then run `make brand` (it writes the name into the marked places of `README.md` and `MANUAL.md`), `make -C hacks/push-manager` and `make -C hacks/push-catalog`. Then `make test-scripts`.

## moveover_test.sh

```bash
bash scripts/test/moveover_test.sh
```

It installs the original Push Hack (v0.2.1-alpha, from the history of this repo) and this software over each other on a made-up Push, in each direction, and removes them. After each step the script that starts Push must be right, and the user's hacks, plugins and settings must be the same. Git and Docker, 15 seconds. The clone needs the whole history.

## rehearse_test.sh

```bash
scripts/test/rehearse_test.sh FOLDER          # all
scripts/test/rehearse_test.sh FOLDER setup    # only push-manager -setup
```

The dress rehearsal before a release, with the **real programs** on a made-up Push in a container. It installs the original, then this software over it. Then Push Manager updates itself from a server in the container: a good release goes in; one without a signature, with another key, changed after signing, or older is refused; and one that is signed but does not run is taken back. Then it goes back to the original, to ours again, and uninstalls.

FOLDER has two bench builds and test keys: the first lines of the script say how to make them. Each build takes some minutes, the rehearsal itself about four, the last part alone two. It is not in `make test-all`.

After the uninstall it does the same with `push-manager -setup`, as the installer app does: a new Push, a repair after an AbletonOS update, a cut in the middle, uninstall, and a version that does not come up over the original.

## third-party.sh

```bash
scripts/third-party.sh          # writes THIRD-PARTY.txt
scripts/third-party.sh check    # is it still right?
```

`THIRD-PARTY.txt` has the name and the licence text of everything that others wrote and that is in our programs. Push Manager shows it on its page **About**. Run the script after a change of `Cargo.lock`, `rust-toolchain.toml` or noVNC. It stops if something has no licence text. It needs Rust and Python 3.

## catalog-diff.sh

```bash
scripts/catalog-diff.sh FILE
```

It compares our list of hacks, `catalog/catalog.json`, with another one, such as the original's that you downloaded. It only prints. What is in the list gets installed as root, so a person must look at each new entry and decide.
