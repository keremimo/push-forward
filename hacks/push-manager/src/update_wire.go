package main

// update_wire.go -- updates of Push Hack: the Rust part does them (daemon/src/update). Our own code
// (package update) is for when that part is not used: file go-parts, or it does not start. Then we
// own the files in <push-hack>/update. Plan: plans/2026-10-20-push-hack-self-update.md.

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"math/rand"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"push-manager/brand"
	"push-manager/rustpart"
	"push-manager/update"
)

// remoteScriptsRoot is Live's Remote Scripts folder in the User Library. The
// update swaps the one folder PushHack inside it and touches nothing else.
// A variable only so tests can point it at a temp directory.
var remoteScriptsRoot = "/data/Music/Ableton/User Library/Remote Scripts"

// goUpdates: our own code, once we are the owner.
type goUpdates struct {
	checker *update.Checker
	applier *update.Applier
	api     *update.API
	mux     *http.ServeMux
}

var (
	ownUpdates atomic.Pointer[goUpdates]
	partUpdate atomic.Pointer[rustpart.Update] // last news of the Rust part
)

// updateNow: what the screen shows. Takes no time.
func updateNow() (u rustpart.Update) {
	own := ownUpdates.Load()
	if own == nil {
		if news := partUpdate.Load(); news != nil {
			u = *news
		}
		return u
	}
	s, a := own.checker.Status(), own.applier.State()
	u.Off, u.Refused = s.NoAddress, s.Refused
	u.Offer, _ = own.checker.Pending()
	u.Installer, _ = own.checker.NeedsInstaller()
	u.Phase, u.Version, u.Error = a.Phase, a.Version, a.Error
	return u
}

// handleUpdate: our own /api/update/*.
func handleUpdate(w http.ResponseWriter, r *http.Request) {
	own := ownUpdates.Load()
	if own == nil {
		folderFail(w, http.StatusConflict, errStarting.Error())
		return
	}
	own.mux.ServeHTTP(w, r)
}

// updateSettings: for the Rust part. The same as our own code has.
func updateSettings(configDir string) *rustpart.Updates {
	hacks := filepath.Dir(configDir)
	top := filepath.Dir(hacks)
	release, bench := update.KeyTexts()
	return &rustpart.Updates{
		URL: brand.UpdateURL, Slug: brand.Slug, ReleaseKeys: release, BenchKeys: bench,
		Dir: filepath.Join(top, "update"), Hacks: hacks, Logs: filepath.Join(top, "logs"),
		Script: filepath.Join(remoteScriptsRoot, "PushHack"), Init: initdDir,
	}
}

// updateDirFor: state lives in <push-hack dir>/update/, two levels above this
// hack's own dir.
func updateDirFor(configPath string) string {
	dir := filepath.Join(filepath.Dir(configPath), "..", "..", "update")
	if abs, err := filepath.Abs(dir); err == nil {
		dir = abs
	}
	return dir
}

