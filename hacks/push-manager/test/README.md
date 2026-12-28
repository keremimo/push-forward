# Tests of the whole program

These tests use the finished program `push-manager`, not its source code. The unit tests are in
`../daemon/src`: `make test-rust` runs them.

| File | What it does |
|---|---|
| `contract/` | A small hack, and the requests of the hacks out there, recorded. `scripts/test/contract_test.sh` runs it: [what hacks rely on](../../../docs/contract.md) |
| `measure.py` | Measures memory, processor time and duration |
| `load.py` | Measures how long another program must wait for the disk while Push Manager works |
| `made.py` | Plugins, presets and a server that the two scripts above make |

## Measure

Both scripts run on Linux as root, on a Push or in a container with `SYS_ADMIN`:

```sh
python3 measure.py ./before ./push-manager   # two programs, about 4 hours
python3 load.py ./before ./push-manager      # 40 minutes for each program
```

They start a second Push Manager on its own port. It has its own view of the disks: `/data`, `/run/media` and `/tmp` are new folders, and `/dev/snd` is empty. So it cannot touch files of Live or of the installed Push Manager. All files are in one folder, `/data/push-manager-measure-...`, which is removed at the end. Ctrl-C, pressed as often as you like, leaves nothing. After `kill -9` or a power cut the folder stays. The next start names it, and you must delete it.

**The lines about plugins** need the user `ableton`, the program `openssl`, 5 GB of free space, and three files beside `measure.py`:

```sh
cp measure.py load.py made.py ../../../crates/push-device/plugin/livedevice.so FOLDER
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
