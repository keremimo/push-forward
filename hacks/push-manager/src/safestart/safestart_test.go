package safestart

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

// push: a push-display folder with the guard, and a fake push-catalog that
// writes down how it is called.
type push struct {
	*Guard
	t    *testing.T
	dir  string // push-display
	log  string // calls of push-catalog
	list string // enabled-hacks
}

const kept = "a\nb\n"

func newPush(t *testing.T, files map[string]string) *push {
	t.Helper()
	top := t.TempDir()
	p := &push{t: t, dir: filepath.Join(top, "push-display"), log: filepath.Join(top, "log"), list: filepath.Join(top, "enabled-hacks")}
	p.put("start-guard", "#!/bin/sh\n")
	p.put("guard-watch", "#!/bin/sh\nexit 0\n")
	p.put("known-os", "3.23\n")
	p.put("guard/os", "3.23\n")
	p.put("guard/last", "on\n")
	for name, data := range files {
		p.put(name, data)
	}
	if err := os.WriteFile(p.list, []byte(kept), 0o644); err != nil {
		t.Fatal(err)
	}
	p.Guard = New(p.dir)
	p.Init = filepath.Join(top, "push3")
	p.Proc = t.TempDir() // no Push3: "last" says it
	p.HasTimeout = func() bool { return true }
	p.init(p.newLine("timeout 3 "))
	p.catalog(`echo ">> a: off"`, `echo ">> a: on"`)
	return p
}

// init makes /etc/init.d/push3 with these lines before the launcher.
func (p *push) init(lines ...string) {
	p.t.Helper()
	text := "#!/bin/sh\nif [ \"$1\" = \"start\" ]; then\n# push-hack: push-display\n" + strings.Join(lines, "\n") + "\n    start-stop-daemon -S -- push3-launcher.py\nfi\n"
	if err := os.WriteFile(p.Init, []byte(text), 0o755); err != nil {
		p.t.Fatal(err)
	}
}

func (p *push) newLine(timeout string) string {
	hook := filepath.Join(p.dir, "push_hook.so")
	return `H=$(` + timeout + `sh ` + p.dir + `/start-guard 2>/dev/null) || H=; [ "$H" = ` + hook + ` ] && [ -r "$H" ] && export LD_PRELOAD="$H" # push_hook`
}

func (p *push) oldLine() string {
	return "export LD_PRELOAD=" + filepath.Join(p.dir, "push_hook.so")
}

func (p *push) put(name, data string) {
	p.t.Helper()
	path := filepath.Join(p.dir, name)
	if err := errors.Join(os.MkdirAll(filepath.Dir(path), 0o755), os.WriteFile(path, []byte(data), 0o644)); err != nil {
		p.t.Fatal(err)
	}
}

func (p *push) drop(names ...string) {
	p.t.Helper()
	for _, n := range names {
		if err := os.RemoveAll(filepath.Join(p.dir, n)); err != nil {
			p.t.Fatal(err)
		}
	}
}

func (p *push) file(name string) string {
	data, err := os.ReadFile(filepath.Join(p.dir, name))
	if err != nil {
		return "-"
	}
	return strings.TrimSpace(string(data))
}

// catalog: shell code for each flag. Each call also notes what "off" says then.
func (p *push) catalog(suspend, resume string) {
	p.t.Helper()
	p.Catalog = filepath.Join(filepath.Dir(p.dir), "push-catalog")
	script := fmt.Sprintf("#!/bin/sh\necho \"$* off=$(cat '%s' 2>/dev/null)\" >>'%s'\ncase \"$1\" in\n-suspend) %s ;;\n-resume) %s ;;\nesac\n",
		filepath.Join(p.dir, "guard/off"), p.log, suspend, resume)
	if err := os.WriteFile(p.Catalog, []byte(script), 0o755); err != nil {
		p.t.Fatal(err)
	}
}

func (p *push) calls() []string {
	data, _ := os.ReadFile(p.log)
	return strings.FieldsFunc(string(data), func(r rune) bool { return r == '\n' })
}

