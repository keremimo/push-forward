# Compare: Go against Rust

The code that draws, sends MIDI and writes the shared files moves from Go to Rust. The Rust code must do
the same as the Go code. This folder holds what the Go code does today, written down as text, and the
tools that write it. `cargo test` only reads `rec/`: it needs no Go and no Docker.

```bash
crates/compare/record.sh                  # record new. Do it after a change of the Go code
crates/compare/record.sh --check          # record again, name each case that differs from rec/
crates/compare/record.sh --show Home/star # the lines and the pictures of one case
crates/compare/prove.sh                   # put six mistakes into copies of the Go code: the check must see each
crates/compare/bench.sh [RUST_PROGRAM]    # time and memory of one list screen, 10,000 times
```

All need Go and Docker. None contacts a Push, and none opens a real MIDI device.

## How it works

1. `overlay.py` copies `core` and `hacks/push-manager/src` to a temporary folder and changes the copy.
   Each drawing function gets a wrapper that writes down the call. System calls for MIDI go to a stand-in
   for the kernel (`go/seq`). Each write to a shared file is written down after it happened. The script
   stops if a text it wants to change is not there the expected number of times, and if `core/gfx` or
   `core/push3` has a function it does not know. The sources in the repo never change.
2. `go/core` and `go/manager` hold the cases. They are Go tests and run in a container.
3. `compare.py` compares recordings, and checks that the cases reach the Go code. `unreached.txt` lists each
   place that no case reaches, with the reason. A new place that is not in the list is an error.
   `rec/coverage.txt` shows which cases cover which function.

`go test -overlay` would need no copy, but Go cannot measure coverage together with it.

Time, version and random numbers are fixed. Two recordings of the same code are the same, byte for byte.

## The files in `rec/`

| File | What |
|---|---|
| `draw.txt` | Each drawing function of `core/gfx`: chosen cases and 200 random ones. The pixel formats |
| `screens.txt` | Each screen of Push Manager |
| `tables.txt` | Colors, button numbers and small functions of `core/push3`, the font Tamzen |
| `midi_in.txt` | What `alsaseq.Walk` and the read loop make of the kernel's bytes |
| `monitor.txt` | What the MIDI monitor shows for the same bytes |
| `midi_out.txt` | Open, port, name, subscribe, send: each call with its bytes, and each error |
| `manager_out.txt` | What Push Manager sends: start, lights, taps, Home, the device view |
| `ports.txt` | The kernel's port list as text, and the ports found in it. Also lists that are cut or changed |
| `files.txt` | The hook's `framebuf` and `mirror`: missing, short, replaced, in use |
| `manager_files.txt` | `midiflt` and `midipass`: how they are made, taken over and written |

## The lines

Each line is one JSON array. The first word says what it is. `["case", NAME]` starts a case, and all lines
up to the next one belong to it. `icon` and `theme` lines belong to the whole file.

- A number with a point is text (`"0.4"`), so that no bit gets lost.
- A color is `"#rrggbbaa"`, not multiplied with alpha.
- A struct leaves out each field that is zero, empty or false.
- A time is in milliseconds from now.
- A hash is FNV-1a with 64 bits, as 16 hex digits.

**Drawing**

| Line | Meaning |
|---|---|
| `["canvas", W, H, "clear"]` | A new picture, all bytes 0 |
| `["canvas", W, H, "pattern"]` | A new picture. Byte `i` is `(i*7 + i/256*13) mod 256` |
| `["DrawHLine", [ARGUMENTS], RESULT]` | A call, without the picture. A theme is given by its name, an icon by its hash. Calls from inside this call are not written |
| `["pixels", COLOR, [X, Y, LENGTH, ...]]` | Pixels that the screen set by itself between two calls |
| `["end", HASH, FRAME]` | Hash of all bytes of the picture (R, G, B, A), and of the frame for the Push. `null`: there is none |
| `["icon", HASH, W, H, HEX]` | The pixels of a picture that a call uses |
| `["theme", NAME, {...}]` | The colors of a theme |
| `["input", {...}]` | What the screen shows |
| `["leds", [...]]`, `["homeLEDs", {...}]` | The lights that go with the screen |

To test Rust, make the canvas, do the calls in this order, set the `pixels`, and compare the hash of `end`.

**MIDI**

| Line | Meaning |
|---|---|
| `["open", PATH, FLAGS, ERROR]` | Error 0: it worked. The first file number is 100 |
| `["ioctl", FILE, REQUEST, BYTES, ERROR, BYTES AFTER]` | The last one only if the kernel writes back |
| `["write", FILE, BYTES, ERROR]`, `["read", FILE, LENGTH, ERROR]`, `["close", FILE]` | |
| `["at", MS]` | Time since the start of the case, before the next call. Only if it changed |
| `["buffer", BYTES]` | What `Walk` gets |
| `["fixed", TYPE, SOURCE, BYTES]`, `["bytes", TYPE, SOURCE, BYTES]` | The events it gives: 12 data bytes, or SysEx |
| `["do", ...]` | What the case does next |
| `["differs", ...]` | **Rust must not do here what Go does.** See below |

**Shared files**

| Line | Meaning |
|---|---|
| `["store", FILE, OFFSET, LENGTH]` | One write, in the order of the code |
| `["step", NAME, RESULT]` | What the case did |
| `["file", NAME, SIZE, MODE, USER, GROUP, CONTENT]` | `manager_files.txt`: the file after the step, at most 64 bytes. `null` for the size: no such file |
| `["file", SIZE, MODE, CONTENT, HASH]` | `files.txt`: the first 16 bytes, and the hash of all |
| `["now", ...]` | `framebuf`: connected, mode, frame number. `mirror`: connected, number, number of the frame, could be read, hash of the frame |
| `["map", LENGTH, PROTECTION, FLAGS, ERROR]`, `["fallocate", ...]` | The system calls |

## Where Rust must differ

- **Program Change.** Go reads the number from the wrong field. The kernel has it in `value`. Each such event
  in `monitor.txt` has a line `differs` with the right number.
- **SysEx longer than the read buffer** (8148 bytes). The kernel puts the event back and answers EAGAIN, and
  Go's read loop ends. Rust must read on. The kernel gives the same event again for each read with the same
  buffer, so Rust needs a larger buffer to get past it. With the kernel's normal pool of 200 cells such an
  event never arrives: more than 5572 bytes are lost earlier, and the next read gives ENOSPC. The case
  uses a pool of 2000 cells.

The stand-in fills bytes that the kernel does not set with old bytes, not with zeros, as the kernel does.
Code that trusts them fails here.

## What this does not show

- The screen over USB (`core/display/usb.go`). `draw.txt` has the bytes that it sends.
- Text that is not valid UTF-8.
- Values that make Go stop with a panic: rows without height, columns without width, negative scroll.
- A real kernel and a real Push.
- The order of lights where Go takes them from a map: it is random. `homeLEDs` has the lights without an order.
