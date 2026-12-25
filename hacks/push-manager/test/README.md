# Tests of the whole program

These tests use the finished program `push-manager`, not its source code. The unit tests are in `../src`.

| File | What it does |
|---|---|
| `back.sh` | Makes the Rust part go wrong in every way, and checks that Go answers |
| `compare/run.sh` | Sends the same requests to two builds and compares the answers and the files |
| `contract/` | A small hack that uses `core` from Go's module server. `scripts/test/contract_test.sh` runs it: [what hacks rely on](../../../docs/contract.md) |
| `measure.py` | Measures memory, processor time and duration |
| `load.py` | Measures how long another program must wait for the disk while Push Manager works |

## The way back to Go

```sh
make test-back                    # the program here
test/back.sh --only stuck         # one group only
test/back.sh --only kill PROGRAM  # another program
```

You need Docker, Go and Python 3. A run takes about 1 hour, most of it for `live`. The exit code is 0 if everything is as in the table "The way back, tested" of the plan, 1 if not, and 2 if the test could not run. `JOBS` is the number of containers at the same time (default 2).

| Group | What happens |
|---|---|
| `go-parts` | The file `go-parts` with one name, both, `all`, capitals and a BOM, nonsense, nothing, a pipe, and not readable |
| `kill` | `kill -9` of the Rust part while idle, during an upload, a download, a ZIP and a copy |
| `five` | Five ends in a row: `failed`, no sixth start, all routes work |
| `never`, `list`, `ends` | Builds with another part inside: it never says ready, names other slices, or ends at once |
| `hang` | The Rust part is stopped (SIGSTOP) five times |
| `memfd` | The kernel refuses a program in memory |
| `service` | Push Manager is killed, ended and restarted, also by its service script |
| `stuck` | The Rust part hangs and Push Manager is killed at the same time. The next Push Manager waits for it, Go answers, and Rust answers again when the old part is gone |
| `frozen` | A made-up USB drive whose driver hangs, 26 and 200 requests for it, then two such drives and copies: all other routes answer as before |
| `live` | Live is stopped for **Restart Live**, and Push Manager is killed with `kill -9`: at each step of the restart, at each rename of a plugin, and between two tries to start Live. If the Rust part owns the plugins, it is also killed alone, and together with Push Manager. Nobody starts Push Manager again. Live must run within 30 s, and the marker `live-stopped` must be gone. After the next start, each plugin is old or new, and none is lost. Then: the guard is killed alone, no guard is possible, and the service script says `restart` and `stop` in the middle |
| `owners` | One owner of the plugins prepares a new version and a removal, the next one does the work at **Restart Live**. Owners: the program of the commit `OLDER`, `go-parts` with `plugins`, and the Rust part when it has the plugins. All orders. `state.json` must be the same at the end |
| `turns` | An update and something else in the same moment: adding presets, **Restart Live**, the scan switch, **Prepare for update**. One gets the turn, the other one gets 409 |
| `updates` | Real updates with signed bench releases: to a release with the Rust part, to one whose Rust part ends at once, and back to one without it |

The test does not ask Push Manager who answers. It sends a route with a percent sign in it, which only the Rust part refuses. The groups `live`, `owners` and `turns` use the made-up Push, see "The made-up Push". `updates` and `turns` need the commit in `BEFORE`, and those with the made-up Push the commit in `OLDER`, in the git history. So they do not work in a clone with `--depth 1`.

## Compare two builds

```sh
make test-compare                                  # the program here: Go code against Rust part
make test-compare OLD=/tmp/before NEW=push-manager # two builds
test/compare/run.sh --only links OLD NEW           # one group only
test/compare/run.sh --rust files,-stats OLD NEW    # only these must be Rust
```

You need Docker. A run takes about 40 minutes. It needs no internet when the two images are there (`IMAGE` in `run.sh`, `LIBC` in `push.sh`).

`OLD` and `NEW` are programs. With `:go` at the end, the test writes a file `go-parts` with the text `all`, so the Go code answers. A program that does not know this file ignores it.

`NEW` without `:go` must answer with the Rust part. `--rust` names the finished parts: `files`, `live`, `picture`, `plugins`, `presets`, `updates`. All is the default. `-ROUTE` names a route that stays in Go. To compare two builds that have only Go code, write `NEW:go`.

| Exit code | Meaning |
|---|---|
| 0 | The differences are exactly those in the wanted list |
| 1 | There is another difference, a wanted one did not occur, Go answers where Rust must, or the Rust part of `NEW` ended |
| 2 | The test could not run, an expectation failed with `OLD`, or the wanted list has an unknown number or group |

