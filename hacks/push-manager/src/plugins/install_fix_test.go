package plugins

import (
	"context"
	"encoding/binary"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"push-manager/pluginracks"
)

// readyPreset: a small .vstpreset of this class.
func readyPreset(class string) string {
	le := binary.LittleEndian
	b := append([]byte("VST3\x01\x00\x00\x00"), class...)
	b = append(le.AppendUint64(b, 52), "stat"...)
	b = append(le.AppendUint32(append(b, "List"...), 1), "Comp"...)
	return string(le.AppendUint64(le.AppendUint64(b, 48), 4))
}

// cancelAt installs, and at the last download calls do, then stops.
func (sh *shop) cancelAt(do func()) {
	sh.t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	_, err := sh.Install(ctx, sh.recipe(), func(step string, _, _ int64) {
		if step == "Downloading presets from muted.io" {
			do()
			cancel()
		}
	})
	if !errors.Is(err, context.Canceled) || strings.Contains(err.Error(), "taken back") {
		sh.t.Fatalf("%v", err)
	}
}

func TestUndoKeepsUsersBundle(t *testing.T) {
	sh := newShop(t)
	mine := sh.vst3("Vital.vst3/" + linuxFile)
	sh.cancelAt(func() { sh.put(mine, "user's own") })
	sh.clean()
	sh.wantFile(mine, "user's own")
	if exists(sh.vst3("Vital FX.vst3")) {
		t.Error("ours is left")
	}
	if st := sh.state(); len(st.Plugins)+len(st.Packs) != 0 {
		t.Fatalf("%+v", st)
	}
	// an old entry for that path does not come back: the bundle is not ours
	sh = newShop(t)
	mine = sh.vst3("Vital.vst3/" + linuxFile)
	sh.ok(sh.save(State{Plugins: []Plugin{{ID: "vital", Name: "Vital", Phase: "ready", Version: "0",
		Bundles: map[string]string{sh.vst3("Vital.vst3"): "gone"}, Classes: map[string]string{vital: "Vital.vst3"}}}}))
	sh.cancelAt(func() { sh.put(mine, "user's own") })
	sh.wantFile(mine, "user's own")
	if st := sh.state(); len(st.Plugins) != 0 {
		t.Fatalf("%+v", st)
	}
}

func TestUndoBundleGone(t *testing.T) {
	sh := newShop(t)
	sh.cancelAt(func() { sh.ok(os.RemoveAll(sh.vst3("Vital.vst3"))) })
	sh.nothing()
}

func TestAddPresetsBeforePlugin(t *testing.T) {
	sh := newShop(t)
	res := sh.addFiles("A presets.zip", string(zipped(t, "One.vital", preset1)), "B synth.zip", string(zipped(t, "Syn.vst3/"+linuxFile, "so")))
	sh.wantResult(res, Result{Plugins: []string{"Syn"}, Packs: []string{"A presets"}, Notes: []string{"Syn: 1 preset added."}})
}

func TestRoomShrinks(t *testing.T) {
	for at, want := range []string{"3 GB are needed", "Vital could not be unpacked: ", "Vital could not be installed: ",
		"The presets from Factory could not be added: ", "The presets from Factory could not be added: ", "The presets from muted.io could not be unpacked: ",
		"The presets from muted.io could not be added: ", "The presets from muted.io could not be added: "} {
		sh := newShop(t)
		calls := 0
		sh.Free = func(string) (uint64, error) {
			if calls++; calls > at {
				return minFree - 1, nil
			}
			return minFree, nil
		}
		res, err := sh.Install(context.Background(), sh.recipe(), nil)
		if at < 3 {
			wantErr(t, err, want)
			wantErr(t, err, "3 GB are needed")
			sh.nothing()
			continue
		}
		sh.ok(err)
		if len(res.Plugins) != 1 || len(res.Packs) != at/5 || len(res.Notes) == 0 || !strings.HasPrefix(res.Notes[0], want) || !strings.Contains(res.Notes[0], "3 GB are needed") {
			t.Errorf("%d: %+v", at, res)
		}
	}
}

