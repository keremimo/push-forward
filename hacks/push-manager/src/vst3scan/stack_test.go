package vst3scan

import (
	"context"
	"errors"
	"path/filepath"
	"slices"
	"testing"
	"time"
)

// fakeStack: made-up processes of Live. Each look is a fifth of a second. A look
// is one at all of them, or at an old one two times with none at all between.
type fakeStack struct {
	list     []proc
	pid      int
	looks    int
	asked    proc           // since the last look at all
	at       map[int]func() // what happens before a look with this number
	parent   map[int]int    // of those that a launcher of ours started
	killed   []proc
	stranger proc
	young    bool // all came just now
	hard     bool // no kill ends them
	blind    bool // no look possible
}

var all = []string{partLauncher, partPush, partLive}

const index, web, wine = partChild + "/opt/push3/Ableton Index", partChild + "/opt/push3/PushWebServiceCli", partChild + "/usr/bin/wineserver"

// up: they come. After a launcher: it starts them.
func (f *fakeStack) up(parts ...string) {
	launcher := 0
	for _, p := range parts {
		f.pid++
		f.list = append(f.list, proc{f.pid, uint64(f.pid) * 10, p})
		if launcher > 0 {
			f.parent[f.pid] = launcher
		}
		if p == partLauncher {
			launcher = f.pid
		}
	}
}

func (f *fakeStack) runs(pid int) bool {
	return slices.ContainsFunc(f.list, func(p proc) bool { return p.pid == pid })
}

func isChild(p proc) bool { return p.child() }

// in: do it so many looks from now.
func (f *fakeStack) in(looks int, do func()) {
	if looks == 0 {
		do()
		return
	}
	f.at[f.looks+looks] = do
}

func (f *fakeStack) gone(parts ...string) {
	f.list = slices.DeleteFunc(f.list, func(p proc) bool { return slices.Contains(parts, p.part) })
}

// fakeCtl: Ctl with a marker, over a stack that runs. do: one run of push3.
func fakeCtl(t *testing.T, got *calls, do func(f *fakeStack, action string) error) (*Ctl, *fakeStack) {
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, got)
	ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
	f := &fakeStack{pid: 100, at: map[int]func(){}, parent: map[int]int{}}
	f.up(all...)
	tick := func() {
		f.looks++
		if do := f.at[f.looks]; do != nil {
			do()
		}
	}
	ctl.stackNow = func() ([]proc, error) {
		tick()
		f.asked = proc{}
		if f.blind {
			return nil, errors.New("no /proc")
		}
		return slices.DeleteFunc(slices.Clone(f.list), isChild), nil
	}
	ctl.below = func(list []proc) (below []proc) {
		for _, p := range f.list {
			if up := f.parent[p.pid]; f.runs(up) && slices.ContainsFunc(list, func(l proc) bool { return l.pid == up }) && (!p.child() || p.ours()) {
				below = append(below, p)
			}
		}
		return below
	}
	ctl.age = func(proc) time.Duration {
		if f.young {
			return 2900 * time.Millisecond
		}
		return 3 * time.Second
	}
	ctl.lives = func(p proc) bool {
		if p == f.asked {
			tick()
		} else if f.asked == (proc{}) {
			f.asked = p
		}
		return slices.Contains(f.list, p)
	}
	ctl.kill = func(p proc) {
		f.killed = append(f.killed, p)
		if !f.hard {
			f.list = slices.DeleteFunc(f.list, func(o proc) bool { return o == p })
		}
	}
	ctl.stack = func(a string) error { got.list = append(got.list, a); return do(f, a) }
	return ctl, f
}

// good: a push3 that works.
func good(f *fakeStack, action string) error {
	if f.gone(all...); action == "start" {
		f.up(all...)
	}
	return nil
}

func restarted(t *testing.T, ctl *Ctl, got *calls) {
	t.Helper()
	if err := ctl.Restart(false, func(context.Context) error { got.list = append(got.list, "work"); return nil }); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
}

const noStop = "Live could not be stopped, so no plugin changed."

