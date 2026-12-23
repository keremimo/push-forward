# Tests of the whole program

These tests use the finished program `push-manager`, not its source code. The unit tests are in `../src`.

| File | What it does |
|---|---|
| `compare/run.sh` | Sends the same requests to two builds and compares the answers and the files |
| `measure.py` | Measures memory, processor time and duration |
| `load.py` | Measures how long another program must wait for the disk while Push Manager works |

## Compare two builds

```sh
make test-compare                                  # the program here: Go code against Rust part
make test-compare OLD=/tmp/before NEW=push-manager # two builds
test/compare/run.sh --only links OLD NEW           # one group only
```

You need Docker. A run takes about 4 minutes. It needs no internet when the image is there.

`OLD` and `NEW` are programs. With `:go` at the end, the test writes a file `go-parts` with the text `all`, so the Go code answers. A program that does not know this file ignores it.

| Exit code | Meaning |
|---|---|
| 0 | The differences are exactly those in the wanted list |
| 1 | There is another difference, or a wanted one did not occur |
| 2 | The test could not run, or an expectation failed with `OLD` |

- `KEEP=folder` keeps all records as JSON.
- `JOBS=2` starts fewer containers at the same time. The default is 4.

**Wanted differences** are in `compare/wanted.txt`, one per line: the number from the plan, a space, and the line that the test prints after `DIFFERENT `.

**How it works:** each case gets new, empty disks and its own start of the program. After each request the test looks at all files: type, mode, owner, size, content, and the time for files. It also looks at files that the program keeps open. Things that are chance are made equal first: times of now, random names, the text of system errors, processor load.

Two kinds of rules do not depend on the comparison:

- `expect`: what every good program does. If `OLD` does not do it, the case tests nothing, so the exit code is 2.
- `must`: what must be true however the times fall, for example "nothing outside changes" while links are swapped. It counts for `NEW` even if `OLD` breaks it too. Some of these rules hold only for the Rust part. With Go they are printed as a `NOTE`.

If the Rust part ends, or Go answers in its place without being asked, the case fails.

**Only in containers:** the cases delete, mount and fill disks. `drive.py` ends at once if it does not run as root in a container that `run.sh` made.

### Coverage

| Route | Cases |
|---|---|
| all below | each method; other web sites; `OPTIONS`; wrong addresses; missing, double and badly escaped values; private headers from outside; many requests in one connection; 200 requests at the same time; read-only mode; many actions at the same time |
| `GET /api/roots` | drives, swap folder, folder without a mount, other roots in `hack.json` |
| `GET /api/list` | hidden files, `advanced`, all kinds of entries, hard names, 10,000 entries, order, links |
| `GET /api/download` (file) | ranges and conditions, hard names, not there, not allowed, pipe, device, socket, 3 GB, client that leaves, slow reader, links |
| `GET /api/download` (ZIP) | nested, empty, many and large files, links, pipe, file that cannot be read |
| `POST /api/upload` | none to many files, names, `relativePath`, places, owner and mode, replacing, limit, client that leaves, 80 MB with a look half way, bad forms, slow and silent clients, full disk |
| `POST /api/copy` | files, folders, into itself, links, pipe, other disk inside, 3,000 folders, bad JSON, hard names, full disk |
| `POST /api/rename` | files, folders, drives, to another disk, other disk inside, bad JSON, hard names, links |
| `DELETE /api/delete` | files, folders, trees, roots, drives, other disk and bind mount inside, links, hard names |
| all file routes | a folder and a link change places all the time; a drive can be ejected after each action |
| `POST /api/unmount` | good, busy, not a drive, twice, wrong paths |
| `GET /api/stats` | battery, programs, passwords, the disk of the first root |
| `GET /api/status` | all fields |
| `GET /api/input/usbhid/status`, `POST /api/input/usbhid` | `modprobe` works, fails, says something, hangs; bad JSON |
| `GET /api/display/screenshot` | each mode, colours, halves, broken and missing file, new file after the start, fast writer, ten viewers |
| `GET /api/display/mirror`, `/mirror/frame` | numbers, `since`, broken and missing file, 66 ms rule, fast writer, ten viewers |
| `hack.json` | broken, empty, missing values |
| all other `GET` routes | only status and headers |

**Not covered:**

- real drives with FAT, exFAT or NTFS, and pulling out a drive during an action
- the battery value that comes over MIDI
- limits of 5 minutes (a very slow download)
- a program that starts with another `umask`
- several form fields with different names (Go gives them in random order)
- `Connection` headers, and clients that close only one direction
- the size of a PNG
- lines in the log
- a Rust part that crashes, and the way back to Go: the tests of the frame do that
- memory and time: `measure.py`
- anything that needs a Push

## Measure

Both scripts run on Linux as root, on a Push or in a container with `SYS_ADMIN`:

```sh
python3 measure.py ./push-manager      # 25 minutes. With :go the Go code answers
python3 load.py ./push-manager         # 15 minutes
```

They start a second Push Manager on its own port. It has its own view of the disks: `/data`, `/run/media` and `/tmp` are new folders, and `/dev/snd` is empty. So it cannot touch files of Live or of the installed Push Manager. All files are in one folder, `/data/push-manager-measure-...`, which is removed at the end. After `kill -9` the folder stays, and you must delete it. The scripts need up to 6.5 GB of free space and stop if there is less.

- A second argument is another place for the folder. It must be on the disk that you want to measure.
- `IDLE=2 SCALE=0.05 python3 measure.py ...` and `ROUNDS=1 SCALE=0.05 python3 load.py ...` take under one minute. Use this only to try the scripts.
- `load.py` writes a lot. On a Push, do not run it during a recording that you want to keep.
- Compare only values from the same machine. On a Mac the containers are emulated, so memory and time there are not those of a Push.
