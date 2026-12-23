"""Makes a copy of today's Go code that writes down what it does. The repo is not
changed. A copy and not `go test -overlay`: Go's cover does not read an overlay. If the
code does not look as expected (a new drawing function, another count of system
calls), this stops: then look at the change, add cases, and correct the numbers here.

overlay.py ROOT OUT [bench]: ROOT has core/ and hacks/push-manager/src, OUT gets the
same. bench: no recording, only the test for bench.sh."""
import json
import os
import re
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
MODULE = "github.com/federico-pepe/ableton-push-hack/core"
SRC = "hacks/push-manager/src"

# Exported functions by package. draws: gets a wrapper. gives: a number or a text, the cases
# write it down. stays: not moved to Rust (plan, "Decisions").
FUNCTIONS = {
    "core/gfx": {"draws": "DrawIcon FillRect"},
    "core/gfx/text": {"draws": "Draw DrawScaled", "gives": "Truncate Width WidthScaled", "stays": "DrawWith NewFace WidthWith"},
    "core/gfx/widgets": {
        "draws": "DimImage DrawArc DrawBorder DrawBotStrip DrawBreadcrumbBar DrawEnvelope DrawFader DrawHLine DrawHeader DrawKVRows"
                 " DrawKnob DrawKnobArc DrawKnobFull DrawListCols DrawListRows DrawMeter DrawMeterV DrawOnOffBox DrawPadGrid"
                 " DrawScrollbar DrawScrollbarH DrawStatusBar DrawTouchHeader DrawVLine RenderList RenderListH"},
    "core/gfx/layout": {"gives": "ColSpan ColWidth Content"},
    "core/push3": {"gives": "CCEncoderN CCScreenBotN CCScreenTopN ClampInt ColorByName ColorForIndex DecodeRel IsEncoderCC IsPadNote"
                            " IsRGBButton NoteEncoderTouchN PadCoord PadNote ScaleVal"},
}
# System calls in core/alsaseq
CALLS = {"Open": 1, "Read": 1, "Write": 2, "Syscall": 6, "Close": 2}
CLIENTS, UPTIME = '"/proc/asound/seq/clients"', '"/proc/uptime"'

# file: (text, count, new text). No new lines: coverage is shown with the lines of the real files. store() after
# a change of a shared file: so the order of the changes is recorded.
CHANGES = {
    "core/alsaseq/client.go": [('\t"syscall"\n', 1, '\tsyscall "%s/rec/seq"\n' % MODULE)],
    "core/alsaseq/event.go": [('\t"syscall"\n', 1, '\tsyscall "%s/rec/seq"\n' % MODULE)],
    "core/alsaseq/reader.go": [('import "syscall"\n', 1, 'import syscall "%s/rec/seq"\n' % MODULE)],
    "core/alsaseq/ports.go": [("(" + CLIENTS, 2, "(recClients")],
    "core/alsaseq/bootsettle.go": [("(" + UPTIME, 1, "(recUptime")],
    "core/display/shm.go": [
        ("syscall.Mmap(", 1, "recMmap("),
        ("binary.LittleEndian.PutUint32(data[offMode:], ModePassthrough)", 1, '{}; recStore("framebuf", offMode, 4)'),
        ("binary.LittleEndian.PutUint32(s.buf[offMode:], mode)", 1, '{}; recStore("framebuf", offMode, 4)'),
        ("binary.LittleEndian.PutUint32(s.buf[offMode:], to)", 1, '{}; recStore("framebuf", offMode, 4)'),
        ("copy(s.buf[offPixels:], frame)", 1, '{}; recStore("framebuf", offPixels, len(frame))'),
        ("copy(s.buf[offPixels+FrameBytes:], frame)", 1, '{}; recStore("framebuf", offPixels+FrameBytes, len(frame))'),
        ("copy(s.buf[offPixels:], pixels)", 1, '{}; recStore("framebuf", offPixels, len(pixels))'),
        ("binary.LittleEndian.PutUint32(s.buf[offFrameSeq:], seq)", 2, '{}; recStore("framebuf", offFrameSeq, 4)'),
    ],
    "core/display/mirror.go": [("syscall.Mmap(", 1, "recMmap(")],
    SRC + "/midi.go": [
        ("syscall.Mmap(", 1, "recMmap("),
        ("(" + UPTIME, 1, "(recUptime"),
        ("syscall.Close(oldFd)", 1, "seq.Close(oldFd)"),
        ('	"syscall"\n	"time"\n', 1, '	"syscall"; "%s/rec/seq"\n	"time"\n' % MODULE),
        ("binary.LittleEndian.PutUint32(data[0:4], midiFiltMagic)", 1, '{}; recStore("midiflt", 0, 4)'),
        ("\t\tdata[4] = 0 // enabled=0", 1, '\t\tdata[4] = 0; recStore("midiflt", 4, 1) // enabled=0'),
        ("\t\tdata[i] = 0\n", 1, '\t\tdata[i] = 0; recStore("midiflt", i, 1)\n'),
        ("data[midiFiltPassOff+cc/8] |= 1 << (cc % 8)", 1, '{}; recStore("midiflt", midiFiltPassOff+cc/8, 1)'),
        ("\t\tledsCleared.Store(true)\n\t\tdata[4] = 1\n", 1, '\t\tledsCleared.Store(true)\n\t\tdata[4] = 1; recStore("midiflt", 4, 1)\n'),
        ("\t\tdata[4] = 0\n\t\tsetMidiFiltPass(data, nil)\n", 1, '\t\tdata[4] = 0; recStore("midiflt", 4, 1)\n\t\tsetMidiFiltPass(data, nil)\n'),
    ],
    SRC + "/surface_io.go": [
        ("data[4] = map[bool]byte{true: 1, false: 0}[on]", 1, '{}; recStore("midiflt", 4, 1)')],
    SRC + "/release.go": [
        ("\t\tdata[4] = 0\n", 1, '\t\tdata[4] = 0; recStore("midiflt", 4, 1)\n')],
    SRC + "/midipass.go": [
        ("syscall.Mmap(", 1, "recMmap("),
        ("\t\tclear(data)\n", 1, '\t\tclear(data); recStore("midipass", 0, len(data))\n'),
        ("binary.LittleEndian.PutUint32(data, midiPassMagic)", 1, '{}; recStore("midipass", 0, 4)'),
        ("copy(data[midiPassHiOff:], hi)", 1, '{}; recStore("midipass", midiPassHiOff, len(hi))'),
        ("data[midiPassPads] = pads", 1, '{}; recStore("midipass", midiPassPads, 1)'),
    ],
    # Each screen ends here
    SRC + "/display.go": [("func imageToBGR565(img image.Image) []byte {", 1, "func goImageToBGR565(img image.Image) []byte {")],
}