func (p *push) is(what, screen, reason, next string) {
	p.t.Helper()
	if s := p.State(); s.Screen != screen || s.Reason != reason || s.Next != next {
		p.t.Errorf("%s: %+v, want %s %q %s", what, s, screen, reason, next)
	}
}

func TestStateReasons(t *testing.T) {
	for name, c := range map[string]struct {
		files                map[string]string
		drop                 []string
		screen, reason, next string
	}{
		"fine":                 {nil, nil, "on", "", "on"},
		"update":               {map[string]string{"guard/last": "update\n", "guard/off": "update\n"}, nil, "off", "update", "off"},
		"crashes":              {map[string]string{"guard/last": "crashes\n", "guard/off": "crashes\n", "guard/starts": "3\n"}, nil, "off", "crashes", "off"},
		"version":              {map[string]string{"guard/last": "version\n", "guard/os": "3.24\n"}, nil, "off", "version", "off"},
		"version not readable": {map[string]string{"guard/last": "version\n", "guard/os": "\n"}, nil, "off", "version", "off"},
		"version allowed":      {map[string]string{"guard/os": "3.24\n", "guard/allowed-os": "3.24\n"}, nil, "on", "", "on"},
		"other one allowed":    {map[string]string{"guard/last": "version\n", "guard/os": "3.25\n", "guard/allowed-os": "3.24\n"}, nil, "off", "version", "off"},
		"update before all":    {map[string]string{"guard/last": "version\n", "guard/os": "3.24\n", "guard/off": "update\n"}, nil, "off", "update", "off"},

		// the watcher saw a crash loop, or the user prepared: from the next start
		"loop just seen": {map[string]string{"guard/off": "crashes\n"}, nil, "on", "crashes", "off"},
		"prepared":       {map[string]string{"guard/off": "update\n"}, nil, "on", "update", "off"},
		"damaged off":    {map[string]string{"guard/off": "\x00?\n"}, nil, "on", "crashes", "off"},
		// first minute of a third start: still open, so no reason to show yet
		"third start": {map[string]string{"guard/starts": "3\n"}, nil, "on", "", "off"},
		"two failed":  {map[string]string{"guard/starts": "2\n"}, nil, "on", "", "on"},
		"bad count":   {map[string]string{"guard/starts": "009\n"}, nil, "on", "", "on"},

		"no watcher":         {map[string]string{"guard/last": "off watcher\n"}, []string{"guard-watch"}, "off", "watcher", "off"},
		"broken watcher":     {map[string]string{"guard/last": "off watcher\n", "guard-watch": "if then\n"}, nil, "off", "watcher", "off"},
		"watcher is back":    {map[string]string{"guard/last": "off watcher\n"}, nil, "off", "watcher", "on"},
		"watcher now gone":   {nil, []string{"guard-watch"}, "on", "watcher", "off"},
		"word of tomorrow":   {map[string]string{"guard/last": "off moon\n"}, nil, "off", "moon", "off"},
		"word without off":   {map[string]string{"guard/last": "moon\n"}, nil, "off", "moon", "off"},
		"guard script gone":  {nil, []string{"start-guard"}, "on", "guard", "off"},
		"last missing":       {nil, []string{"guard/last"}, "off", "state", "on"},
		"last empty":         {map[string]string{"guard/last": ""}, nil, "off", "state", "on"},
		"guard never ran":    {nil, []string{"guard"}, "off", "state", "on"},
		"old install":        {nil, []string{"guard", "start-guard", "guard-watch", "known-os"}, "on", "", "on"},
		"nothing there":      {nil, []string{"."}, "on", "", "on"},
		"known-os is gone":   {map[string]string{"guard/last": "version\n"}, []string{"known-os"}, "off", "version", "off"},
		"last without break": {map[string]string{"guard/last": "on"}, nil, "on", "", "on"},
	} {
		t.Run(name, func(t *testing.T) {
			p := newPush(t, c.files)
			if len(c.drop) == 1 && c.drop[0] == "." {
				c.drop = []string{""}
			}
			p.drop(c.drop...)
			if name == "old install" || name == "nothing there" {
				p.init(p.oldLine())
			}
			p.is(name, c.screen, c.reason, c.next)
		})
	}
}