// startUpdateChecker makes our own code the owner, and starts the daily check.
func startUpdateChecker(configPath string) {
	dir := updateDirFor(configPath)
	hacks := filepath.Dir(filepath.Dir(filepath.Clean(configPath)))
	if abs, err := filepath.Abs(hacks); err == nil {
		hacks = abs
	}
	logDir := filepath.Join(filepath.Dir(hacks), "logs")

	update.Recover(dir, update.Targets(hacks), buildVersion, time.Now(), log.Printf) // an update cut off by a power loss

	keys, err := update.BuiltInKeys(buildVersion)
	if err != nil {
		log.Printf("no update can be installed: %v", err)
	}
	// Signature decides, not the address: repo can get a new name.
	prefixes := []string{"https://github.com/"}
	// state.json is from the original and our old builds: never read, their releases
	// are not ours. Bench has its own file: its versions are not newest seen for others.
	state := "release-state.json"
	if update.Bench(buildVersion) {
		state = "release-state-bench.json"
		if u, err := url.Parse(brand.UpdateURL); err == nil && u.Scheme != "" && u.Host != "" {
			prefixes = append(prefixes, u.Scheme+"://"+u.Host+"/")
		}
	}
	targets := update.Targets(hacks)
	dirs := map[string]string{"remote-script/PushHack": filepath.Join(remoteScriptsRoot, "PushHack")}

	store := update.OpenStore(filepath.Join(dir, "settings.json"))
	checker := update.New(update.Config{
		Installed:         buildVersion,
		URL:               brand.UpdateURL,
		StatePath:         filepath.Join(dir, state),
		AutoCheck:         store.AutoCheck,
		IncludePrerelease: store.IncludePrerelease,
		Logf:              log.Printf,
		Keys:              keys,
		AllowedPrefixes:   prefixes,
		Targets:           targets,
		Dirs:              dirs,
		Layout:            installedLayout,
	})
	applier := update.NewApplier(update.ApplyConfig{
		Dir:             dir,
		Targets:         targets,
		Dirs:            dirs,
		ExecFiles:       map[string]bool{"push-manager/push-manager": true, "push-catalog/push-catalog": true},
		AllowedPrefixes: prefixes,
		Installed:       buildVersion,
		Vet:             checker.Vet,
		Layout:          installedLayout,
		LoadedShm:       loadedHookShmVersion,
		StartHelper:     func(binary string) (<-chan error, error) { return startUpdateHelper(binary, dir, logDir) },
		Logf:            log.Printf,
	})
	own := &goUpdates{checker: checker, applier: applier, mux: http.NewServeMux()}
	own.api = &update.API{C: checker, S: store, A: applier, Dir: dir, Guard: guardUpdate}
	own.api.Register(own.mux)
	ownUpdates.Store(own)

	go func() {
		waitForBootSettle() // no network use while USB-A settles; no-op on a restart
		// 1 min, plus up to 10 min of jitter, so a fleet does not call together.
		checker.Run(context.Background(), time.Minute+time.Duration(rand.Int63n(int64(10*time.Minute))))
	}()
}

var errUpdateRuns = errors.New("Push Hack is being updated. Try again when it is done.")

// Of our own code. For all: turn.updates. var: tests
var updateRunningFn = func() bool { own := ownUpdates.Load(); return own != nil && own.applier.Busy() }

// installedLayout: number in our three service scripts, written by install.sh.
func installedLayout() int {
	var scripts []string
	for _, id := range []string{"push-manager", "push-catalog", "push-display"} {
		scripts = append(scripts, filepath.Join(initdDir, "push-hack-"+id))
	}
	return update.InstalledLayout(scripts...)
}

// guardUpdate: an update restarts push-manager, so not in the middle of a
// plugin job or while we have Live stopped. The other way round: pluginsBlocked.
func guardUpdate(start func() error) error {
	st := &pluginsState
	st.Lock()
	defer st.Unlock() // no job may start before the update counts as running
	if err := updateBlocked(); err != nil {
		return err
	}
	return start()
}

// updateBlocked: lock of pluginsState held.
func updateBlocked() error {
	switch {
	case turn.job():
		return errPluginJob
	case turn.held():
		return heldErr()
	case turn.live():
		return errors.New("Live is restarting. Try again when it is done.")
	}
	return nil
}

// loadedHookShmVersion reads the version the display hook in Push3 wrote at
// the head of the shared framebuffer. ok is false when no hook is loaded.
func loadedHookShmVersion() (uint32, bool) {
	f, err := os.Open("/data/push-hack/hacks/push-display/framebuf")
	if err != nil {
		return 0, false
	}
	defer f.Close()
	var h [8]byte
	if _, err := io.ReadFull(f, h[:]); err != nil {
		return 0, false
	}
	if binary.LittleEndian.Uint32(h[0:]) != 0x50555348 { // "HSUP": the hook's magic
		return 0, false
	}
	return binary.LittleEndian.Uint32(h[4:]), true
}

