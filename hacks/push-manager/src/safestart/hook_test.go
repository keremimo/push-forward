package safestart

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

const (
	mapsPlain = "7f00-7f01 r-xp 00000000 08:01 1 /opt/push3/Push3\n"
	mapsHook  = mapsPlain + "7f02-7f03 r-xp 00000000 08:01 2 /data/push-hack/hacks/push-display/push_hook.so\n"
	envPlain  = "PYTHONHOME=/opt/x\x00"
	envHook   = envPlain + "LD_PRELOAD=/data/push-hack/hacks/push-display/push_hook.so\x00"
	cannot    = "cannot be read"
)

type proc struct{ comm, cmdline, maps, environ string }

func push3(maps, environ string) proc {
	return proc{"Push3", "/opt/push3/Push3\x00--x\x00", maps, environ}
}

// procs makes a made-up /proc. cannot: root reads all but a folder.
func procs(t *testing.T, list ...proc) string {
	t.Helper()
	dir := t.TempDir()
	for i, p := range list {
		d := filepath.Join(dir, fmt.Sprint(70+i))
		for name, text := range map[string]string{"comm": p.comm + "\n", "cmdline": p.cmdline, "maps": p.maps, "environ": p.environ} {
			err := os.MkdirAll(d, 0o755)
			if text == cannot || text == cannot+"\n" {
				err = errors.Join(err, os.Mkdir(filepath.Join(d, name), 0o755))
			} else {
				err = errors.Join(err, os.WriteFile(filepath.Join(d, name), []byte(text), 0o444))
			}
			if err != nil {
				t.Fatal(err)
			}
		}
	}
	return dir
}

func TestHookIn(t *testing.T) {
	plain, hooked := push3(mapsPlain, envPlain), push3(mapsHook, envHook)
	live := proc{"MainThread", "/opt/push3/Live\x00", mapsHook, envHook}
	launcher := proc{"XPython3Exe", "/opt/push3/XPython3Exe\x00/opt/push3/push3-launcher.pyc\x00", mapsHook, envHook}
	for name, c := range map[string]struct {
		list []proc
		want Hook
	}{
		"nothing runs":              {nil, HookGone},
		"only others have it":       {[]proc{live, launcher}, HookGone},
		"log of Push3 is open":      {[]proc{{"tail", "tail\x00/opt/push3/Push3.log\x00", mapsPlain, envPlain}}, HookGone},
		"no hook":                   {[]proc{live, launcher, plain}, HookNo},
		"hook":                      {[]proc{hooked}, HookYes},
		"hook file replaced":        {[]proc{push3(mapsPlain+"7f02-7f03 r-xp 0 08:01 2 /data/x/push_hook.so (deleted)\n", envPlain)}, HookYes},
		"by command line":           {[]proc{{"MainThread", "/opt/push3/Push3\x00", mapsHook, envPlain}}, HookYes},
		"maps cannot be read":       {[]proc{push3(cannot, envPlain)}, HookUnknown},
		"environ cannot be read":    {[]proc{push3(mapsPlain, cannot)}, HookUnknown},
		"just started, not loaded":  {[]proc{push3(mapsPlain, envHook)}, HookYes},
		"just started, nothing yet": {[]proc{push3(mapsPlain, "")}, HookUnknown},
		"ended, not collected":      {[]proc{push3("", "")}, HookUnknown},
		"name cannot be read":       {[]proc{plain, {cannot, cannot, mapsPlain, envPlain}}, HookUnknown},
		"two, one has it":           {[]proc{plain, push3(cannot, cannot), hooked, plain}, HookYes},
		"two, one cannot be read":   {[]proc{plain, push3(cannot, envPlain), plain}, HookUnknown},
	} {
		if got := HookIn(procs(t, c.list...)); got != c.want {
			t.Errorf("%s: %v, want %v", name, got, c.want)
		}
	}
	if got := HookIn(filepath.Join(t.TempDir(), "no")); got != HookUnknown {
		t.Errorf("no /proc: %v", got)
	}
}