func TestStateJSON(t *testing.T) {
	p := newPush(t, nil)
	data, err := json.Marshal(p.State())
	if want := `{"screen":"on","reason":"","next":"on","os":"3.23","newest_plugins":[],"hacks_off":false,"quiet":false,"prepared":""}`; err != nil || string(data) != want {
		t.Errorf("%s %v", data, err)
	}
	if err := p.SetNewest([]string{"Vital", "Two\nlines"}); err != nil {
		t.Fatal(err)
	}
	if s := New(p.dir).State(); !slices.Equal(s.NewestPlugins, []string{"Vital", "Two lines"}) {
		t.Errorf("%q", s.NewestPlugins)
	}
	if err := p.SetNewest(nil); err != nil || len(p.State().NewestPlugins) != 0 {
		t.Errorf("stays: %v", err)
	}
	p.drop("guard", "start-guard")
	if err := p.SetNewest([]string{"Vital"}); err != nil || p.file("guard/newest-plugins") != "-" {
		t.Errorf("old install: %v", err)
	}
}

// What State says of the next start is what the real start-guard does.
func TestNextIsWhatTheGuardDoes(t *testing.T) {
	script, err := os.ReadFile("../../../push-display/start-guard")
	if err != nil {
		t.Fatal(err)
	}
	for _, off := range []string{"", "update", "crashes", "x"} {
		for _, starts := range []string{"", "2", "3", "12", "03"} {
			for _, osv := range []string{"3.23", "3.24", "3.25", ""} {
				t.Run(off+","+starts+","+osv, func(t *testing.T) {
					t.Parallel()
					p := newPush(t, map[string]string{"start-guard": string(script), "guard/os": osv + "\n", "guard/allowed-os": "3.24\n"})
					for name, data := range map[string]string{"off": off, "starts": starts} {
						if data != "" {
							p.put("guard/"+name, data+"\n")
						}
					}
					want := p.State().Next
					release := filepath.Join(p.dir, "os-release")
					p.put("os-release", "VERSION_ID=\"x-v"+osv+"\"\n")
					cmd := exec.Command("sh", filepath.Join(p.dir, "start-guard"))
					cmd.Env = append(os.Environ(), "GUARD_DIR="+p.dir, "GUARD_PROC="+t.TempDir(), "GUARD_PIDFILE=/nowhere/pid", "GUARD_OS_RELEASE="+release)
					out, err := cmd.Output()
					got := map[bool]string{true: "on", false: "off"}[strings.TrimSpace(string(out)) == filepath.Join(p.dir, "push_hook.so")]
					if err != nil || got != want {
						t.Errorf("off=%q starts=%q os=%q: State says %s, guard does %s (%v)", off, starts, osv, want, got, err)
					}
					if s := p.State(); s.Screen != got {
						t.Errorf("off=%q starts=%q os=%q: after it %+v, guard did %s", off, starts, osv, s, got)
					}
				})
			}
		}
	}
}

func TestPrepare(t *testing.T) {
	p := newPush(t, nil)
	if p.Updating() {
		t.Error("updating before")
	}
	if err := p.Prepare(); err != nil {
		t.Fatal(err)
	}
	// hacks off first, "off" last
	if want := []string{"-suspend off="}; !slices.Equal(p.calls(), want) {
		t.Errorf("calls %q", p.calls())
	}
	if p.file("guard/off") != "update" || !p.Updating() || !New(p.dir).Updating() {
		t.Errorf("off is %q", p.file("guard/off"))
	}
	p.is("prepared", "on", "update", "off")
	if data, _ := os.ReadFile(p.list); string(data) != kept {
		t.Errorf("list of hacks changed: %q", data)
	}
	if st, err := os.Stat(filepath.Join(p.dir, "guard/off")); err != nil || st.Mode().Perm() != 0o644 {
		t.Errorf("mode %v %v", st.Mode(), err)
	}
	ents, _ := os.ReadDir(filepath.Join(p.dir, "guard"))
	if len(ents) != 4 { // os, last, off, suspended
		t.Errorf("left behind: %v", ents)
	}
	if err := p.Prepare(); err != nil { // again: no harm
		t.Error(err)
	}
}