- `KEEP=folder` keeps all records as JSON.
- `CASES=text` runs only the cases with this text in their name. Use it together with `--only`, to look at one case. If no case has the text, the exit code is 2.
- `JOBS=2` starts fewer containers at the same time. The default is 4.

**Wanted differences** are in `compare/wanted.txt`, one per line: the number from the plan, a space, and the line that the test prints after `DIFFERENT `.

**How it works:** each case gets new, empty disks and its own start of the program. After each request the test looks at all files: type, mode, owner, size, content, and the time for files. It also looks at files that the program keeps open. Things that are chance are made equal first: times of now, random names, the reason in system errors, processor load. Before that, the test checks the numbers of `/api/stats` against its own values.

Two kinds of rules do not depend on the comparison:

- `expect`: what every good program does. If `OLD` does not do it, the case tests nothing, so the exit code is 2.
- `must`: what must be true however the times fall, for example "nothing outside changes" while links are swapped. It counts for `NEW` even if `OLD` breaks it too. Some of these rules hold only for the Rust part. With Go they are printed as a `NOTE`.

**Who answers:** the test does not believe the program. It stops the Rust part (SIGSTOP) and asks each route, with bad requests and with good ones: a real upload, copy, rename and delete, on a drive too. A route that still answers is Go's. One container waits 20 s for that, longer than Go waits for a silent part. After each start of the program the test asks all routes again, for 0.4 s. No line in the wanted list can excuse this.

**Only in containers:** the cases delete, mount and fill disks. `drive.py` ends at once if it does not run as root in a container that `run.sh` made.

### Emulator

If the program ends before the test tells it to, the test prints `THE PROGRAM IS GONE`: the exit status or signal, `oom_kill` of the container, the last step, and the last output of the program. In the result, that case has `BEFORE SIGTERM` or `NOT BY SIGTERM`.

On a Mac with an ARM processor the containers run in Rosetta. It has a bug: a program that reads `/proc/N/cmdline` at the moment when process `N` ends is ended itself, with signal 5 and this text:

```
assertion failed [!readlink_result_self.is_error]: Could not readlinkat /proc/344/exe
(ThreadContextFcntl.cpp:142 was_rosetta_process_invoked_directly)
```

A second text ends with `is_rosetta_process)`. Push Manager looks for Live in this way every 3 seconds, so it happens now and then, more often under load. A Push has no Rosetta: there the read only fails, and the program goes on. The test says when it was the emulator, but the run still counts as failed. Run the group again.

### The made-up Push

The groups `web`, `plugins`, `racks`, `restart`, `folders` and `turns` run on a made-up Push. It is made in the container, by `compare/push.py` and `compare/made.py`:

| Thing | How it is made |
|---|---|
| Live | Small programs with the same paths, arguments and names as on a Push: a launcher that starts `Push3` and `Live`. `/etc/init.d/push3` starts and stops them. `start` says 0 before Live is there, as on a Push. `stop` is `kill -9` |
| Faults of it | Files tell the script to fail, to hang, to say 0 without a Live, to say 1 although Live is gone, to keep the output open, or to wait |
| `Preferences.cfg` | The two layouts of Live 12.3 and 12.4, with scanning on or off, broken, empty, cut, missing. A folder of an older Live is beside it |
| Live's plugin list | A real SQLite file: also locked, damaged, empty, or with a `-wal` file |
| Plugins | Copies of `core/livedevice/vst3/livedevice.so` with other names and parameters, and a very small plugin that takes or refuses presets, ends or hangs. They are really loaded |
| Downloads | An `https` server on 127.0.0.1 with its own certificate. It can break off, wait, send another content or length, and send the program to another address |
| Recipes | `compare/recipes.json`. The test writes them over the real recipes **in a copy of the program**, with the same length. So the test runs the given program itself, not another build. If the real `recipes.json` of this repo is not in the program exactly once, the exit code is 2 |

The image has an older C library than a Push, so the test puts a newer one into the container.

After each of these cases, some rules must be true. No line in the wanted list can excuse them:

- Live runs, and there is no marker (except in the cases where Live cannot start)
- nothing in `replaced/` changed or went away
- each file of the user has the same content, owner, mode, time and place
- no helper and no guard is left
- at most one process owns the plugins

While a job runs, the test asks the page again and again. `done` must not go down, and `step` must be a known text. What counts for the comparison is the end: the page, the racks and all files. JSON files of Push Manager are compared by value, and racks by their unpacked XML.

**Older Go code:** a Go program without the guard (its bytes do not contain `live-guard`) can hang, or leave the Push without Live, when stop or start goes wrong. With such a program, some cases are left out, and their record says so. Some rules are then only a `NOTE`.

### Coverage

