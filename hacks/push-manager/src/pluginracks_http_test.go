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
	pluginracksState.lastRun = time.Time{}
	pluginracksState.lastMtime = time.Time{}
	pluginracksState.last = pluginracks.Result{}
	pluginracksState.Unlock()
	t.Cleanup(func() {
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
	if pluginracksEnabled() {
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
	if !pluginracksEnabled() {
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