ADDED = {
    "core/alsaseq/zrec.go": """package alsaseq

var recClients, recUptime = %s, %s

// RecClients: read the list of ports here.
func RecClients(path string) { recClients = path }

// RecUptime: read the time since the start here.
func RecUptime(path string) { recUptime = path }
""" % (CLIENTS, UPTIME),
    "core/display/zrec.go": """//go:build linux

package display

import (
	"syscall"

	"MODULE/rec"
)

var recRefused syscall.Errno

// RecMmap: mmap answers with this error. 0: works.
func RecMmap(e syscall.Errno) { recRefused = e }

func recMmap(fd int, offset int64, length, prot, flags int) ([]byte, error) {
	rec.Line("map", length, prot, flags, int(recRefused))
	if recRefused != 0 {
		return nil, recRefused
	}
	return syscall.Mmap(fd, offset, length, prot, flags)
}

func recStore(file string, at, n int) { rec.Line("store", file, at, n) }
""",
    SRC + "/zrec.go": """package main

import (
	"image"
	"syscall"

	"MODULE/rec"
)

var (
	recUptime  = "/proc/uptime"
	recRefused syscall.Errno // mmap answers with this error. 0: works
)

func recMmap(fd int, offset int64, length, prot, flags int) ([]byte, error) {
	rec.Line("map", length, prot, flags, int(recRefused))
	if recRefused != 0 {
		return nil, recRefused
	}
	return syscall.Mmap(fd, offset, length, prot, flags)
}

func recStore(file string, at, n int) { rec.Line("store", file, at, n) }

func imageToBGR565(img image.Image) []byte {
	px := goImageToBGR565(img)
	if m, ok := img.(*image.NRGBA); ok {
		rec.End(m, px[:dispFrameB])
	}
	return px
}
""",
    SRC + "/update/zrec.go": """package update

// RecPhase puts an Applier in a phase.
func (a *Applier) RecPhase(phase, version, err string) { a.set(phase, version, err) }
""",
}


def stop(text):
    sys.exit("overlay.py: " + text)


def split(text):
    """At commas that are not inside brackets."""
    parts, level, start = [], 0, 0
    for i, c in enumerate(text):
        level += (c in "([{") - (c in ")]}")
        if c == "," and level == 0:
            parts.append(text[start:i].strip())
            start = i + 1
    return [p for p in parts + [text[start:].strip()] if p]


def signature(line):
    """name, arguments, what it gives back: from the first line of a function."""
    name = re.match(r"func (\w+)\(", line).group(1)
    start = level = line.index("(")
    level = 0
    for i in range(start, len(line)):
        level += (line[i] == "(") - (line[i] == ")")
        if level == 0:
            return name, line[start + 1:i], line[i + 1:].rstrip().removesuffix("{").strip()
    stop("cannot read: " + line)


def wrapper(line):
    name, args, gives = signature(line)
    names = [a.split()[0] for a in split(args)]
    if names[0] != "img":
        stop("%s: first argument is not img" % name)
    call = "go%s(%s)" % (name, ", ".join(names))
    said = names[1:]
    if name == "DrawPadGrid":  # colours, not a function
        said[-1] = "recCells(cols, rows, colorAt)"
    enter = "recDone := rec.Enter(%s)" % ", ".join(['"%s"' % name, "img"] + said)
    body = [enter, "recOut := " + call, "recDone(recOut)", "return recOut"] if gives else [enter, call, "recDone()"]
    return "func %s(%s) %s{\n\t%s\n}\n" % (name, args, gives + " " if gives else "", "\n\t".join(body))