func TestPrepareOldInstall(t *testing.T) {
	for name, drop := range map[string][]string{
		"old install":       {"guard", "start-guard"},
		"guard never ran":   {"guard"},
		"guard script gone": {"start-guard"},
	} {
		p := newPush(t, nil)
		p.drop(drop...)
		if err := p.Prepare(); !errors.Is(err, ErrNoGuard) || err.Error() != "Run install.sh once from a computer." {
			t.Errorf("%s: %v", name, err)
		}
		if len(p.calls()) != 0 || p.file("guard/off") != "-" {
			t.Errorf("%s: changed something: %q", name, p.calls())
		}
	}
	p := newPush(t, nil)
	p.drop("guard", "start-guard")
	if err := p.ScreenOn(); !errors.Is(err, ErrNoGuard) {
		t.Errorf("%v", err)
	}
}

// One hack stays on: not ready, and the others come back.
func TestPrepareFails(t *testing.T) {
	const bad = `echo "stopping push-hack-a"; echo ">> a: off"; echo ">> b: could not be turned off"; echo "suspend: exit status 1" >&2; exit 1`
	p := newPush(t, nil)
	p.catalog(bad, `echo ">> a: on"`)
	err := p.Prepare()
	if err == nil || !strings.Contains(err.Error(), "b: could not be turned off") || strings.Contains(err.Error(), "a: o") || strings.Contains(err.Error(), "stopping") || strings.Contains(err.Error(), "\n") {
		t.Errorf("%v", err)
	}
	if want := []string{"-suspend off=", "-resume off="}; !slices.Equal(p.calls(), want) {
		t.Errorf("calls %q", p.calls())
	}
	p.is("failed", "on", "", "on")
	if p.Updating() {
		t.Error("updating")
	}

	// the way back fails too: said as well
	p.catalog(bad, `echo ">> c: could not be turned on"; exit 1`)
	if err := p.Prepare(); err == nil || !strings.Contains(err.Error(), "b: could not") || !strings.Contains(err.Error(), "c: could not be turned on") {
		t.Errorf("%v", err)
	}

	// no list: the program says so on one line
	p.catalog(`echo "error: cannot write down which hacks are on: nothing stopped" >&2; exit 1`, `:`)
	if err := p.Prepare(); err == nil || !strings.Contains(err.Error(), "nothing stopped") {
		t.Errorf("%v", err)
	}

	p = newPush(t, nil)
	p.Catalog = filepath.Join(p.dir, "gone")
	if err := p.Prepare(); err == nil || p.file("guard/off") != "-" {
		t.Errorf("no program: %v", err)
	}
	p.is("nothing was turned off", "on", "", "on")

	// prepared before, and now not any more: "ready" must go
	p = newPush(t, nil)
	if err := p.Prepare(); err != nil {
		t.Fatal(err)
	}
	p.catalog(bad, `:`)
	if err := p.Prepare(); err == nil {
		t.Error("no error")
	}
	p.is("second time fails", "on", "", "on")
}

// "off" cannot be written: hacks back on, not ready.
func TestPrepareCannotWrite(t *testing.T) {
	p := newPush(t, map[string]string{"guard/off/x": ""})
	if err := p.Prepare(); err == nil {
		t.Error("no error")
	}
	if got := p.calls(); len(got) != 2 || !strings.HasPrefix(got[1], "-resume") {
		t.Errorf("calls %q", got)
	}
}

func TestCatalogHangs(t *testing.T) {
	p := newPush(t, nil)
	p.Limit = 300 * time.Millisecond
	late := filepath.Join(filepath.Dir(p.dir), "late")
	p.catalog(`(sleep 2; touch '`+late+`') ; echo done`, `:`)
	begin := time.Now()
	if err := p.Prepare(); err == nil || !strings.Contains(err.Error(), "too long") {
		t.Errorf("%v", err)
	}
	if took := time.Since(begin); took > 1500*time.Millisecond {
		t.Errorf("took %v", took)
	}
	if want := []string{"-suspend off=", "-resume off="}; !slices.Equal(p.calls(), want) || p.Updating() {
		t.Errorf("calls %q", p.calls())
	}
	time.Sleep(2100*time.Millisecond - time.Since(begin))
	if _, err := os.Stat(late); err == nil {
		t.Error("it went on while the hacks came back")
	}

	// a hack that keeps our output open is no reason to wait
	p.Limit = 10 * time.Second
	p.catalog(`sleep 8 & echo ">> a: off"`, `:`)
	begin = time.Now()
	if err := p.Prepare(); err != nil || time.Since(begin) > 6*time.Second {
		t.Errorf("%v after %v", err, time.Since(begin))
	}
}

