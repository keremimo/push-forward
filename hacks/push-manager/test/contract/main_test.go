// What community hacks rely on (docs/contract.md), tried as a hack does it: with core from Go's module
// server, no `replace`, against the finished programs. Run by scripts/test/contract_test.sh, in a
// container: it writes to /data and /etc and starts programs.
//
// Twice: with core v0.3.0 (go.mod, oldest one that catalog hacks can use) and with the newest
// (new.mod, build tag "newer").
package contract

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/hackcfg"
	"github.com/federico-pepe/ableton-push-hack/core/pmclient"
)

// Written out, not from core or our sources: a change there must not change the test
const (
	base    = "http://127.0.0.1:7701"
	catalog = "http://127.0.0.1:7702"
	top     = "/data/push-hack"
	hacks   = top + "/hacks"
	screen  = hacks + "/push-display"
	library = "/data/Music/Ableton/User Library"
	box     = "/box" // what contract_test.sh sends
)

func must(err error) {
	if err != nil {
		panic(err)
	}
}

func write(path string, data []byte, mode os.FileMode) {
	must(os.MkdirAll(filepath.Dir(path), 0o755))
	must(os.WriteFile(path, data, mode))
	must(os.Chmod(path, mode))
}

func copyFile(from, to string, mode os.FileMode) {
	data, err := os.ReadFile(from)
	must(err)
	write(to, data, mode)
}

// until: f gets true in time.
func until(t testing.TB, what string, limit time.Duration, f func() bool) {
	t.Helper()
	for end := time.Now().Add(limit); !f(); time.Sleep(10 * time.Millisecond) {
		if time.Now().After(end) {
			t.Fatalf("waited %v for %s", limit, what)
		}
	}
}

func TestMain(m *testing.M) {
	// the store starts this same program as the hack "demo"
	if len(os.Args) == 3 && os.Args[1] == "-config" {
		beHack(os.Args[2])
		return
	}
	if _, err := os.Stat("/.dockerenv"); err != nil || os.Getenv("CONTRACT_BOX") != "1" {
		fmt.Println("only in the container of scripts/test/contract_test.sh")
		os.Exit(2)
	}
	os.Exit(run(m))
}

func run(m *testing.M) int {
	must(os.RemoveAll("/data"))
	install()
	defer killAll()
	live := exec.Command("python3", "-B", box+"/contract/live.py", box+"/remote-script")
	live.Stdout, live.Stderr = os.Stdout, os.Stderr
	must(live.Start())
	defer live.Process.Kill() //nolint:errcheck
	startManager()
	service("push-catalog", "start")
	wait("Push Manager", func() bool { st, err := pmclient.New(base).DisplayStatus(); return err == nil && st.Connected })
	wait("Push Catalog", func() bool { return status(http.MethodGet, catalog+"/api/installed", "") == 200 })
	wait("the script", func() bool { _, err := pmclient.New(base).Tempo(); return err == nil })
	code := m.Run()
	if code != 0 {
		for _, f := range []string{"push-manager", "push-catalog", "demo"} {
			data, _ := os.ReadFile(top + "/logs/" + f + ".log")
			fmt.Printf("--- %s.log\n%s\n", f, data)
		}
	}
	return code
}

func wait(what string, f func() bool) {
	for end := time.Now().Add(20 * time.Second); !f(); time.Sleep(20 * time.Millisecond) {
		if time.Now().After(end) {
			data, _ := os.ReadFile(top + "/logs/push-manager.log")
			panic("no " + what + "\n" + string(data))
		}
	}
}

// install: the folders as install.sh leaves them, and files as the hook makes them.
func install() {
	fill := strings.NewReplacer("${USER_DATA}", "/data", "${CATALOG_URL}", "file://"+box+"/made/catalog.json")
	for _, id := range []string{"push-manager", "push-catalog"} {
		copyFile(box+"/"+id, hacks+"/"+id+"/"+id, 0o755)
		data, err := os.ReadFile(box + "/hacks/" + id + "/hack.json")
		must(err)
		write(hacks+"/"+id+"/hack.json", []byte(fill.Replace(string(data))), 0o644)
		copyFile(box+"/made/push-hack-"+id, "/etc/init.d/push-hack-"+id, 0o755)
	}
	copyFile(box+"/hacks/push-display/hack.json", screen+"/hack.json", 0o644)
	head := func(magic uint32, rest ...uint32) []byte {
		out := binary.LittleEndian.AppendUint32(nil, magic)
		for _, n := range rest {
			out = binary.LittleEndian.AppendUint32(out, n)
		}
		return out
	}
	// version 1, mode 0, frame 1: Push3 runs, no start picture
	write(screen+"/framebuf", append(head(0x50555348, 1, 0, 1), make([]byte, display.TotalBytes)...), 0o664)
	mirror := append(head(0x4D495252, 1, 2, 0), make([]byte, display.FrameBytes)...)
	display.ToWire(mirror[16:], make([]byte, display.FrameBytes))
	write(screen+"/mirror", mirror, 0o664)
	write(screen+"/midiflt", head(0x4D464C54, 0, 0, 0), 0o664)
	must(os.CopyFS(library+"/Remote Scripts/PushHack", os.DirFS(box+"/remote-script/PushHack")))
	must(os.MkdirAll(top+"/logs", 0o755))
	publish("demo", "1.2.3", map[string]any{
		"id": "demo", "name": "Demo", "version": "1.2.3", "binary": "demo", "enabled": true, "description": "x", "author": "me",
		"web_ui":    map[string]any{"label": "Demo", "path": "/"},
		"shadow_ui": map[string]any{"label": "DEMO", "path": "/api/shadow"},
		"surface":   map[string]any{"label": "DEMO", "color": "violet"},
	})
}