// After a stop, whatever it said: nothing moves and nothing starts before the old
// ones are gone, and an old one never counts as "Live is back".
func TestOldLiveEndsLate(t *testing.T) {
	no := errors.New("no")
	for name, c := range map[string]struct {
		said  error
		late  int      // looks until they end; -1 never
		stay  []string // these stay so long. The others end at once
		hard  bool
		kills int
		calls []string
		page  string
	}{
		"at once":             {nil, 0, all, false, 0, []string{"stop", "work", "start"}, ""},
		"after 8 s":           {nil, 8 * 5, all, false, 0, []string{"stop", "work", "start"}, ""},
		"after 8 s, said no":  {no, 8 * 5, all, false, 0, []string{"stop", "work", "start"}, ""},
		"only Live, 25 s":     {nil, 25 * 5, []string{partLive}, false, 0, []string{"stop", "work", "start"}, ""},
		"only Push3, 25 s":    {nil, 25 * 5, []string{partPush}, false, 0, []string{"stop", "work", "start"}, ""},
		"needs a kill":        {nil, -1, all, false, 3, []string{"stop", "work", "start"}, ""},
		"never stopped":       {no, -1, all, false, 3, []string{"stop", "work", "start"}, ""},
		"stop hung half way":  {no, -1, []string{partPush, partLive}, false, 2, []string{"stop", "work", "start"}, ""},
		"no kill helps, 60 s": {nil, 60 * 5, []string{partLive}, true, 1, []string{"stop", "start"}, noStop},
		"no kill helps":       {nil, -1, []string{partLive}, true, 1, []string{"stop"}, noStop + " Live could not be started again: the old Live does not end. Turn Push off and on."},
	} {
		var got calls
		ctl, f := fakeCtl(t, &got, nil)
		old := slices.Clone(f.list)
		f.hard = c.hard
		ctl.stack = func(a string) error {
			got.list = append(got.list, a)
			if a == "start" {
				if len(f.list) > 0 {
					t.Errorf("%s: start over %v", name, f.list)
				}
				f.up(all...)
				return nil
			}
			f.list = slices.DeleteFunc(f.list, func(p proc) bool { return !slices.Contains(c.stay, p.part) })
			if c.late >= 0 {
				f.in(c.late, func() { f.gone(all...) })
			}
			return c.said
		}
		if err := ctl.Restart(false, func(context.Context) error {
			if got.list = append(got.list, "work"); len(f.list) > 0 {
				t.Errorf("%s: work over %v", name, f.list)
			}
			return nil
		}); err != nil {
			t.Fatal(err)
		}
		waitIdle(t, ctl)
		if !slices.Equal(got.list, c.calls) || ctl.StartError() != c.page || ctl.State().Error != c.page {
			t.Errorf("%s: calls %v, page %q", name, got.list, ctl.StartError())
		}
		if len(f.killed) != c.kills || slices.ContainsFunc(f.killed, func(p proc) bool { return !slices.Contains(old, p) }) {
			t.Errorf("%s: killed %v", name, f.killed)
		}
		if back := slices.Contains(c.calls, "start"); exists(ctl.marker) == back || back && len(f.list) != 3 {
			t.Errorf("%s: marker %v, stack %v", name, exists(ctl.marker), f.list)
		}
	}
}

// When we kill, the launcher goes first: it would start Live again. Then all that
// was below it, also what came after the stop. Nobody else, whatever its name is.
func TestKillTakesChildrenToo(t *testing.T) {
	for name, c := range map[string]struct {
		stop   func(f *fakeStack)
		killed []string
	}{
		"stop did nothing": {func(*fakeStack) {}, []string{partLauncher, partPush, partLive, index, web}},
		"one came later": {func(f *fakeStack) {
			f.up(partChild + "/opt/push3/late")
			f.parent[f.pid] = f.list[1].pid // 0 is the stranger
		}, []string{partLauncher, partPush, partLive, index, web, partChild + "/opt/push3/late"}},
		"launcher brought a new Live": {func(f *fakeStack) {
			f.gone(partLive)
			f.up(partLive)
			f.parent[f.pid] = f.list[1].pid
		}, []string{partLauncher, partPush, partLive, index, web}},
		"launcher gone, Live not": {func(f *fakeStack) { f.gone(partLauncher, partPush) }, []string{partLive, index, web}},
		"only children are left":  {func(f *fakeStack) { f.gone(all...) }, []string{index, web}},
		"stop did all of its work": {func(f *fakeStack) {
			f.list = slices.DeleteFunc(f.list[1:], func(p proc) bool { return p.part != wine })
			f.list = append([]proc{f.stranger}, f.list...)
		}, nil},
	} {
		var got calls
		ctl, f := fakeCtl(t, &got, nil)
		f.list = nil
		f.up(index) // stranger with the same name
		stranger := f.list[0]
		f.stranger = stranger
		f.up(partLauncher, partPush, partLive, index, web, wine)
		server := f.list[6] // of Wine. It ends when its last plugin has ended, never by us
		ctl.stack = func(a string) error {
			if got.list = append(got.list, a); a == "stop" {
				c.stop(f)
			} else if len(f.list) != 2 {
				t.Errorf("%s: start beside %v", name, f.list)
			} else {
				f.up(partLauncher, partPush, partLive, index, web)
			}
			return nil
		}
		restarted(t, ctl, &got)
		var parts []string
		for _, p := range f.killed {
			parts = append(parts, p.part)
		}
		if first := len(parts) > 0 && slices.Contains(parts, partLauncher) && parts[0] != partLauncher; first {
			t.Errorf("%s: launcher is not the first: %v", name, parts)
		}
		slices.Sort(parts)
		slices.Sort(c.killed)
		if !slices.Equal(parts, c.killed) || !slices.Contains(f.list, stranger) || !slices.Contains(f.list, server) || len(f.list) != 7 || exists(ctl.marker) {
			t.Errorf("%s: killed %v, stack %v, marker %v", name, parts, f.list, exists(ctl.marker))
		}
	}
}