func TestScreenOn(t *testing.T) {
	// before the power cycle, and after it
	for _, last := range []string{"on\n", "update\n"} {
		p := newPush(t, map[string]string{"guard/last": last, "guard/starts": "2\n"})
		if err := errors.Join(p.Prepare(), p.ScreenOn()); err != nil {
			t.Fatal(err)
		}
		// files first: when one cannot be written, the hacks are still off and
		// the Push still ready. "suspended" keeps the way back.
		if want := []string{"-suspend off=", "-resume off="}; !slices.Equal(p.calls(), want) {
			t.Errorf("calls %q", p.calls())
		}
		if p.file("guard/off") != "-" || p.file("guard/starts") != "0" || p.file("guard/allowed-os") != "-" || p.Updating() {
			t.Errorf("off %q starts %q", p.file("guard/off"), p.file("guard/starts"))
		}
		if last == "on\n" {
			p.is("undone", "on", "", "on")
		} else {
			p.is("from the next start", "off", "update", "on")
		}
	}

	// crashes: hacks were never turned off
	p := newPush(t, map[string]string{"guard/last": "crashes\n", "guard/off": "crashes\n", "guard/starts": "3\n"})
	if err := p.ScreenOn(); err != nil || len(p.calls()) != 0 || p.file("guard/starts") != "0" {
		t.Errorf("%v, calls %q", err, p.calls())
	}
	p.is("try again", "off", "crashes", "on")
}

func TestScreenOnNewVersion(t *testing.T) {
	p := newPush(t, map[string]string{"guard/last": "version\n", "guard/os": "3.24\n"})
	if err := p.ScreenOn(); err != nil || p.file("guard/allowed-os") != "3.24" {
		t.Errorf("%v %q", err, p.file("guard/allowed-os"))
	}
	p.is("turn on anyway", "off", "version", "on")

	// "Turn it back on" says nothing about the version: a question of its own
	p = newPush(t, map[string]string{"guard/last": "update\n", "guard/off": "update\n", "guard/os": "3.24\n"})
	if err := p.ScreenOn(); err != nil || p.file("guard/allowed-os") != "-" {
		t.Errorf("%v %q", err, p.file("guard/allowed-os"))
	}
	p.is("now the version", "off", "version", "off")
	if err := p.ScreenOn(); err != nil {
		t.Error(err)
	}
	p.is("both", "off", "update", "on") // why it is off now

	// version not known: guard would leave the hook out all the same
	p = newPush(t, map[string]string{"guard/last": "version\n", "guard/os": "\n"})
	if err := p.ScreenOn(); err == nil {
		t.Error("says on")
	}
}

func TestScreenOnTrouble(t *testing.T) {
	// one hack does not start: screen comes back all the same, user is told
	p := newPush(t, map[string]string{"guard/last": "update\n", "guard/off": "update\n"})
	p.catalog(`:`, `echo ">> a: could not be turned on"; echo ">> b: on"; exit 1`)
	if err := p.ScreenOn(); err == nil || !strings.Contains(err.Error(), "a: could not be turned on") || strings.Contains(err.Error(), "b: on") {
		t.Errorf("%v", err)
	}
	p.is("screen all the same", "off", "suspended", "on")
	p.put("guard/last", "on\n") // power cycle
	p.is("way back", "on", "suspended", "on")
	p.catalog(`:`, `:`)
	if err := p.ScreenOn(); err != nil {
		t.Error(err)
	}
	p.is("all back", "on", "", "on")

	// it cannot help: say so
	for name, files := range map[string]map[string]string{
		"watcher": {"guard/last": "off watcher\n", "guard-watch": ""},
		"moon":    {"guard/last": "off moon\n"},
	} {
		p = newPush(t, files)
		if err := p.ScreenOn(); err == nil || err.Error() != "Run install.sh from a computer." || errors.Is(err, ErrNoGuard) {
			t.Errorf("%s: %v", name, err)
		}
	}

	// guard could not write its answer: the real error, or fine when that is over
	p = newPush(t, map[string]string{"guard/starts/x": ""})
	p.drop("guard/last")
	if err := p.ScreenOn(); err == nil || !strings.Contains(err.Error(), "starts") {
		t.Errorf("state: %v", err)
	}
	p.is("state", "off", "state", "on")
	p.drop("guard/starts")
	if err := p.ScreenOn(); err != nil {
		t.Errorf("state: %v", err)
	}

	// count cannot be written: "off" stays, so that the button stays
	p = newPush(t, map[string]string{"guard/last": "crashes\n", "guard/off": "crashes\n", "guard/starts/x": ""})
	if err := p.ScreenOn(); err == nil || p.file("guard/off") != "crashes" {
		t.Errorf("%v, off %q", err, p.file("guard/off"))
	}
}