func TestJobBudget(t *testing.T) {
	defer func(b int64, f int) { jobBytes, jobFiles = b, f }(jobBytes, jobFiles)
	if jobBytes != 2<<30 || jobFiles != 20000 {
		t.Errorf("%d bytes, %d files", jobBytes, jobFiles)
	}
	for _, c := range []struct {
		bytes int64
		files int
		why   string
	}{{2 << 30, 3, "too many files"}, {150, 20000, "too big"}} {
		jobBytes, jobFiles = c.bytes, c.files
		sh := newShop(t)
		a := string(zipped(t, "a.txt", strings.Repeat("a", 50), "b.txt", strings.Repeat("b", 50)))
		sh.wantResult(sh.addFiles("1.zip", a), notes("No plugin or known preset in this file."))
		res := sh.addFiles("1.zip", a, "2.zip", a)
		if len(res.Notes) != 2 || !strings.HasPrefix(res.Notes[0], "2.zip could not be unpacked: ") || !strings.Contains(res.Notes[0], c.why) {
			t.Errorf("%q", res.Notes)
		}
	}
}

func TestMissingPluginHasName(t *testing.T) {
	sh := newShop(t)
	other := strings.Repeat("0", 31) + "1"
	res := sh.addFiles("a.vitalbank", string(zipped(t, "One.vital", preset1)), "b.vital", preset2, "c.h2p", "#AM=Diva\n",
		"d.vstpreset", readyPreset(surge), "e.vstpreset", readyPreset(other))
	slices.Sort(res.Notes)
	sh.wantResult(res, notes("These presets are for a plugin that is not installed.", "These presets need Diva, which is not installed.",
		"These presets need Surge XT, which is not installed.", "These presets need Vital, which is not installed."))
}

func TestFailedCheckOncePerJob(t *testing.T) {
	sh := newShop(t)
	sh.put(sh.vst3("A.vst3/"+linuxFile), "x")
	sh.put(sh.vst3("B.vst3/"+linuxFile), "x")
	n := 0
	stop := func() {}
	sh.Check = fakeCheck(func(string) (pluginracks.Info, error) {
		n++
		stop()
		return pluginracks.Info{}, errors.New("timeout")
	})
	sh.addFiles("a.vital", preset1, "b.vstpreset", readyPreset(surge))
	if n != 2 {
		t.Errorf("%d checks, want 2", n)
	}
	// stopped between bundles. A new job asks again
	n = 0
	ctx, cancel := context.WithCancel(context.Background())
	stop = cancel
	_, err := sh.AddFiles(ctx, sh.upload("a.vital", preset1), nil)
	if n != 1 || !errors.Is(err, context.Canceled) {
		t.Errorf("%d checks, %v", n, err)
	}
}

func TestUnpackFailureSaysSo(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	m := &r.Presets[1]
	m.URL, m.SHA256, m.Size = sh.serve("/bad.zip", []byte("not a zip"))
	res := sh.install(r)
	if len(res.Notes) != 1 || !strings.HasPrefix(res.Notes[0], "The presets from muted.io could not be unpacked: ") {
		t.Fatalf("%q", res.Notes)
	}
	sh = newShop(t)
	r = sh.recipe()
	r.Package.URL, r.Package.SHA256, r.Package.Size = sh.serve("/bad.zip", []byte("not a zip"))
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "Vital could not be unpacked: ")
	sh.nothing()
}

func TestStagedFolderSynced(t *testing.T) {
	sh := newShop(t)
	var synced []string
	was := syncDir
	defer func() { syncDir = was }()
	syncDir = func(r *os.Root) error {
		if exists(filepath.Join(r.Name(), "Vital.vst3")) { // after the rename
			synced = append(synced, r.Name())
		}
		return was(r)
	}
	sh.put(sh.vst3("Vital.vst3/"+linuxFile), "by hand")
	sh.install(sh.recipe())
	if !slices.Contains(synced, sh.staged()) {
		t.Errorf("synced %q", synced)
	}
}

func TestMessagesAreOneLine(t *testing.T) {
	sh := newShop(t)
	sh.ok(os.MkdirAll(sh.stateFile()+".tmp", 0o755)) // save fails, and again in the undo
	_, err := sh.Install(context.Background(), sh.recipe(), nil)
	wantErr(t, err, "; ")
	if strings.Contains(err.Error(), "\n") {
		t.Errorf("%q", err)
	}
	sh.ok(os.Remove(sh.stateFile() + ".tmp"))
	sh.Check = fakeCheck(func(string) (pluginracks.Info, error) {
		return pluginracks.Info{}, errors.Join(errors.New("one"), errors.New("two\n"))
	})
	sh.wantResult(sh.addFiles("A.vst3/"+linuxFile, "x"), notes("A does not work on Push: one; two"))
}
