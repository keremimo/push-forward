package main

import (
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"push-manager/pluginracks"
)

type fakeRuns struct {
	mu          sync.Mutex
	syncs, clrs int
	done        chan struct{}
	block       chan struct{}
	mtime       time.Time
}

func useFakeRacks(t *testing.T) *fakeRuns {
	t.Helper()
	f := &fakeRuns{done: make(chan struct{}, 16), mtime: time.Unix(100, 0)}
	oldS, oldF, oldC, oldM := pluginracksSettingsFile, pluginracksSyncFn, pluginracksClearFn, pluginracksMtimeFn
	pluginracksSettingsFile = filepath.Join(t.TempDir(), "p", "settings.json")
	pluginracksSyncFn = func() pluginracks.Result {
		if f.block != nil {
			<-f.block
		}
		f.mu.Lock()
		f.syncs++
		f.mu.Unlock()
		f.done <- struct{}{}
		return pluginracks.Result{Written: 3}
	}
	pluginracksClearFn = func() pluginracks.Result {
		f.mu.Lock()
		f.clrs++
		f.mu.Unlock()
		f.done <- struct{}{}
		return pluginracks.Result{Removed: 3}
	}
	pluginracksMtimeFn = func() time.Time { f.mu.Lock(); defer f.mu.Unlock(); return f.mtime }
	pluginracksState.Lock()
	pluginracksState.running = false
	pluginracksState.loaded = false
	pluginracksState.enabled = false
	pluginracksState.lastRun = time.Time{}
	pluginracksState.lastMtime = time.Time{}
	pluginracksState.last = pluginracks.Result{}
	pluginracksState.Unlock()
	t.Cleanup(func() {
		pluginracksRunHook = nil
		pluginracksSettingsFile, pluginracksSyncFn, pluginracksClearFn, pluginracksMtimeFn = oldS, oldF, oldC, oldM
	})
	return f
}