// Somebody put links in the folder: nothing outside is read or written.
func TestLinksAreNotFollowed(t *testing.T) {
	p := newPush(t, nil)
	victim := filepath.Join(t.TempDir(), "victim")
	if err := os.WriteFile(victim, []byte("mine"), 0o600); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"off", "off.manager", "starts", "starts.manager"} {
		if err := os.Symlink(victim, filepath.Join(p.dir, "guard", name)); err != nil {
			t.Fatal(err)
		}
	}
	if err := errors.Join(p.Prepare(), p.ScreenOn()); err != nil {
		t.Error(err)
	}
	if data, _ := os.ReadFile(victim); string(data) != "mine" {
		t.Errorf("written: %q", data)
	}

	// the folder itself
	p = newPush(t, nil)
	out := t.TempDir()
	p.drop("guard")
	if err := os.Symlink(out, filepath.Join(p.dir, "guard")); err != nil {
		t.Fatal(err)
	}
	_ = p.Prepare()
	if ents, _ := os.ReadDir(out); len(ents) != 0 {
		t.Errorf("written outside: %v", ents)
	}
}

// The real start-guard writes the note, into our folder.
func TestPlanned(t *testing.T) {
	script, err := os.ReadFile("../../../push-display/start-guard")
	if err != nil {
		t.Fatal(err)
	}
	p := newPush(t, map[string]string{"start-guard": string(script)})
	proc := t.TempDir()
	if err := errors.Join(os.MkdirAll(filepath.Join(proc, "sys/kernel/random"), 0o755),
		os.WriteFile(filepath.Join(proc, "sys/kernel/random/boot_id"), []byte("boot-1\n"), 0o644),
		os.WriteFile(filepath.Join(proc, "uptime"), []byte("77.50 1.0\n"), 0o644)); err != nil {
		t.Fatal(err)
	}
	t.Setenv("GUARD_PROC", proc)
	if err := p.Planned(); err != nil || p.file("guard/planned") != "boot-1 77" {
		t.Errorf("%v %q", err, p.file("guard/planned"))
	}

	p.drop("start-guard", "guard") // old install
	if err := p.Planned(); err != nil || p.file("guard/planned") != "-" {
		t.Errorf("%v", err)
	}
	p.put("start-guard", "sleep 60\n")
	begin := time.Now()
	if err := p.Planned(); err == nil || time.Since(begin) > 10*time.Second {
		t.Errorf("%v after %v", err, time.Since(begin))
	}
}