| Route | Cases |
|---|---|
| all below | each method; other web sites; `OPTIONS`; wrong addresses; missing, double and badly escaped values; private headers from outside; many requests in one connection; 20 more requests after each kind of refused or cut request; 200 requests at the same time; read-only mode; many actions at the same time; files left open; files in other places |
| `GET /api/roots` | drives, swap folder, folder without a mount, other roots in `hack.json` |
| `GET /api/list` | hidden files, `advanced`, all kinds of entries, hard names, 10,000 entries, order, links |
| `GET /api/download` (file) | ranges and conditions, hard names, not there, not allowed, pipe, device, socket, 3 GB, client that leaves, slow reader, links |
| `GET /api/download` (ZIP) | nested, empty, many and large files, links, pipe, files that go away or get short while they are read, the system that made it |
| `POST /api/upload` | none to many files, names, `relativePath`, places, owner and mode, replacing, limit, client that leaves, 80 MB with a look half way, bad forms, slow and silent clients, full disk, `umask` 077 |
| `POST /api/copy` | files, folders, into itself, links, pipe, other disk inside, 3,000 folders, 250 levels, bad JSON, hard names, full disk, a file that gets shorter meanwhile |
| `POST /api/rename` | files, folders, drives, to another disk, other disk inside, bad JSON, hard names, links |
| `DELETE /api/delete` | files, folders, trees, roots, drives, other disk and bind mount inside, links, hard names |
| all file routes | `advanced=1` gives no right to write; two clients with the same target; a folder and a link change places all the time; a drive can be ejected after each action |
| `POST /api/unmount` | good, busy, not a drive, twice, wrong paths, links |
| `POST /api/upload`, `/api/copy` into `/run/media` itself | with and without `relativePath` |
| `GET /api/stats` | battery, programs, passwords, the disk of the first root, right numbers for processor, memory and disk |
| `GET /api/status` | all fields |
| `GET /api/input/usbhid/status`, `POST /api/input/usbhid` | `modprobe` works, fails, says something, hangs; bad JSON, capitals in the key |
| `GET /api/display/screenshot` | each mode, colours, halves, broken and missing file, new file after the start, fast writer, ten viewers, start and end of a quiet start |
| `GET /api/display/mirror`, `/mirror/frame` | numbers, `since`, nothing new, open once, broken and missing file, 66 ms rule, a writer that is nearly always in the middle of a frame, ten viewers, start and end of a quiet start |
| `/api/plugins`, `/install`, `/cancel` | new, again, update, over the user's own copy, over a changed one, missing preset sets; each fault of the server; not enough space; cancelled in each step; 200 looks at the page during a job; `kill -9` after each rename, then the same work again |
| `/api/plugins/add` | plugins as a folder and in each kind of archive; presets of each kind, also ones that crash or hang the plugin; Windows and Mac plugins; bad paths, links, 20,000 files, 2 GB; a client that leaves |
| `/api/plugins/remove`, `/pack/remove` | taken back, changed bundles, shared, changed and missing presets |
| `/api/plugins/restart`, `/api/vst3` | plugins in, out, replaced and dropped in one restart; both layouts of the settings; stop and start that fail, hang or lie; another process with Live in its arguments; no marker possible; more than 20 s of work; a marker at the start |
| `/api/pluginracks`, `/rebuild` | on, off, again; each change of Live's list; 30 plugins; 371 and 775 parameters; plugins that do not load; files, links and pipes of the user at our names; racks that the user saved over ours |
| `/api/live/plugin-folders`, `/add`, `/remove` | bad names, depth, size, bad files, 40 changes at the same time |
| two or more changes in the same moment | install, **Restart Live**, scan switch, **Prepare for update**: 10 to 500 rounds for each pair. With an update: `back.sh --only turns` |
| `state.json` | no JSON, empty, another version, `null`, a bad note |
| `hack.json` | broken, empty, missing values |
| all other `GET` routes | only status and headers |

**Not covered:**

- real drives with FAT, exFAT or NTFS, and pulling out a drive during an action. So F23 (two names that differ only in capitals) is not covered: a disk of that kind needs more rights than these containers have
- the battery value that comes over MIDI
- F32: another program makes a file with the same name while an upload is saved
- F33, the dates in a ZIP. They differ and mean nothing: Go writes month 0, day 0, the Rust part 1 January 1980
- limits of 5 minutes (a very slow download)
- several form fields with different names (Go gives them in random order)
- `Connection` headers, and clients that close only one direction
- the size of a PNG
- lines in the log
- a Rust part that crashes, and the way back to Go: the tests of the frame do that
- a disk that gives read errors: the test uses files that change while they are read
- memory and time: `measure.py`
- a real Live, a real plugin and real presets of its maker. The made-up ones do only what our code looks at
- a power cut. `kill -9` keeps what the program wrote, a power cut can lose it. Tests in the source code look at the order of `fsync` and rename
- kills between two steps that rename nothing. The test counts renames from outside, and the program can get a little further before it stands still
- no guard possible, when the Rust part owns the plugins
- `GET /api/live/plugin-tree`: it needs a real Live
- anything that needs a Push