// All combinations. "ready" is wrong = the Push freezes in the update.
func TestPreparedTable(t *testing.T) {
	type key struct {
		hook        string
		runs, quiet bool
	}
	want := map[key]string{ // off=update
		{"yes", true, false}:   "restart",
		{"no", true, false}:    "restart",
		{cannot, true, false}:  "restart",
		{"yes", false, false}:  "restart",
		{"no", false, false}:   "restart",
		{cannot, false, false}: "restart",
		{"yes", true, true}:    "restart", // some seconds, then quiet ends
		{"no", true, true}:     "ready",
		{cannot, true, true}:   "unchecked",
		{"yes", false, true}:   "starting", // launcher has it, the next Push3 too
		{"no", false, true}:    "starting",
		{cannot, false, true}:  "unchecked",
	}
	rows, ready := 0, 0
	for k, word := range want {
		dir := ""
		launcher := proc{"XPython3Exe", "/opt/push3/XPython3Exe\x00", mapsPlain, envPlain}
		switch {
		case k.runs:
			dir = procs(t, map[string]proc{"yes": push3(mapsHook, envHook), "no": push3(mapsPlain, envPlain), cannot: push3(cannot, cannot)}[k.hook])
		case k.hook == "yes":
			dir = procs(t, proc{launcher.comm, launcher.cmdline, mapsHook, envHook})
		case k.hook == "no":
			dir = procs(t, launcher)
		default:
			dir = filepath.Join(t.TempDir(), "no")
		}
		for _, off := range []string{"", update} {
			for _, note := range []bool{false, true} {
				for _, last := range []string{"on", update, crashes, "-"} { // must not matter
					rows++
					files := map[string]string{"guard/last": last + "\n"}
					if off != "" {
						files["guard/off"] = off + "\n"
					}
					if note {
						files["guard/suspended"] = "hacks\n"
					}
					p := newPush(t, files)
					if last == "-" {
						p.drop("guard/last")
					}
					p.Proc, p.Quiet = dir, func() bool { return k.quiet }
					st, name := p.State(), fmt.Sprintf("%+v off=%q suspended=%v last=%s", k, off, note, last)
					w := word
					if off == "" {
						w = ""
					}
					if st.Prepared != w || st.Quiet != k.quiet || st.HacksOff != note {
						t.Errorf("%s: %+v, want %q", name, st, w)
					}
					if st.Prepared == "ready" {
						ready++
						if !(off == update && k == key{"no", true, true}) || st.Screen != "off" || st.Reason != update || st.Next != "off" {
							t.Errorf("%s: ready: %+v", name, st)
						}
					}
					screen := map[bool]string{true: "on", false: "off"}[last == "on"]
					if k.runs && k.hook != cannot { // Push3 itself says it
						screen = map[string]string{"yes": "on", "no": "off"}[k.hook]
					}
					if st.Screen != screen {
						t.Errorf("%s: screen %s, want %s", name, st.Screen, screen)
					}
				}
			}
		}
	}
	if rows != 12*2*2*4 || ready != 2*4 {
		t.Errorf("%d rows, %d ready", rows, ready)
	}
}

// off=update, quiet and no hook, but the next start is not safe.
func TestNeverReadyWhenTheNextStartIsNotSafe(t *testing.T) {
	for name, change := range map[string]func(p *push){
		"old line":        func(p *push) { p.init(p.oldLine()) },
		"no start-guard":  func(p *push) { p.drop("start-guard") },
		"off is not that": func(p *push) { p.put("guard/off", "crashes\n") },
	} {
		p := newPush(t, map[string]string{"guard/off": "update\n", "guard/last": "update\n"})
		p.Proc, p.Quiet = procs(t, push3(mapsPlain, envPlain)), func() bool { return true }
		if s := p.State(); s.Prepared != "ready" {
			t.Fatalf("before: %+v", s)
		}
		change(p)
		if s := p.State(); s.Prepared != "" {
			t.Errorf("%s: %+v", name, s)
		}
	}
}