// Only the line in the start script counts. "planned" makes the folder too.
func TestPrepareAsksTheStartScript(t *testing.T) {
	script, err := os.ReadFile("../../../push-display/start-guard")
	if err != nil {
		t.Fatal(err)
	}
	for name, c := range map[string]struct {
		lines   func(p *push) []string
		ok, old bool
	}{
		"new":              {func(p *push) []string { return []string{p.newLine("timeout 3 ")} }, true, false},
		"new, no timeout":  {func(p *push) []string { return []string{p.newLine("")} }, true, false},
		"old in a comment": {func(p *push) []string { return []string{"# " + p.oldLine(), p.newLine("")} }, true, false},
		"old":              {func(p *push) []string { return []string{p.oldLine()} }, false, true},
		"old, one command": {func(p *push) []string { return []string{"LD_PRELOAD=" + p.dir + "/push_hook.so start-it"} }, false, true},
		"none":             {func(p *push) []string { return nil }, false, false},
		"new in a comment": {func(p *push) []string { return []string{"  #" + p.newLine("")} }, false, false},
		"both":             {func(p *push) []string { return []string{p.oldLine(), p.newLine("")} }, false, true},
		"both, new first":  {func(p *push) []string { return []string{p.newLine(""), p.oldLine()} }, false, true},
		"only planned":     {func(p *push) []string { return []string{"sh " + p.dir + "/start-guard planned"} }, false, false},
	} {
		p := newPush(t, map[string]string{"start-guard": string(script)})
		p.drop("guard")
		p.init(c.lines(p)...)
		if err := p.Planned(); err != nil || !p.hasFolder() {
			t.Fatalf("%s: %v", name, err)
		}
		p.put("guard/last", "on\n")
		err := p.Prepare()
		if c.ok {
			if err != nil || p.State().Next != "off" {
				t.Errorf("%s: %v %+v", name, err, p.State())
			}
			continue
		}
		if !errors.Is(err, ErrNoGuard) || len(p.calls()) != 0 || p.file("guard/off") != "-" || p.file("guard/suspended") != "-" {
			t.Errorf("%s: %v, calls %q", name, err, p.calls())
		}
		// Old line: hook is always loaded, "off" or not. No line: never.
		if c.old {
			p.is(name, "on", "", "on")
			p.put("guard/off", "update\n")
			p.is(name+", off", "on", "", "on")
			continue
		}
		p.is(name, "on", "guard", "off")
		p.put("guard/last", "crashes\n")
		p.is(name+", now off", "off", "guard", "off")
		p.put("guard/off", "update\n")
		p.is(name+", another reason", "off", "update", "off")
		if err := p.ScreenOn(); !errors.Is(err, ErrNoGuard) {
			t.Errorf("%s: on: %v", name, err)
		}
	}
	p := newPush(t, nil)
	p.Init = filepath.Join(p.dir, "nothing")
	if err := p.Prepare(); !errors.Is(err, ErrNoGuard) {
		t.Errorf("no script: %v", err)
	}
	// old line, guard never answered: as an old install, the hook is loaded
	p = newPush(t, nil)
	p.init(p.oldLine())
	p.drop("guard/last")
	p.is("old line", "on", "", "on")
}

// Power cut or kill in the middle of Prepare: hacks are off, "off" is not there.
func TestPrepareCutShort(t *testing.T) {
	p := newPush(t, map[string]string{"guard/suspended": "hacks\n"})
	p.is("cut", "on", "suspended", "on")
	if err := p.ScreenOn(); err != nil || !slices.Equal(p.calls(), []string{"-resume off="}) || p.file("guard/suspended") != "-" {
		t.Errorf("%v, calls %q", err, p.calls())
	}
	p.is("back", "on", "", "on")
	// another reason goes first
	p.put("guard/suspended", "hacks\n")
	p.put("guard/off", "crashes\n")
	p.is("crashes", "on", "crashes", "off")
	// screen still off from the last start, back at the next: hacks are the news
	p.drop("guard/off")
	for _, last := range []string{"update", "crashes", "version"} {
		p.put("guard/last", last+"\n")
		p.is("still off, "+last, "off", "suspended", "on")
	}

	// the note is there before the first hack goes off, and no bar meanwhile
	p = newPush(t, nil)
	seen, gate := filepath.Join(p.dir, "seen"), filepath.Join(p.dir, "gate")
	p.catalog(`cp '`+p.dir+`/guard/suspended' '`+seen+`'; while [ ! -e '`+gate+`' ]; do sleep 0.02; done`, `:`)
	done := make(chan error)
	go func() { done <- p.Prepare() }()
	for i := 0; i < 500 && p.file("seen") == "-"; i++ {
		time.Sleep(10 * time.Millisecond)
	}
	p.is("in the middle", "on", "", "on")
	if !p.Running() {
		t.Error("does not say it runs")
	}
	p.put("gate", "")
	if err := <-done; err != nil || p.file("seen") != "hacks" || p.Running() {
		t.Errorf("%v, note %q", err, p.file("seen"))
	}
}