// startUpdateHelper runs "<binary> -finish-update" in its own session, so
// stopping push-manager does not stop it. The channel gets its exit status if
// it ends while this process still runs.
func startUpdateHelper(binary, dir, logDir string) (<-chan error, error) {
	_ = os.MkdirAll(logDir, 0o755)
	lf, err := os.OpenFile(filepath.Join(logDir, "update.log"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return nil, err
	}
	cmd := exec.Command(binary, "-finish-update", "-update-dir", dir)
	cmd.Stdout, cmd.Stderr = lf, lf
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		lf.Close()
		return nil, err
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait(); lf.Close() }() // also reaps it
	return done, nil
}

// finishUpdate is the helper. inRust: the Rust part made the update, so its program works, and does
// the rest too. Else we do: a release whose Rust part cannot start must still find its way to the next.
// A session of our own: the end of Push Manager must not end us. Gives the exit code.
func finishUpdate(dir string, inRust bool) int {
	_, _ = syscall.Setsid() // an error: we have one
	if inRust {
		err := rustpart.Become("pm-update", "-finish-update", "-update-dir", dir)
		log.Printf("finish-update: %v. Go does it", err)
	}
	return runFinishUpdate(dir)
}

// runFinishUpdate: restart what changed, check it, roll back if it fails. Gives the exit code.
func runFinishUpdate(dir string) int {
	log.SetFlags(log.LstdFlags)
	pids := map[string]int{} // read before "stop": the init script deletes the pidfile
	var mu sync.Mutex
	cfg := update.FinishConfig{
		Dir:        dir,
		ManagerURL: "http://127.0.0.1:7701/api/status",
		CatalogURL: "http://127.0.0.1:7702/api/installed",
		Health:     httpHealth,
		Logf:       log.Printf,
		Service: func(name, action string) error {
			if action == "stop" {
				if b, err := os.ReadFile("/var/run/" + name + ".pid"); err == nil {
					if pid, err := strconv.Atoi(strings.TrimSpace(string(b))); err == nil {
						mu.Lock()
						pids[name] = pid
						mu.Unlock()
					}
				}
			}
			out, err := exec.Command("/etc/init.d/"+name, action).CombinedOutput()
			if err != nil {
				return fmt.Errorf("%s %s: %v: %s", name, action, err, strings.TrimSpace(string(out)))
			}
			return nil
		},
		Alive: func(name string) bool {
			b, err := os.ReadFile("/var/run/" + name + ".pid")
			if err != nil {
				return false
			}
			pid, err := strconv.Atoi(strings.TrimSpace(string(b)))
			return err == nil && pid > 0 && syscall.Kill(pid, 0) == nil
		},
		WaitExit: func(name string) error {
			mu.Lock()
			pid := pids[name]
			mu.Unlock()
			if pid <= 0 {
				return nil
			}
			for i := 0; i < 80; i++ { // 8 s
				if syscall.Kill(pid, 0) != nil {
					return nil
				}
				time.Sleep(100 * time.Millisecond)
			}
			log.Printf("%s (pid %d) did not exit in 8 s; killing it", name, pid)
			_ = syscall.Kill(pid, syscall.SIGKILL)
			time.Sleep(300 * time.Millisecond)
			return nil
		},
	}
	if err := update.Finish(cfg); err != nil {
		log.Printf("finish-update: %v", err)
		return 1
	}
	return 0
}

// httpHealth GETs url; for push-manager's /api/status it returns hack_version.
func httpHealth(u string) (string, error) {
	c := &http.Client{Timeout: 3 * time.Second}
	resp, err := c.Get(u)
	if err != nil {
		return "", err
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return "", fmt.Errorf("answered %s", resp.Status)
	}
	var body struct {
		HackVersion string `json:"hack_version"`
	}
	_ = json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&body)
	return body.HackVersion, nil
}