// The running Push3 says if the screen is on, not the file "last".
func TestScreenIsWhatPush3Has(t *testing.T) {
	none, hooked := push3(mapsPlain, envPlain), push3(mapsHook, envHook)
	for name, c := range map[string]struct {
		files                map[string]string
		noLine               bool
		push3                proc
		screen, reason, next string
	}{
		"no line, last=on, hook gone":  {nil, true, none, "off", "guard", "off"},
		"no line, hook still there":    {nil, true, hooked, "on", "guard", "off"},
		"last=crashes, old launcher":   {map[string]string{"guard/last": "crashes\n"}, false, hooked, "on", "", "on"},
		"last=on, started without it":  {nil, false, none, "off", "", "on"},
		"third start, without it":      {map[string]string{"guard/starts": "3\n"}, false, none, "off", "crashes", "off"},
		"third start, with it":         {map[string]string{"guard/starts": "3\n"}, false, hooked, "on", "", "off"},
		"prepared, but the hook stays": {map[string]string{"guard/last": "update\n", "guard/off": "update\n"}, false, hooked, "on", "update", "off"},
	} {
		p := newPush(t, c.files)
		if c.noLine {
			p.init()
		}
		p.Proc = procs(t, c.push3)
		p.is(name, c.screen, c.reason, c.next)
	}
	p := newPush(t, nil)
	p.init(p.oldLine())
	p.Proc = procs(t, none)
	p.is("old line, not loaded", "off", "", "on")
}

// Hacks are off and the screen cannot come back here: hacks can.
func TestHacksComeBackWithABrokenGuard(t *testing.T) {
	for name, c := range map[string]struct {
		files map[string]string
		drop  string
		init  bool
	}{
		"guard":   {nil, "start-guard", false},
		"no line": {nil, "", true},
		"watcher": {map[string]string{"guard/last": "off watcher\n"}, "guard-watch", false},
	} {
		p := newPush(t, c.files)
		p.put("guard/suspended", "hacks\n")
		if c.drop != "" {
			p.drop(c.drop)
		}
		if c.init {
			p.init()
		}
		before := p.State()
		if (before.Reason != guard && before.Reason != watcher) || !before.HacksOff {
			t.Fatalf("%s: %+v", name, before)
		}
		if err := p.ScreenOn(); err != nil || len(p.calls()) != 1 {
			t.Errorf("%s: %v, calls %q", name, err, p.calls())
		}
		if s := p.State(); s.Reason != before.Reason || s.HacksOff {
			t.Errorf("%s: after: %+v", name, s)
		}
		if err := p.ScreenOn(); err == nil { // nothing left that it can do
			t.Errorf("%s: no error", name)
		}
	}
}

// No timeout program: install.sh leaves the line out, so it is no way out. But
// the old Push3 can still have the hook.
func TestPrepareWithoutTimeoutProgram(t *testing.T) {
	const want = "Your Push has no 'timeout' program, so Push Hack's screen cannot be used here. Before an AbletonOS update, run uninstall.sh from a computer."
	p := newPush(t, nil)
	p.init()
	p.Proc = procs(t, push3(mapsHook, envHook))
	p.HasTimeout = func() bool { return false }
	for name, do := range map[string]func() error{"prepare": p.Prepare, "on": p.ScreenOn} {
		err := do()
		if !errors.Is(err, ErrNoGuard) || err.Error() != want {
			t.Errorf("%s: %v", name, err)
		}
	}
	if len(p.calls()) != 0 || p.file("guard/off") != "-" || p.State().Prepared != "" {
		t.Errorf("changed something: %q %+v", p.calls(), p.State())
	}
	p.init(p.oldLine())
	if err := p.Prepare(); err == nil || err.Error() != want {
		t.Errorf("old line: %v", err)
	}
}

func TestHasTimeout(t *testing.T) {
	bin := t.TempDir()
	t.Setenv("PATH", bin+":/bin:/usr/bin")
	for body, want := range map[string]bool{"exit 127": false, "[ \"$1\" = 3 ] && shift && exec \"$@\"": true} {
		if err := os.WriteFile(filepath.Join(bin, "timeout"), []byte("#!/bin/sh\n"+body+"\n"), 0o755); err != nil {
			t.Fatal(err)
		}
		if got := New(t.TempDir()).HasTimeout(); got != want {
			t.Errorf("%s: %v", body, got)
		}
	}
}