// A state file cannot be written: hacks stay off, Push stays ready, State says so.
func TestScreenOnWriteFails(t *testing.T) {
	p := newPush(t, nil)
	if err := p.Prepare(); err != nil {
		t.Fatal(err)
	}
	p.put("guard/starts/x", "")
	if err := p.ScreenOn(); err == nil || !slices.Equal(p.calls(), []string{"-suspend off="}) {
		t.Errorf("%v, calls %q", err, p.calls())
	}
	p.is("still ready", "on", "update", "off")
}

func TestLateResume(t *testing.T) {
	p := newPush(t, map[string]string{"guard/suspended": "hacks\n"})
	p.Limit = 200 * time.Millisecond
	gate := filepath.Join(p.dir, "gate")
	p.catalog(`:`, `while [ ! -e '`+gate+`' ]; do sleep 0.02; done`)
	if err := p.ScreenOn(); err == nil || !strings.Contains(err.Error(), "too long") {
		t.Errorf("%v", err)
	}
	var busy Busy
	for name, do := range map[string]func() error{"prepare": p.Prepare, "on": p.ScreenOn} {
		if err := do(); !errors.As(err, &busy) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if !p.Running() || !slices.Equal(p.calls(), []string{"-resume off="}) || p.file("guard/off") != "-" {
		t.Errorf("calls %q", p.calls())
	}
	p.put("gate", "")
	for i := 0; i < 300 && p.Running(); i++ {
		time.Sleep(10 * time.Millisecond)
	}
	p.is("late, but well", "on", "", "on")
	p.Limit = 10 * time.Second
	if err := p.Prepare(); err != nil {
		t.Error(err)
	}
}

// Somebody installs a hack: not now, and nothing was turned off.
func TestCatalogIsBusy(t *testing.T) {
	const locked = `echo "Something else is running in Push Catalog." >&2; exit 75`
	p := newPush(t, nil)
	p.catalog(locked, locked)
	var busy Busy
	if err := p.Prepare(); !errors.As(err, &busy) || !strings.Contains(err.Error(), "Something else is running in Push Catalog.") {
		t.Errorf("%v", err)
	}
	if !slices.Equal(p.calls(), []string{"-suspend off="}) {
		t.Errorf("calls %q", p.calls())
	}
	p.is("nothing done", "on", "", "on")

	p.put("guard/suspended", "hacks\n")
	if err := p.Prepare(); !errors.As(err, &busy) {
		t.Errorf("%v", err)
	}
	p.is("old note stays", "on", "suspended", "on")
	if err := p.ScreenOn(); !errors.As(err, &busy) {
		t.Errorf("%v", err)
	}
	p.is("way back stays", "on", "suspended", "on")

	// prepared before: still ready, so do not say that it is not
	p.catalog(`:`, `:`)
	if err := p.Prepare(); err != nil {
		t.Fatal(err)
	}
	p.catalog(locked, locked)
	if err := p.Prepare(); !errors.As(err, &busy) || strings.Contains(err.Error(), "not ready") {
		t.Errorf("%v", err)
	}
	p.is("still ready", "on", "update", "off")
}

// After the power cycle the user takes it back, and the hacks do not come.
func TestScreenOnLeavesHacksOff(t *testing.T) {
	for name, resume := range map[string]string{"busy": "exit 75", "a hack fails": `echo ">> a: did not start"; exit 1`} {
		p := newPush(t, nil)
		if err := p.Prepare(); err != nil {
			t.Fatal(err)
		}
		p.put("guard/last", "update\n")
		p.catalog(":", resume)
		if err := p.ScreenOn(); err == nil {
			t.Errorf("%s: no error", name)
		}
		p.is(name, "off", "suspended", "on")
		p.catalog(":", ":")
		if err := p.ScreenOn(); err != nil {
			t.Errorf("%s: %v", name, err)
		}
		p.is(name+", again", "off", "update", "on")
	}
}