var listed []map[string]any

// publish a hack: catalog entry, release.json and archive with the fields of catalog/schema.md.
// Only the address of release.json is ours: no internet here.
func publish(id, version string, hack map[string]any) {
	program, err := os.ReadFile("/proc/self/exe")
	must(err)
	text, err := json.Marshal(hack)
	must(err)
	var all bytes.Buffer
	zip, _ := gzip.NewWriterLevel(&all, gzip.BestSpeed)
	out := tar.NewWriter(zip)
	add := func(name string, mode int64, data []byte) {
		h := &tar.Header{Name: id + "/" + name, Mode: mode, Size: int64(len(data)), Uid: 501, Gid: 20, Typeflag: tar.TypeReg}
		if name == "" {
			h.Typeflag = tar.TypeDir
		}
		must(out.WriteHeader(h))
		_, err := out.Write(data)
		must(err)
	}
	add("", 0o755, nil)
	add("hack.json", 0o644, text)
	add(id, 0o755, program)
	must(out.Close())
	must(zip.Close())
	dir := box + "/made/"
	write(dir+id+".tar.gz", all.Bytes(), 0o644)
	release, _ := json.Marshal(map[string]string{"version": version, "download_url": "file://" + dir + id + ".tar.gz", "released_at": "2026-08-28T13:39:00Z"})
	write(dir+id+".json", release, 0o644)
	listed = append(listed, map[string]any{"id": id, "name": id, "description": "x", "author": "me", "homepage": "https://github.com/me/" + id,
		"github_repo": "me/" + id, "default_branch": "main", "asset_name": id + ".tar.gz", "release_url": "file://" + dir + id + ".json"})
	list, _ := json.Marshal(map[string]any{"catalog_version": 2, "hacks": listed})
	write(dir+"catalog.json", list, 0o644)
}

func service(id, what string) string {
	out, err := exec.Command("sh", "/etc/init.d/push-hack-"+id, what).CombinedOutput()
	if err != nil {
		panic(fmt.Sprintf("%s %s: %v\n%s", id, what, err, out))
	}
	return string(out)
}

func startManager() { service("push-manager", "start") }

func killAll() {
	for _, id := range []string{"demo", "push-catalog", "push-manager"} {
		if _, err := os.Stat("/etc/init.d/push-hack-" + id); err == nil {
			exec.Command("sh", "/etc/init.d/push-hack-"+id, "stop").Run() //nolint:errcheck
		}
	}
	exec.Command("sh", "-c", "rm -f /etc/init.d/push-hack-* /etc/rc?.d/*push-hack-*").Run() //nolint:errcheck
}

// status of one request with this body, 0: no answer.
func status(method, url, body string) int {
	code, _ := ask(method, url, body, nil)
	return code
}

func ask(method, url, body string, headers map[string]string) (int, []byte) {
	req, err := http.NewRequest(method, url, strings.NewReader(body))
	must(err)
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	c := http.Client{Timeout: 40 * time.Second}
	resp, err := c.Do(req)
	if err != nil {
		return 0, []byte(err.Error())
	}
	defer resp.Body.Close()
	var all bytes.Buffer
	all.ReadFrom(resp.Body) //nolint:errcheck
	return resp.StatusCode, all.Bytes()
}

// beHack: what the hack "demo" does, all with core.
func beHack(config string) {
	cfg, err := hackcfg.Load(config, 0)
	must(err)
	log.Printf("%s %s on port %d", cfg.ID, cfg.Version, cfg.Port)
	go func() {
		must(http.ListenAndServe(fmt.Sprintf(":%d", cfg.Port), http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			fmt.Fprintf(w, "%s %s", cfg.ID, r.URL.Path)
		})))
	}()
	pm := pmclient.New(base)
	pm.App = cfg.ID
	log.Print(pm.RunSurface(context.Background(), []int{85, 86}, pmclient.SurfaceHandler{
		OnFocus: func() { log.Print("focus: ", pm.PushFrame(picture(9))) },
		OnBlur:  func() { log.Print("blur") },
	}))
}