CELLS = """
// recCells: the colour of each cell, row by row.
func recCells(cols, rows int, colorAt func(col, row int) color.NRGBA) []color.NRGBA {
	var c []color.NRGBA
	for row := 0; row < rows; row++ {
		for col := 0; col < cols; col++ {
			c = append(c, colorAt(col, row))
		}
	}
	return c
}
"""


def sources(root, folder):
    d = os.path.join(root, folder)
    return sorted(folder + "/" + f for f in os.listdir(d) if f.endswith(".go") and not f.endswith("_test.go"))


def main():
    root, out = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    bench = sys.argv[3:] == ["bench"]
    texts = {}  # path: new text
    skip = shutil.ignore_patterns(".sdk", ".build", "node_modules")
    for folder in ("core", SRC):
        shutil.copytree(os.path.join(root, folder), os.path.join(out, folder), ignore=skip)
    root = out  # from here on the copy only

    def read(path):
        if path not in texts:
            with open(os.path.join(root, path)) as f:
                texts[path] = f.read()
        return texts[path]

    def add(path, text):
        if os.path.exists(os.path.join(root, path)):
            stop("%s is already in the repo" % path)
        texts[path] = text.replace("MODULE", MODULE)

    def add_folder(ours, theirs):
        for f in sorted(os.listdir(os.path.join(HERE, "go", ours))):
            with open(os.path.join(HERE, "go", ours, f)) as g:
                name = "zrec_" + f if theirs == SRC else f
                add(theirs + "/" + name, g.read())

    if bench:
        add_folder("bench", SRC)
    else:
        for folder, kinds in FUNCTIONS.items():
            want = {n: kind for kind, names in kinds.items() for n in names.split()}
            found, wrappers = {}, []
            for path in sources(root, folder):
                text = read(path)
                for line in re.findall(r"^func [A-Z]\w*\(.*$", text, re.M):
                    name = signature(line)[0]
                    found[name] = path
                    if want.get(name) == "draws":
                        if "img *image.NRGBA" not in line:
                            stop("%s does not draw any more" % name)
                        wrappers.append(wrapper(line))
                        text = text.replace("\nfunc %s(" % name, "\nfunc go%s(" % name)
                    elif "*image.NRGBA" in line and want.get(name) != "stays":
                        stop("%s draws, but FUNCTIONS does not say so" % name)
                texts[path] = text
            if set(found) != set(want):
                stop("%s: functions that are new or gone: %s. Add cases and correct FUNCTIONS" % (folder, sorted(set(found) ^ set(want))))
            if wrappers:
                body = "\n".join(wrappers)
                if "recCells" in body:
                    body += CELLS
                imports = ["image"] + ["image/color"] * ("color." in body)
                add(folder + "/zrec.go", "package %s\n\nimport (\n%s\n\t\"MODULE/rec\"\n)\n\n%s"
                    % (folder.split("/")[-1], "".join('\t"%s"\n' % i for i in imports), body))

        alsa = {p: read(p) for p in sources(root, "core/alsaseq")}
        for call, n in CALLS.items():
            have = sum(t.count("syscall.%s(" % call) for t in alsa.values())
            if have != n:
                stop("core/alsaseq: %d times syscall.%s, not %d" % (have, call, n))
        for path, text in alsa.items():
            if '"syscall"' in text and path not in CHANGES:
                stop("%s has system calls: add it to CHANGES" % path)

        for path, changes in CHANGES.items():
            text = read(path)
            lines = text.count("\n")
            for old, n, new in changes:
                if text.count(old) != n:
                    stop("%s: %d times, not %d: %s" % (path, text.count(old), n, old.strip()))
                text = text.replace(old, new.replace("{}", old) if new.startswith("{};") else new)
            if text.count("\n") != lines:
                stop("%s: other lines" % path)
            texts[path] = text

        for path, text in ADDED.items():
            add(path, text)
        consts = re.findall(r"^\t((?:CC|Note|PadNote)\w+)\s*= \d+", read("core/push3/buttons.go"), re.M)
        if len(consts) < 90:
            stop("core/push3/buttons.go: only %d numbers found" % len(consts))
        add("core/push3/zrec.go", "package push3\n\n// RecConsts are the numbers of buttons.go.\nvar RecConsts = []struct {\n\tName  string\n\tValue int\n}{\n%s}\n"
            % "".join('\t{"%s", %s},\n' % (c, c) for c in consts))
        for ours, theirs in (("rec", "core/rec"), ("seq", "core/rec/seq"), ("core", "core/rec/cases"), ("manager", SRC)):
            add_folder(ours, theirs)
        with open(os.path.join(out, "functions.json"), "w") as f:
            json.dump(FUNCTIONS, f)

    for path, text in texts.items():
        path = os.path.join(out, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)


if __name__ == "__main__":
    main()
