# Compare: Go against Rust

The code that draws, sends MIDI and writes the shared files moves from Go to Rust. The Rust code must do
the same as the Go code. This folder holds what the Go code does today, written down as text, and the
tools that write it. `cargo test` only reads `rec/`: it needs no Go and no Docker.

```bash
crates/compare/record.sh                  # record new. Do it after a change of the Go code
crates/compare/record.sh --check          # record again, name each case that differs from rec/
crates/compare/record.sh --show Home/star # the lines and the pictures of one case
crates/compare/prove.sh                   # put mistakes into copies of the Go code: the check must see each
crates/compare/bench.sh [RUST_PROGRAM]    # time and memory of one list screen, 10,000 times
crates/compare/fonts.sh [--check]         # write or check the letters for Rust: crates/push-draw/src/fonts.bin
```

All need Go and Docker. None contacts a Push, and none opens a real MIDI device.

## How it works

1. `overlay.py` copies `core` and `hacks/push-manager/src` to a temporary folder and changes the copy.
   Each drawing function gets a wrapper that writes down the call. System calls for MIDI go to a stand-in
   for the kernel (`go/seq`). Each write to a shared file is written down after it happened. The script
   stops if a text it wants to change is not there the expected number of times, if `core/gfx` or
   `core/push3` has a function it does not know, and if a shared file is changed in a place it does not
   know. The sources in the repo never change.
2. `go/core` and `go/manager` hold the cases. They are Go tests and run in a container.
3. `compare.py` compares recordings, and checks that the cases reach the Go code. `unreached.txt` lists each
   place that no case reaches, with the reason. A new place that is not in the list is an error.
   `rec/coverage.txt` shows which cases cover which function. In Push Manager it looks at each function that
   draws, sends or stores, and at each function that calls one of them. It does not look at what calls
   those: that code only decides when.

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
| `surface.txt` | Lights, screen and shared files together: two buttons at once, the tabs, Home and apps, the splash, requests of the page and of hacks |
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

`FromBGR565/every colour` has an `input` line with the rule for its frame. The frame is 163840 words, also the
64 words at the end of each row that the screen does not show.

To test Rust, make the canvas, do the calls in this order, set the `pixels`, and compare the hash of `end`.

**MIDI**

| Line | Meaning |
|---|---|
| `["open", PATH, FLAGS, ERROR]` | Error 0: it worked. The first file number is 100 |
| `["ioctl", FILE, REQUEST, BYTES, ERROR, BYTES AFTER]` | The last one only if the kernel writes back |
| `["write", FILE, BYTES, ERROR]`, `["read", FILE, LENGTH, ERROR]`, `["close", FILE]` | |
| `["at", MS]` | Time since the start of the case, before the next call. Only if it changed |
| `["buffer", BYTES]` | What `Walk` gets. `monitor.txt` has the same case names: its buffers are the ones in `midi_in.txt`, and forwarding to 16:2 is on |
| `["send", BYTES]` | An event that arrives in the kernel: 28 bytes, then the SysEx. In `midi_in.txt`, all before the first `read` arrive before the loop starts |
| `["pool", CELLS]` | The kernel has room for this many cells. Without the line: 200 |
| `["plan", CALL, [ERRORS]]` | The next calls answer these errors, one each. 0: it works |
| `["comes in", BYTES]` | One event for Push Manager |
| `["ports are", NAME, TEXT]` | The kernel's port list from now on. No text: it is the `list` of the case `real/NAME` in `ports.txt` |
| `["writes", [BYTES, ...]]` | All writes of one moment, sorted: Go sends them from several threads, in any order. They come after the other lines of that moment |
| `["fixed", TYPE, SOURCE, BYTES]`, `["bytes", TYPE, SOURCE, BYTES]` | The events it gives: 12 data bytes, or SysEx |
| `["do", ...]` | What the case does next |
| `["do", "sendLEDAnim", BUTTON, KIND, SPEED, SECOND COLOR, COLOR]` | A light that moves between two colors |
| `["differs", ...]` | **Rust must not do here what Go does.** See below |

The stand-in for the kernel reads like this (`snd_seq_read` and `snd_seq_event_dup` in Linux 5.15):

- An event takes one cell, and one more for each 28 bytes (or a part of 28) behind it. An event that finds too
  few free cells is lost. The next read then gives ENOSPC (28), and all that waits is lost too.
- A read copies events while they fit into the buffer of 8192 bytes. It fills SysEx up to a multiple of 28.
  Byte `i` of the buffer, if it is filling, is `(i*29 + 10) mod 256`.
- An event that does not fit stays in front. If it is the first one, the read gives EAGAIN (11).

**Shared files**

| Line | Meaning |
|---|---|
| `["put", NAME, SIZE, FIRST, FILL, LAST]` | The case makes this file, always a new one. FIRST and LAST are bytes. Between them, byte `i` of the file is `(i*3 + FILL) mod 256`, or 0 if FILL is `null` |
| `["folder", MODE, USER, GROUP]` | The folder of the files, from now on. New files get its owner. Without the line it belongs to 0 and 0 |
| `["do", "remove", NAME]` | The case removes it |
| `["do", "wait", MS]` | Time goes on |
| `["do", "WriteFrame", LENGTH]`, `["do", "WritePixels", LENGTH]` | Byte `i` of what is written is `(i*11 + i/256) mod 256`. The same for `POST /api/display/frame` |
| `["do", "mmap fails", ERROR]` | Until `mmap works`, or to the end |
| `["do", "message", TEXT, LINES, MS]` | A message for the screen |
| `["picture", HASH]` | In `surface.txt`: a frame for the Push was made. The hash is that of its 327680 bytes |
| `["given", ...]` | In `surface.txt`: the entries of Home, the tabs, the folder that FILES shows with its files, the presets of BROWSER |
| `["answer", CODE, BODY]` | To the request before it. For a PNG: hash of its pixels, mode, file name |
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
  buffer, so Rust needs a larger buffer to get past it. With the kernel's normal pool of 200 cells this
  cannot happen: all that can wait has at most 5600 bytes. The case uses a pool of 2000 cells.
- **JPEG.** `request/JPEG` has the picture as Go unpacks it. Another program for JPEG may give slightly other
  colors. This is no mistake.
- **Stars of the splash.** After the first frame they may fly in another way, because Rust has other random numbers.
  In `splash/moves` compare the first picture, the times and the number of pictures. The case `stars` in
  `screens.txt` has the random numbers for its own frames.

The stand-in fills bytes that the kernel does not set with old bytes, not with zeros, as the kernel does.
Code that trusts them fails here.

## What this does not show

- The screen over USB (`core/display/usb.go`). `draw.txt` has the bytes that it sends.
- A frame of `mirror` that changes while it is copied. The cases have a file that stays as it is.
- What asks Live or another program: loading a preset or a plugin, the list of a hack's tab.
- Text that is not valid UTF-8.
- Values that make Go stop with a panic: rows without height, columns without width, negative scroll.
- A real kernel and a real Push.
- The order of lights where Go takes them from a map: it is random. `homeLEDs` has the lights without an order.