// A child that no kill ends does not keep Live off.
func TestChildDoesNotHold(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, nil)
	f.list = nil
	f.up(partLauncher, partPush, partLive, index)
	f.hard = true
	ctl.stack = func(a string) error { got.list = append(got.list, a); return good(f, a) }
	restarted(t, ctl, &got)
	if !slices.Equal(got.list, []string{"stop", "work", "start"}) || exists(ctl.marker) || f.looks > 30*lookEvery || len(f.killed) == 0 {
		t.Errorf("calls %v, marker %v, %d looks, killed %v", got.list, exists(ctl.marker), f.looks, f.killed)
	}
	// Also not when we kill: 30 s, and no 5 s more for the child
	ctl, f = fakeCtl(t, &got, nil)
	f.list = nil
	f.up(partLauncher, partPush, partLive, index)
	kill := ctl.kill
	ctl.kill = func(p proc) { f.hard = p.child(); kill(p) }
	stopped := 0
	ctl.stack = func(a string) error {
		if a == "stop" {
			stopped = f.looks
		} else if took := f.looks - stopped; took > (30+3)*lookEvery {
			t.Errorf("start after %d looks", took)
		} else {
			f.up(all...)
		}
		return nil
	}
	if restarted(t, ctl, &got); exists(ctl.marker) || !has(f.killed, index) {
		t.Errorf("marker %v, killed %v", exists(ctl.marker), f.killed)
	}
}

// Before another try: Push3 that is alone goes, with its children.
func TestAloneGoesWithChildren(t *testing.T) {
	var got calls
	n := 0
	ctl, f := fakeCtl(t, &got, func(f *fakeStack, a string) error {
		if a == "stop" {
			f.gone(all...)
			return nil
		}
		if n++; n == 2 {
			if len(f.list) != 0 {
				t.Errorf("start beside %v", f.list)
			}
			return good(f, a)
		}
		f.up(partPush, web)
		f.parent[f.pid] = f.pid - 1
		return nil
	})
	if restarted(t, ctl, &got); n != 2 || len(f.list) != 3 {
		t.Errorf("%d starts, %v", n, f.list)
	}
}

// We gave up after 60 s, and then Live came. The page must not say "Turn Push off
// and on" for ever, and the marker goes.
func TestLiveComesAfterWeGaveUp(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, func(f *fakeStack, a string) error {
		if f.gone(all...); a == "start" {
			f.up(partLauncher, partPush)
		}
		return nil
	})
	old := f.list[2]
	restarted(t, ctl, &got)
	still := func(when string) {
		t.Helper()
		if ctl.State().Error == "" || ctl.StartError() == "" || !exists(ctl.marker) {
			t.Errorf("%s: page %q, marker %v", when, ctl.StartError(), exists(ctl.marker))
		}
	}
	still("no Live")
	f.list = append(f.list, old)
	still("only the old one")
	f.gone(partLive)
	f.up(partLive)
	f.young = true
	still("not 3 s old")
	f.young, f.blind = false, true
	still("no look possible")
	f.blind, ctl.busy = false, true
	still("a restart goes on")
	ctl.busy = false
	if page := ctl.State().Error; page != "" || exists(ctl.marker) {
		t.Errorf("page %q, marker %v", page, exists(ctl.marker))
	}
	if f.gone(all...); ctl.StartError() != "" { // Live ended later: other story
		t.Error("message is back")
	}
}

// A process that we did not see before the stop is not ours to kill. No second
// Live beside it.
func TestStrangerIsNotKilled(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, func(f *fakeStack, a string) error {
		f.gone(all...)
		f.up(all...) // somebody types "push3 start" at this moment
		return nil
	})
	restarted(t, ctl, &got)
	if len(f.killed) != 0 || !slices.Equal(got.list, []string{"stop"}) || exists(ctl.marker) || ctl.StartError() != noStop {
		t.Errorf("killed %v, calls %v, marker %v, page %q", f.killed, got.list, exists(ctl.marker), ctl.StartError())
	}
}