func (f *fakeRuns) wait(t *testing.T) {
	t.Helper()
	select {
	case <-f.done:
	case <-time.After(3 * time.Second):
		t.Fatal("run did not happen")
	}
	// let the goroutine clear the running flag
	for i := 0; i < 200; i++ {
		pluginracksState.Lock()
		r := pluginracksState.running
		pluginracksState.Unlock()
		if !r {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatal("still running")
}

func (f *fakeRuns) counts() (int, int) { f.mu.Lock(); defer f.mu.Unlock(); return f.syncs, f.clrs }

func TestPluginracksOffByDefault(t *testing.T) {
	useFakeRacks(t)
	rec := httptest.NewRecorder()
	handlePluginracks(rec, httptest.NewRequest(http.MethodGet, "/", nil))
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), `"enabled": false`) {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
}

func TestPluginracksEnableRunsSync(t *testing.T) {
	f := useFakeRacks(t)
	if rec := post(handlePluginracks, `{"enabled":true}`); rec.Code != 200 {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
	f.wait(t)
	if s, c := f.counts(); s != 1 || c != 0 {
		t.Fatalf("syncs %d clears %d", s, c)
	}
	b, _ := os.ReadFile(pluginracksSettingsFile)
	if !strings.Contains(string(b), "true") {
		t.Fatalf("settings: %s", b)
	}
}

func TestPluginracksDisableClears(t *testing.T) {
	f := useFakeRacks(t)
	if rec := post(handlePluginracks, `{"enabled":false}`); rec.Code != 200 {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
	f.wait(t)
	if s, c := f.counts(); s != 0 || c != 1 {
		t.Fatalf("syncs %d clears %d", s, c)
	}
	if pluginracksEnabledNow() {
		t.Fatal("still enabled")
	}
}

func TestPluginracksBusy(t *testing.T) {
	f := useFakeRacks(t)
	f.block = make(chan struct{})
	post(handlePluginracks, `{"enabled":true}`)
	if rec := post(handlePluginracksRebuild, ``); rec.Code != http.StatusConflict {
		t.Fatalf("rebuild: %d", rec.Code)
	}
	if rec := post(handlePluginracks, `{"enabled":false}`); rec.Code != http.StatusConflict {
		t.Fatalf("switch: %d", rec.Code)
	}
	if !pluginracksEnabledNow() {
		t.Fatal("busy switch changed the setting")
	}
	close(f.block)
	f.wait(t)
	post(handlePluginracksRebuild, ``)
	f.wait(t)
}

func TestPluginracksRebuildWhenOff(t *testing.T) {
	useFakeRacks(t)
	if rec := post(handlePluginracksRebuild, ``); rec.Code != http.StatusConflict {
		t.Fatalf("%d", rec.Code)
	}
}

func TestPluginracksTimerOnlyOnChange(t *testing.T) {
	f := useFakeRacks(t)
	if err := savePluginracksEnabled(true); err != nil {
		t.Fatal(err)
	}
	pluginracksState.Lock()
	pluginracksState.loaded = false
	pluginracksState.Unlock()
	pluginracksTick()
	f.wait(t)
	pluginracksTick() // same mtime
	time.Sleep(50 * time.Millisecond)
	if s, _ := f.counts(); s != 1 {
		t.Fatalf("same mtime synced: %d", s)
	}
	f.mu.Lock()
	f.mtime = time.Unix(200, 0)
	f.mu.Unlock()
	pluginracksTick()
	f.wait(t)
	if s, _ := f.counts(); s != 2 {
		t.Fatalf("changed mtime: %d", s)
	}
}

func TestPluginracksTickOnFoldersChange(t *testing.T) {
	f := useFakeRacks(t)
	dir := t.TempDir()
	oldDB, oldFolders := pluginracksDB, pluginFoldersFile
	pluginracksDB, pluginFoldersFile = filepath.Join(dir, "db"), filepath.Join(dir, "folders.json")
	pluginracksMtimeFn = func() time.Time { return newestMTime(pluginracksDB, pluginFoldersFile) }
	t.Cleanup(func() { pluginracksDB, pluginFoldersFile = oldDB, oldFolders })
	os.WriteFile(pluginracksDB, []byte("x"), 0o644)
	os.Chtimes(pluginracksDB, time.Unix(100, 0), time.Unix(100, 0))
	savePluginracksEnabled(true)
	pluginracksTick()
	f.wait(t)
	pluginracksTick()
	time.Sleep(50 * time.Millisecond)
	if s, _ := f.counts(); s != 1 {
		t.Fatalf("no change synced: %d", s)
	}
	os.WriteFile(pluginFoldersFile, []byte("{}"), 0o644)
	os.Chtimes(pluginFoldersFile, time.Unix(300, 0), time.Unix(300, 0))
	pluginracksTick()
	f.wait(t)
	if s, _ := f.counts(); s != 2 {
		t.Fatalf("folders change: %d", s)
	}
}

func pluginracksEnabledNow() bool {
	pluginracksState.Lock()
	defer pluginracksState.Unlock()
	return enabledLocked()
}

func TestPluginracksNoSyncAfterDisable(t *testing.T) {
	f := useFakeRacks(t)
	post(handlePluginracks, `{"enabled":true}`)
	f.wait(t)
	// A rebuild claims its run; before the run starts, the switch goes off.
	pluginracksRunHook = func() {
		pluginracksState.Lock()
		pluginracksState.enabled = false
		pluginracksState.Unlock()
	}
	if rec := post(handlePluginracksRebuild, ``); rec.Code != 200 {
		t.Fatalf("rebuild: %d", rec.Code)
	}
	for i := 0; i < 200; i++ {
		pluginracksState.Lock()
		r := pluginracksState.running
		pluginracksState.Unlock()
		if !r {
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	if s, _ := f.counts(); s != 1 {
		t.Fatalf("sync ran after disable: %d", s)
	}
}

func TestPluginracksSaveFailNoRun(t *testing.T) {
	f := useFakeRacks(t)
	dir := t.TempDir()
	blocker := filepath.Join(dir, "file")
	os.WriteFile(blocker, []byte("x"), 0o644)
	pluginracksSettingsFile = filepath.Join(blocker, "settings.json") // parent is a file
	if rec := post(handlePluginracks, `{"enabled":true}`); rec.Code != 500 {
		t.Fatalf("%d", rec.Code)
	}
	time.Sleep(50 * time.Millisecond)
	if s, c := f.counts(); s != 0 || c != 0 {
		t.Fatalf("ran: %d %d", s, c)
	}
	rec := httptest.NewRecorder()
	handlePluginracks(rec, httptest.NewRequest(http.MethodGet, "/", nil))
	if !strings.Contains(rec.Body.String(), `"enabled": false`) || !strings.Contains(rec.Body.String(), `"running": false`) {
		t.Fatalf("%s", rec.Body)
	}
}

func TestPluginracksPanicRecovered(t *testing.T) {
	f := useFakeRacks(t)
	pluginracksSyncFn = func() pluginracks.Result { f.done <- struct{}{}; panic("boom") }
	post(handlePluginracks, `{"enabled":true}`)
	f.wait(t)
	pluginracksState.Lock()
	defer pluginracksState.Unlock()
	if !strings.HasPrefix(pluginracksState.last.Err, "panic: boom") || pluginracksState.running {
		t.Fatalf("%+v running=%v", pluginracksState.last, pluginracksState.running)
	}
}

// Live keeps new plugins in the -wal file; the .db file stays old for hours.
func TestPluginracksWatchesWal(t *testing.T) {
	found := false
	for _, f := range pluginracksWatched {
		found = found || f == pluginracksDB+"-wal"
	}
	if !found {
		t.Fatalf("-wal not watched: %v", pluginracksWatched)
	}
}
