#!/bin/sh
# Shows that record.sh --check sees a mistake: changes one thing in a copy of the Go code, and the check
# must name the right case. Run it after a change of record.sh, overlay.py or compare.py.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
BAD=0

# copy: the Go code again, without mistakes
copy() {
    rm -rf "$TMP/copy"
    mkdir -p "$TMP/copy/hacks/push-manager"
    cp -R "$ROOT/core" "$TMP/copy/core"
    cp -R "$ROOT/hacks/push-manager/src" "$TMP/copy/hacks/push-manager/src"
}

# prove WHAT FILE OLD NEW CASE...: each CASE is a line that the check must print
prove() {
    WHAT=$1 FILE=$2 OLD=$3 NEW=$4
    shift 4
    copy
    python3 -c '
import sys
path, old, new = sys.argv[1:]
text = open(path).read()
if text.count(old) != 1:
    sys.exit("%s: %d times: %s" % (path, text.count(old), old))
open(path, "w").write(text.replace(old, new))' "$TMP/copy/$FILE" "$OLD" "$NEW"
    CODE=0
    "$HERE/record.sh" --from "$TMP/copy" --check >"$TMP/said" 2>"$TMP/log" || CODE=$?
    OK=1
    [ $CODE = 1 ] || OK=0
    for c in "$@"; do
        grep -qxF -- "$c" "$TMP/said" || { echo "  not named: $c"; OK=0; }
    done
    if [ $OK = 1 ]; then
        echo "ok: $WHAT: $(tail -1 "$TMP/said" | grep -o '^[0-9]* cases differ' || echo seen), among them: $1"
    else
        echo "NOT SEEN: $WHAT (exit $CODE)"
        tail -5 "$TMP/log" "$TMP/said"
        BAD=1
    fi
}

prove "one pixel in a function" core/gfx/widgets/kvrow.go \
    'text.Draw(img, 8+labelW, y+rowH-4' 'text.Draw(img, 9+labelW, y+rowH-4' "draw.txt: DrawKVRows/all"
prove "one pixel that a screen sets itself" hacks/push-manager/src/home.go \
    'drawStar(img, x+homeColW-18, 46, 7, homeAmber)' 'drawStar(img, x+homeColW-18, 45, 7, homeAmber)' "screens.txt: Home/star"
prove "one byte of an ioctl" core/alsaseq/client.go \
    'c.port

	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, uintptr(c.fd),
		IoctlSubscribePort' 'c.port + 1

	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, uintptr(c.fd),
		IoctlSubscribePort' "midi_out.txt: open/all steps" "midi_out.txt: subscribe/error 16"
prove "frame number before the pixels" core/display/shm.go \
    '	copy(s.buf[offPixels:], pixels)
	seq := binary.LittleEndian.Uint32(s.buf[offFrameSeq:]) + 1
	binary.LittleEndian.PutUint32(s.buf[offFrameSeq:], seq)
' '	seq := binary.LittleEndian.Uint32(s.buf[offFrameSeq:]) + 1
	binary.LittleEndian.PutUint32(s.buf[offFrameSeq:], seq)
	copy(s.buf[offPixels:], pixels)
' "files.txt: framebuf/frames and modes"
prove "pads flag before the list of buttons" hacks/push-manager/src/midipass.go \
    '	copy(data[midiPassHiOff:], hi)
	data[midiPassPads] = pads
' '	data[midiPassPads] = pads
	copy(data[midiPassHiOff:], hi)
' "manager_files.txt: make"
prove "two lights in another order" hacks/push-manager/src/led_restore.go \
    '	_ = c.SendCC(dst, 0, cc, 127)
	time.Sleep(40 * time.Millisecond)
	_ = c.SendCC(dst, 0, cc, 0)
' '	_ = c.SendCC(dst, 0, cc, 0)
	time.Sleep(40 * time.Millisecond)
	_ = c.SendCC(dst, 0, cc, 127)
' "manager_out.txt: taps/help and mixer"
prove "Home covers Live without a picture" hacks/push-manager/src/surface_io.go \
    'func (d *deviceIO) homeCover(v homeView) {
	if err := shmWritePixels(imageToBGR565(renderHome(v))); err != nil {' 'func (d *deviceIO) homeCover(v homeView) {
	if err := error(nil); err != nil {' "surface.txt: Home/open and back" "surface.txt: Home/no files"
prove "two buttons together write 2, not 1" hacks/push-manager/src/midi.go \
    'data[4] = 1
						newState = true' 'data[4] = 2
						newState = true' "surface.txt: chord/Shift and Settings, on and off"
prove "buttons stay ours after a load" hacks/push-manager/src/ui_shadow.go \
    'filt[4] = 0' 'filt[4] = 1' "surface.txt: Shadow UI/after a load, messages wait: false"
prove "splash at double speed" hacks/push-manager/src/splash_stars.go \
    'int(time.Since(start) / time.Millisecond)' 'int(2 * time.Since(start) / time.Millisecond)' "surface.txt: splash/moves"
prove "a late message gives back an old mode" hacks/push-manager/src/display.go \
    '			hasActive = false
			mu.Unlock()
			if err := shmSetMode(restoreMode)' '			mu.Unlock()
			if err := shmSetMode(restoreMode)' "manager_files.txt: messages and modes"
prove "the monitor stays open behind another tab" hacks/push-manager/src/ui_shadow.go \
    '			} else {
				mp.monitor = false
			}' '			}' "surface.txt: Shadow UI/monitor, another tab and back"

# A new way to change a shared file: nothing can be recorded, so it must stop (exit 2) and show the line
copy
printf 'package main\n\nfunc recNew() {\n\tm := ensureMidiFilt()\n\tm[4] = 1\n}\n' >"$TMP/copy/hacks/push-manager/src/new.go"
CODE=0
"$HERE/record.sh" --from "$TMP/copy" --check >"$TMP/said" 2>&1 || CODE=$?
if [ $CODE = 2 ] && grep -q 'm\[4\] = 1' "$TMP/said"; then
    echo "ok: a write to midiflt that overlay.py does not know: it stops"
else
    echo "NOT SEEN: a write that overlay.py does not know (exit $CODE)"
    BAD=1
fi
[ $BAD = 0 ] && echo "Every mistake was seen"
exit $BAD