// Live is back when Live itself is there and stays, not when its launcher is.
func TestBackIsLiveItself(t *testing.T) {
	const page = "Live could not be started again: Live did not come up. Turn Push off and on."
	for name, c := range map[string]struct {
		start  func(f *fakeStack, n int)
		starts int
		page   string
		stack  int
	}{
		"slow, 50 s": {func(f *fakeStack, _ int) {
			f.up(partLauncher)
			f.in(5*5, func() { f.up(partPush) })
			f.in(50*5, func() { f.up(partLive) })
		}, 1, "", 3},
		"launcher after 2 s": {func(f *fakeStack, _ int) { f.in(2*5, func() { f.up(all...) }) }, 1, "", 3},
		"launcher ends": {func(f *fakeStack, n int) {
			f.up(partLauncher)
			f.in(5, func() { f.gone(all...) })
		}, 3, page, 0},
		"launcher ends, Push3 stays": {func(f *fakeStack, n int) {
			if len(f.list) > 0 {
				t.Errorf("start %d over %v", n, f.list)
			}
			f.up(all...)
			if n < 3 {
				f.in(5, func() { f.gone(partLauncher, partLive) })
			}
		}, 3, "", 3},
		"launcher brings no Live": {func(f *fakeStack, _ int) { f.up(partLauncher, partPush) }, 1, page, 2},
		"Live ends after 2 s, launcher brings it again": {func(f *fakeStack, _ int) {
			f.up(all...)
			f.in(2*5, func() { f.gone(partLive) })
			f.in(4*5, func() { f.up(partLive) })
		}, 1, "", 3},
		"Live ends after 2 s, all gone": {func(f *fakeStack, n int) {
			f.up(all...)
			if n == 1 {
				f.in(2*5, func() { f.gone(all...) })
			}
		}, 2, "", 3},
	} {
		var got calls
		n := 0
		ctl, f := fakeCtl(t, &got, func(f *fakeStack, a string) error {
			if a == "stop" {
				f.gone(all...)
				return nil
			}
			n++
			c.start(f, n)
			return nil
		})
		restarted(t, ctl, &got)
		if n != c.starts || ctl.StartError() != c.page || exists(ctl.marker) != (c.page != "") || len(f.list) != c.stack {
			t.Errorf("%s: %d starts, page %q, marker %v, stack %v", name, n, ctl.StartError(), exists(ctl.marker), f.list)
		}
		if f.looks > 70*lookEvery { // the page must not wait 60 s for each try
			t.Errorf("%s: %d s", name, f.looks/lookEvery)
		}
	}
}

// Even right in front of us an old Live is no answer.
func TestOldIsNeverNew(t *testing.T) {
	ctl, f := fakeCtl(t, &calls{}, nil)
	ctl.old = slices.Clone(f.list)
	if up, wait := ctl.comesUp(true); up || wait {
		t.Error("old Live counts")
	}
	f.up(partLive)
	if up, _ := ctl.comesUp(false); !up {
		t.Error("new Live beside it does not count")
	}
}

// Nothing starts while the system goes down. The next boot brings Live.
func TestNoStartAtShutdown(t *testing.T) {
	var got calls
	ctl, _ := fakeCtl(t, &got, good)
	ctl.goingDown = func() bool { return true }
	restarted(t, ctl, &got)
	if !slices.Equal(got.list, []string{"stop", "work"}) || !exists(ctl.marker) {
		t.Errorf("calls %v, marker %v", got.list, exists(ctl.marker))
	}
}

func TestLimits(t *testing.T) {
	c := New()
	s := func(looks int) float64 { return float64(looks) * c.tick.Seconds() / lookEvery }
	if s(goneLooks) != 30 || s(killLooks) != 5 || s(upLooks) != 60 || s(stayLooks) != 3 || s(1) != 0.2 {
		t.Error("not the seconds of the rules")
	}
	if stop := c.limit + c.answer + 40*c.tick + c.pause + c.changes; c.silence < stop+20*c.tick {
		t.Errorf("guard takes over in the middle of a good restart: %v", stop)
	}
	if try := c.limit + c.answer + 63*c.tick + c.retry; c.silence < try+20*c.tick {
		t.Errorf("guard takes over in the middle of a good start: %v", try)
	}
	if most := 2*c.limit + 40*c.tick + 300*c.tick + c.pause + 3*(c.limit+c.answer+68*c.tick+c.retry); c.guardWork < most {
		t.Errorf("guard may need %v", most)
	}
}