## Measure

Both scripts run on Linux as root, on a Push or in a container with `SYS_ADMIN`:

```sh
python3 measure.py ./push-manager:go ./push-manager   # about 4 hours. With :go the Go code answers
python3 load.py ./push-manager:go ./push-manager      # 40 minutes for each program
```

They start a second Push Manager on its own port. It has its own view of the disks: `/data`, `/run/media` and `/tmp` are new folders, and `/dev/snd` is empty. So it cannot touch files of Live or of the installed Push Manager. All files are in one folder, `/data/push-manager-measure-...`, which is removed at the end. Ctrl-C, pressed as often as you like, leaves nothing. After `kill -9` or a power cut the folder stays. The next start names it, and you must delete it.

**The lines about plugins** need the user `ableton`, the program `openssl`, 5 GB of free space, and three files beside `measure.py`:

```sh
cp measure.py load.py compare/made.py ../../../core/livedevice/vst3/livedevice.so FOLDER
cp ../src/plugins/recipes.json FOLDER/recipes-real.json
```

The scripts make the plugins in their own folder, and the measured copy of the program gets a recipe for a server in the script. Live is never restarted, and nothing goes into the real `/data/.vst3`. In a container the C library must be new enough for `livedevice.so` (2.34). `--only idle` and the other lines without "plugin", "vst3" and "racks" need none of this, except the two idle lines with plugins.

**Several rounds:** each line gets a new start of each program, five times, in alternating order. `measure.py` first tries how many requests fill 0.7 s, and then asks both programs so often. You see the middle value, the smallest and the largest, and a word:

| Word | Meaning |
|---|---|
| `same` | The middle does not rise by more than `sees +N`. N is 3 MB for memory. For time it is 5 %, and at least 10 ms (2 ms for a single write) |
| `WORSE` | The middle rises by more, and the smallest value of the second program is above the largest of the first. The line was measured again, and that was true again. With about 70 lines, one is always apart by chance |
| `NOT SURE` | The middle rises by more, but the values overlap. Or only one of two measurements said so, and the middle of both together still rises. This is no fault, but it is open: measure again with `--only` and more `ROUNDS`, or on a quieter machine |
| `better` | There is a gap of at least N between the two programs |

At the end, both scripts count and name the lines with `WORSE`, `NOT SURE` and a broken limit. Exit code: 0 nothing found, 3 only `NOT SURE`, 4 `WORSE` or a broken limit, 1 the script could not go on.

`limit` compares with the plan: 20 MB more memory, 50 ms for a write, 64 MB that wait for the disk. A broken limit is measured again, and counts only if it is broken again. Else it is `NOT SURE`. `BROKEN, by OLD too`: something else can be the reason. The number of MB that wait counts all programs of the machine.

What the times in `measure.py` cannot show:

- **`512 MB up`** is the real time, and it decides. We send at 200 MB/s at most. So a program that got slower, but still takes 200 MB/s, has the same time here. Its processor time can show it. `time the program held us up` is the same time without our waits. It is only shown and gets no word: a pause there often costs nothing, because we would have waited anyway.
- **`/api/stats`** waits about 250 ms by design, to see how busy the processor is. Its time is mostly this wait, so look at its processor time.
- **`the page opened`** asks for `/api/stats` too, but its time is without that request. Its processor time and memory are with it.

**Live comes first:**

- The scripts stop if Live plays or records. They ask the installed Push Manager once a second. When a Set starts to play, they stop at once and remove all they made. If Live runs and there is no answer, you must give `--nobody-plays`.
- They write test files and send uploads at 200 MB/s at most. And they never call `sync` for all disks. A copy by the program itself is as fast as the program is.
- They stop if there is not enough free space. At least 1 GB stays free.
- `load.py --test-set-plays` counts dropouts in a Set that plays and records. Use a Set made for the test only.

More options:

- `--folder F` is another place for the folder. It must be on the disk that you want to measure.
- `--only TEXT` measures only the lines with this text (`measure.py`). `idle` means the first lines. The names have the full sizes, also with `SCALE`. A text that fits no line is an error.
- `ROUNDS=9` changes the number of rounds.
- `REST=1 IDLE=3 SCALE=0.05` makes both scripts short. Use this only to try them.
- Compare only values from the same machine. On a Mac the containers are emulated, so memory and time there are not those of a Push.
