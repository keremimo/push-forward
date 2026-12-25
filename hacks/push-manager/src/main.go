package main

import (
	"archive/zip"
	"embed"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"mime/multipart"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/httpx"

	"push-manager/brand"
	"push-manager/plugins"
	"push-manager/rustpart"
	"push-manager/update"
	"push-manager/vst3scan"
)

//go:embed ui/index.html ui/app.css ui/app.js ui/novnc
var embeddedUI embed.FS

// HackConfig mirrors hack.json structure
type HackConfig struct {
	ID           string   `json:"id"`
	Name         string   `json:"name"`
	Version      string   `json:"version"`
	Port         int      `json:"port"`
	AllowedRoots []string `json:"allowed_roots"`
	Settings     struct {
		MaxUploadSizeMB int  `json:"max_upload_size_mb"`
		ShowHidden      bool `json:"show_hidden_files"`
		ReadOnly        bool `json:"read_only"`
	} `json:"settings"`
}

var (
	config  HackConfig
	fileOps *FileOps
)

func loadConfig(path string) error {
	f, err := os.Open(path)
	if err != nil {
		return fmt.Errorf("open config: %w", err)
	}
	defer f.Close()
	if err := json.NewDecoder(f).Decode(&config); err != nil {
		return fmt.Errorf("parse config: %w", err)
	}

	// Defaults
	if config.Port == 0 {
		config.Port = 7701
	}
	if config.Settings.MaxUploadSizeMB == 0 {
		config.Settings.MaxUploadSizeMB = 512
	}

	// Resolve ~ in roots
	for i, root := range config.AllowedRoots {
		if strings.HasPrefix(root, "~/") {
			home, _ := os.UserHomeDir()
			config.AllowedRoots[i] = filepath.Join(home, root[2:])
		}
		config.AllowedRoots[i] = filepath.Clean(config.AllowedRoots[i])
	}

	return nil
}

// ── Middleware ─────────────────────────────────────────────────────────────

func withLogging(next http.Handler) http.Handler { return httpx.WithLogging(next) }

func withCORS(next http.Handler) http.Handler {
	return httpx.WithCORS("GET, POST, DELETE, OPTIONS", next)
}

// ── Handlers ───────────────────────────────────────────────────────────────

// GET / — serve embedded UI (index.html + app.css + app.js).
func handleUI(w http.ResponseWriter, r *http.Request) {
	var file, ctype string
	switch r.URL.Path {
	case "/":
		file, ctype = "ui/index.html", "text/html; charset=utf-8"
	case "/app.css":
		file, ctype = "ui/app.css", "text/css; charset=utf-8"
	case "/app.js":
		file, ctype = "ui/app.js", "application/javascript; charset=utf-8"
	default:
		http.NotFound(w, r)
		return
	}
	data, err := embeddedUI.ReadFile(file)
	if err != nil {
		http.Error(w, "UI not found", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", ctype)
	w.Header().Set("Cache-Control", "no-store")
	w.Write(data)
}

// GET /api/roots — list allowed root directories.
// /run/media is expanded: each mounted subdirectory becomes its own root entry.
func handleRoots(w http.ResponseWriter, r *http.Request) {
	type RootEntry struct {
		Path      string `json:"path"`
		Name      string `json:"name"`
		Exists    bool   `json:"exists"`
		Removable bool   `json:"removable,omitempty"`
	}

	roots := make([]RootEntry, 0, len(config.AllowedRoots)+1)
	for _, root := range config.AllowedRoots {
		if root == "/run/media" {
			// Expand to individual mounted drives only.
			// Use device ID comparison: if subdir's Dev == parent's Dev,
			// it's a leftover empty dir on the same tmpfs (not a real mount).
			var parentStat syscall.Stat_t
			if err := syscall.Stat("/run/media", &parentStat); err != nil {
				continue
			}
			entries, err := os.ReadDir("/run/media")
			if err != nil {
				continue
			}
			for _, e := range entries {
				if !e.IsDir() || strings.HasPrefix(e.Name(), "swap") {
					continue
				}
				p := filepath.Join("/run/media", e.Name())
				var childStat syscall.Stat_t
				if err := syscall.Stat(p, &childStat); err != nil {
					continue
				}
				// Only include if it's a different filesystem (actually mounted)
				if childStat.Dev == parentStat.Dev {
					continue
				}
				roots = append(roots, RootEntry{
					Path:      p,
					Name:      e.Name(),
					Exists:    true,
					Removable: true,
				})
			}
			continue
		}
		_, err := os.Stat(root)
		roots = append(roots, RootEntry{
			Path:   root,
			Name:   filepath.Base(root),
			Exists: err == nil,
		})
	}

	// Advanced mode: all of /data, read-only.
	if r.URL.Query().Get("advanced") == "1" {
		roots = append(roots, RootEntry{Path: advancedRoot, Name: "data (read-only)", Exists: true})
	}

	jsonResponse(w, roots)
}

// GET /api/list?path=<dir> — list directory contents
func handleList(w http.ResponseWriter, r *http.Request) {
	path := r.URL.Query().Get("path")
	if path == "" {
		// Default to first allowed root
		if len(config.AllowedRoots) > 0 {
			path = config.AllowedRoots[0]
		} else {
			http.Error(w, "no allowed roots configured", http.StatusBadRequest)
			return
		}
	}

	entries, err := fileOps.List(path, r.URL.Query().Get("advanced") == "1")
	if err != nil {
		httpError(w, err)
		return
	}

	jsonResponse(w, entries)
}

// GET /api/download?path=<file> — download a file
// GET /api/download?path=<dir>  — download a directory as .zip
func handleDownload(w http.ResponseWriter, r *http.Request) {
	path := r.URL.Query().Get("path")
	if path == "" {
		http.Error(w, "path required", http.StatusBadRequest)
		return
	}

	advanced := r.URL.Query().Get("advanced") == "1"
	safe, err := fileOps.ReadPath(path, advanced)
	if err != nil {
		http.Error(w, err.Error(), http.StatusForbidden)
		return
	}

	p, err := fileOps.look(path, true, advanced)
	if errors.Is(err, errLinkOut) {
		httpError(w, err)
		return
	}
	if err != nil {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}
	defer func() { p.Close() }()
	info, err := p.Stat(p.rel)
	if err != nil {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}

	if info.IsDir() {
		// Advanced mode: no zip of system folders (huge, /proc, /sys).
		if !fileOps.InRoots(safe) {
			http.Error(w, "folder download not allowed outside the allowed roots", http.StatusForbidden)
			return
		}
		if advanced { // a link can lead from a root to the rest of /data
			in, err := fileOps.look(path, true, false)
			if err != nil {
				httpError(w, err)
				return
			}
			p.Close()
			p = in
		}
		// Stream directory as zip
		name := filepath.Base(safe) + ".zip"
		w.Header().Set("Content-Type", "application/zip")
		w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s"`, name))

		zw := zip.NewWriter(w)
		err = p.walk(p.rel, func(at string, fi os.FileInfo) error {
			if fi.IsDir() {
				return nil
			}
			src, err := fileOps.openIn(p, at, fi)
			if err != nil && (fi.Mode()&os.ModeSymlink != 0 || errors.Is(err, errNotPlain)) {
				log.Printf("zip of %s: left out %s: %v", safe, at, err)
				return nil
			}
			if err != nil {
				return err
			}
			defer src.Close()
			rel, err := filepath.Rel(p.rel, at)
			if err != nil {
				return err
			}
			f, err := zw.Create(rel)
			if err != nil {
				return err
			}
			_, err = io.Copy(f, src)
			return err
		})
		if err != nil {
			log.Printf("zip error for %s: %v", safe, err)
		}
		zw.Close()
		return
	}

	file, err := p.openPlain(p.rel)
	if err != nil {
		httpError(w, err)
		return
	}
	defer file.Close()
	w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s"`, filepath.Base(safe)))
	http.ServeContent(w, r, filepath.Base(safe), info.ModTime(), file)
}

// filesStall: an upload may take as long as it needs, but ends after this time
// without data. var: tests.
var filesStall = time.Minute

// movingBody moves the server's limit of 30 s for the whole request along while
// data comes in.
type movingBody struct {
	io.ReadCloser
	rc    *http.ResponseController
	moved time.Time
}

func (b *movingBody) Read(p []byte) (int, error) {
	if now := time.Now(); now.Sub(b.moved) > filesStall/20 {
		b.moved = now
		_ = b.rc.SetReadDeadline(now.Add(filesStall))
	}
	return b.ReadCloser.Read(p)
}

// giveTime comes before the answer of long work: the server's limit of 5 minutes
// counts from the start of the request, and a slow drive can need more.
func giveTime(w http.ResponseWriter) {
	_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(filesStall))
}

// POST /api/upload?path=<dir> — upload file(s) into directory.
// Each file may include a "relativePath" form field to preserve folder structure
// (sent by the browser when using webkitdirectory or DataTransferItem traversal).
func handleUpload(w http.ResponseWriter, r *http.Request) {
	if config.Settings.ReadOnly {
		http.Error(w, "read-only mode", http.StatusForbidden)
		return
	}

	dir := r.URL.Query().Get("path")
	if dir == "" {
		http.Error(w, "path required", http.StatusBadRequest)
		return
	}

	maxBytes := int64(config.Settings.MaxUploadSizeMB) << 20
	r.Body = http.MaxBytesReader(w, &movingBody{ReadCloser: r.Body, rc: http.NewResponseController(w)}, maxBytes)

	if err := r.ParseMultipartForm(32 << 20); err != nil {
		giveTime(w)
		http.Error(w, fmt.Sprintf("parse form: %v", err), http.StatusBadRequest)
		return
	}

	// "relativePath" field carries the folder-relative path when uploading directories
	relPath := ""
	if vals, ok := r.MultipartForm.Value["relativePath"]; ok && len(vals) > 0 {
		relPath = filepath.Clean(vals[0])
	}
	var files []*multipart.FileHeader
	for _, some := range r.MultipartForm.File {
		files = append(files, some...)
	}
	uploaded, err := fileOps.Upload(dir, files, relPath)
	giveTime(w)
	if errors.Is(err, errLinkOut) {
		httpError(w, err)
		return
	}
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	jsonResponse(w, map[string]interface{}{
		"uploaded": uploaded,
		"count":    len(uploaded),
	})
}

// DELETE /api/delete?path=<file>&recursive=true — delete file, empty dir, or full tree
func handleDelete(w http.ResponseWriter, r *http.Request) {
	if config.Settings.ReadOnly {
		http.Error(w, "read-only mode", http.StatusForbidden)
		return
	}

	path := r.URL.Query().Get("path")
	if path == "" {
		http.Error(w, "path required", http.StatusBadRequest)
		return
	}

	var err error
	if r.URL.Query().Get("recursive") == "true" {
		err = fileOps.DeleteAll(path)
	} else {
		err = fileOps.Delete(path)
	}
	giveTime(w)
	if err != nil {
		httpError(w, err)
		return
	}

	jsonResponse(w, map[string]string{"deleted": path})
}

// POST /api/copy — copy a file or directory tree
// JSON body: {"src": "/abs/src", "dst": "/abs/dst"}
func handleCopy(w http.ResponseWriter, r *http.Request) {
	if config.Settings.ReadOnly {
		http.Error(w, "read-only mode", http.StatusForbidden)
		return
	}
	var body struct {
		Src string `json:"src"`
		Dst string `json:"dst"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}
	if body.Src == "" || body.Dst == "" {
		http.Error(w, "src and dst required", http.StatusBadRequest)
		return
	}
	err := fileOps.Copy(body.Src, body.Dst)
	giveTime(w)
	if err != nil {
		httpError(w, err)
		return
	}
	jsonResponse(w, map[string]string{"copied": body.Dst})
}

// POST /api/unmount?path=<mount> — unmount a removable drive under /run/media
func handleUnmount(w http.ResponseWriter, r *http.Request) {
	path := filepath.Clean(r.URL.Query().Get("path"))
	if path == "" {
		http.Error(w, "path required", http.StatusBadRequest)
		return
	}
	// Only allow unmounting paths directly under /run/media
	if filepath.Dir(path) != "/run/media" {
		http.Error(w, "only /run/media/* paths allowed", http.StatusForbidden)
		return
	}
	if err := syscall.Unmount(path, 0); err != nil {
		http.Error(w, fmt.Sprintf("unmount failed: %v", err), http.StatusInternalServerError)
		return
	}
	// Clean up mount.sh's lock file so udev will auto-mount on next plug-in.
	// mount.sh writes /tmp/.automount-<basename> and skips mounting if it exists.
	name := filepath.Base(path)
	os.Remove("/tmp/.automount-" + name)
	jsonResponse(w, map[string]string{"unmounted": path})
}

// POST /api/rename — rename or move a file or directory
// JSON body: {"old": "/path/to/old", "new": "/path/to/new"}
func handleRename(w http.ResponseWriter, r *http.Request) {
	if config.Settings.ReadOnly {
		http.Error(w, "read-only mode", http.StatusForbidden)
		return
	}
	var body struct {
		Old string `json:"old"`
		New string `json:"new"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		http.Error(w, "invalid request body", http.StatusBadRequest)
		return
	}
	if body.Old == "" || body.New == "" {
		http.Error(w, "old and new required", http.StatusBadRequest)
		return
	}
	err := fileOps.Rename(body.Old, body.New)
	giveTime(w)
	if err != nil {
		httpError(w, err)
		return
	}
	jsonResponse(w, map[string]string{"renamed": body.New})
}

// GET /api/assets/<path> — serve Push's read-only image assets
// Proxies files from /opt/push3/products/push3/assets/Images/ with a 24h cache header.
const pushAssetsDir = "/opt/push3/products/push3/assets/Images"

func handleAssets(w http.ResponseWriter, r *http.Request) {
	rel := strings.TrimPrefix(r.URL.Path, "/api/assets/")
	rel = filepath.Clean(rel)
	if rel == "." || strings.HasPrefix(rel, "..") || filepath.IsAbs(rel) {
		http.NotFound(w, r)
		return
	}
	full := filepath.Join(pushAssetsDir, rel)
	// Re-validate: full path must still be under pushAssetsDir
	if !strings.HasPrefix(full, pushAssetsDir+"/") && full != pushAssetsDir {
		http.Error(w, "forbidden", http.StatusForbidden)
		return
	}
	w.Header().Set("Cache-Control", "public, max-age=86400")
	http.ServeFile(w, r, full)
}

// GET /api/stats — system statistics
func handleStats(w http.ResponseWriter, r *http.Request) {
	diskPath := "/"
	if len(config.AllowedRoots) > 0 {
		diskPath = config.AllowedRoots[0]
	}
	jsonResponse(w, collectStats(diskPath))
}

// GET /api/status — health check + config summary
func handleStatus(w http.ResponseWriter, r *http.Request) {
	jsonResponse(w, map[string]interface{}{
		"status":        "ok",
		"name":          config.Name,
		"version":       config.Version,
		"hack_version":  buildVersion,
		"port":          config.Port,
		"read_only":     config.Settings.ReadOnly,
		"allowed_roots": config.AllowedRoots,
		"parts":         parts.State(),
	})
}

// ── Helpers ────────────────────────────────────────────────────────────────

func jsonResponse(w http.ResponseWriter, v interface{}) { httpx.JSON(w, v) }

func httpError(w http.ResponseWriter, err error) {
	if errors.Is(err, errMounted) {
		http.Error(w, err.Error(), http.StatusConflict)
		return
	}
	if errors.Is(err, errLinkOut) || errors.Is(err, errNotPlain) {
		http.Error(w, err.Error(), http.StatusForbidden)
		return
	}
	httpx.Error(w, err)
}

// ── Main ───────────────────────────────────────────────────────────────────

// buildVersion is the repo release this binary was built from. The Makefile
// sets it from the VERSION file; "dev" means a plain `go build`.
var buildVersion = "dev"

// parts: the Rust part. nil (tests): Go answers all.
var parts *rustpart.Part

// partRoutes go to the Rust part, by slice. Go's own code answers while it is
// not there, but not for a slice with one owner. /api/assets/ stays: too many small files.
var partRoutes = []struct {
	slice, path string
	own         http.HandlerFunc
}{
	{"files", "/api/roots", handleRoots},
	{"files", "/api/list", handleList},
	{"files", "/api/download", handleDownload}, // files, and folders as zip
	{"files", "/api/upload", handleUpload},
	{"files", "/api/delete", handleDelete},
	{"files", "/api/rename", handleRename},
	{"files", "/api/copy", handleCopy},
	{"files", "/api/unmount", handleUnmount},
	{"files", "/api/stats", handleStats},
	{"files", "/api/input/usbhid", handleUsbHid},
	{"files", "/api/input/usbhid/status", handleUsbHidStatus},
	{"picture", "/api/display/screenshot", handleDisplayScreenshot},
	{"picture", "/api/display/mirror", handleDisplayMirror},
	{"picture", "/api/display/mirror/frame", handleDisplayMirrorFrame},
	// one owner: ours only when the Rust part never answers them (turns.go)
	{"plugins", "/api/vst3", ours(handleVst3)},
	{"plugins", "/api/pluginracks", ours(handlePluginracks)},
	{"plugins", "/api/pluginracks/rebuild", ours(handlePluginracksRebuild)},
	{"plugins", "/api/plugins", ours(handlePlugins)},
	{"plugins", "/api/plugins/install", ours(handlePluginsInstall)},
	{"plugins", "/api/plugins/add", ours(handlePluginsAdd)},
	{"plugins", "/api/plugins/cancel", ours(handlePluginsCancel)},
	{"plugins", "/api/plugins/remove", ours(handlePluginsRemove)},
	{"plugins", "/api/plugins/pack/remove", ours(handlePluginsPackRemove)},
	{"plugins", "/api/plugins/restart", ours(handlePluginsRestart)},
	{"plugins", "/api/plugins/windows", noWindows},
	{"plugins", "/api/plugins/link", noWindow},
	{"plugins", "/api/plugins/window", noWindow},
	{"plugins", "/api/plugins/window/pin", noWindow},
	{"plugins", "/api/plugins/window/cancel", noWindow},
	{"plugins", "/api/plugins/window/open", noWindow},
	{"plugins", "/api/plugins/window/forget", noWindow},
	{"plugins", "/api/plugins/window/again", noWindow},
	{"plugins", "/api/plugins/window/size", noWindow},
	{"plugins", "/api/plugins/window/token", noWindow},
	{"plugins", "/api/plugins/window/send", noWindow},
	{"plugins", "/api/plugins/window/done", noWindow},
	{"plugins", "/api/plugins/window/presets", noWindow},
	{"plugins", "/api/plugins/window/preset", noWindow},
	{"plugins", "/api/plugins/window/close", noWindow},
	{"plugins", "/api/live/plugin-folders", ours(handleLivePluginFolders)},
	{"plugins", "/api/live/plugin-folders/add", ours(handleLivePluginFoldersAdd)},
	{"plugins", "/api/live/plugin-folders/remove", ours(handleLivePluginFoldersRemove)},
	// one owner too (inside.go)
	{"screen", "/api/hacks/installed", handleHacksInstalled},
	{"screen", "/api/ui/tabs", handleUITabs},
	{"screen", "/api/surface", handleSurface},
	{"screen", "/api/surface/session", handleSurfaceSession},
	{"screen", "/api/surface/status", handleSurfaceStatus},
	{"screen", "/api/surface/input", handleSurfaceInput},
	{"screen", "/api/surface/leave", handleSurfaceLeave},
	{"screen", "/api/surface/open", handleSurfaceOpen},
	{"screen", "/api/surface/star", handleSurfaceStar},
	{"screen", "/api/display/status", handleDisplayStatus},
	{"screen", "/api/display/mode", handleDisplayMode},
	{"screen", "/api/display/image", handleDisplayImage},
	{"screen", "/api/display/direct", handleDisplayDirect},
	{"screen", "/api/display/frame", handleDisplayFrame},
	{"screen", "/api/midi/events", handleMidiEvents},
	{"screen", "/api/midi/stream", handleMidiStream},
	{"screen", "/api/midi/filter", handleMidiFilter},
	{"screen", "/api/midi/filter/status", handleMidiFilterStatus},
	{"screen", "/api/midi/ports", handleMidiPorts},
	{"screen", "/api/midi/subscribe", handleMidiSubscribe},
	{"screen", "/api/midi/chords", handleMidiChords},
	{"screen", "/api/midi/led", handleMidiLed},
	{"screen", "/api/midi/led/states", handleMidiLedStates},
	{"screen", "/api/midi/led/config", handleMidiLedConfig},
	{"screen", "/api/midi/forward", handleMidiForward},
	{"screen", "/api/midi/palette", handleMidiPalette},
	{"screen", "/api/midi/mapping", handleMidiMapping},
	{"screen", "/api/midi/mapping/config", handleMidiMappingConfig},
	{"updates", "/api/update/status", handleUpdate},
	{"updates", "/api/update/check", handleUpdate},
	{"updates", "/api/update/dismiss", handleUpdate},
	{"updates", "/api/update/settings", handleUpdate},
	{"updates", "/api/update/apply", handleUpdate},
	{"updates", "/api/update/ack", handleUpdate},
	{"updates", "/api/safestart", handleSafeStart},
	{"updates", "/api/safestart/prepare", handleSafeStartPrepare},
	{"updates", "/api/safestart/on", handleSafeStartOn},
	{"presets", "/api/presets", handlePresets},
	{"presets", "/api/presets/refresh", handlePresetsRefresh},
	{"presets", "/api/presets/facets", handlePresetFacets},
	{"presets", "/api/presets/meta", handlePresetMeta},
	{"live", "/api/live/load", handleLiveLoad},
	{"live", "/api/live/plugins", handleLivePlugins},
	{"live", "/api/live/plugin-tree", handleLivePluginTree},
	{"live", "/api/live/tempo", handleLiveTempo},
	{"live", "/api/live/scale", handleLiveScale},
	{"live", "/api/live/listen", handleLiveListen},
	{"live", "/api/live/script", handleLiveScriptStatus},
	{"live", "/api/live/script/remove-old", handleLiveScriptRemoveOld},
	{"live", "/api/live/playing", handleLivePlaying},
	{"live", "/api/live/play", handleLivePlay},
	{"live", "/api/live/stop", handleLiveStop},
}

// startParts: before startDevices, which can end the quiet start.
func startParts(configPath string) {
	dir, err := filepath.Abs(filepath.Dir(configPath))
	if err != nil {
		log.Printf("parts: %v", err)
		for _, slice := range []string{"plugins", "presets", "screen", "updates"} {
			go takeOver(slice, configPath)
		}
		return
	}
	pluginsState.Lock()
	turn.left = true // we may have died in a restart, and its guard is at work
	pluginsState.Unlock()
	parts = rustpart.Start(rustpart.Config{
		GoParts:  filepath.Join(dir, "go-parts"),
		Hello:    partHello(dir),
		Turn:     turn.take,
		TurnOver: turn.over,
		Newest: func(names []string) {
			if err := safeStart.SetNewest(names); err != nil {
				log.Printf("safestart: newest plugins: %v", err)
			}
		},
		Show:     showPIN,
		Fetch:    plugins.Get,
		Free:     freeScreen,
		Inside:   inside,
		TakeOver: func(slice string) { takeOver(slice, configPath) },
		Update:   func(u rustpart.Update) { partUpdate.Store(&u) },
		Battery: func() (int, string, bool) {
			b, err := batteryInfo()
			if err != nil {
				return 0, "", false
			}
			return b.Percent, b.Status, true
		},
		Logf: log.Printf,
	})
}

func partHello(dir string) rustpart.Hello {
	return rustpart.Hello{
		Version:     buildVersion,
		Name:        config.Name,
		ConfigDir:   dir,
		Roots:       config.AllowedRoots,
		ShowHidden:  config.Settings.ShowHidden,
		ReadOnly:    config.Settings.ReadOnly,
		MaxUploadMB: max(config.Settings.MaxUploadSizeMB, 0),
		Quiet:       quietStart.Load(),
		Files:       advancedRoot,
		Media:       mediaRoot,
		Plugins:     pluginsPaths(),
		Recipes:     plugins.Recipes(),
		Environment: os.Environ(),
		BridgeURL:   brand.BridgeURL,
		Updates:     updateSettings(dir),
		Presets:     &rustpart.Presets{Index: presetIndexPath, Meta: presetMetaPath, Music: abletonRoot},
		Script:      remoteScriptsRoot,
	}
}

// registerRoutes: all of them. mux is an interface for the test
// that asks every route.
func registerRoutes(mux interface {
	HandleFunc(string, func(http.ResponseWriter, *http.Request))
}) {
	for _, r := range partRoutes {
		h := parts.Route(r.slice, r.own)
		switch {
		case r.path == "/api/plugins/window/pin":
			h = needsScreen(h)
		case r.slice == "picture":
			h = hidesPIN(h)
		}
		mux.HandleFunc(r.path, h)
	}
	mux.HandleFunc("/api/plugins/window/ws", parts.Socket)
	mux.HandleFunc("/novnc/", handleNoVNC)
	mux.HandleFunc("/", handleUI)
	mux.HandleFunc("/api/status", handleStatus)
}

func main() {
	configPath := flag.String("config", "hack.json", "path to hack.json config file")
	portOverride := flag.Int("port", 0, "override port from config")
	showVersion := flag.Bool("version", false, "print the "+brand.Name+" release this binary is from and exit")
	showProduct := flag.Bool("product", false, "print the name of the product and exit")
	showKeys := flag.Bool("release-keys", false, "print the numbers of the keys that updates must be signed with, one per line, and exit")
	finish := flag.Bool("finish-update", false, "internal: restart services after an update and check them")
	liveGuard := flag.Bool(vst3scan.GuardFlag, false, "internal: start Live again if Push Manager dies while it has Live stopped")
	finishRust := flag.Bool("finish-in-rust", false, "internal: with -finish-update, the part in Rust does it")
	finishDir := flag.String("update-dir", "", "internal: the update directory, with -finish-update")
	flag.Parse()
	if *showVersion {
		fmt.Println(buildVersion)
		return
	}
	if *showProduct { // the original project's program ends with 2: unknown flag
		fmt.Println(brand.Name)
		return
	}
	if *showKeys {
		keys, err := update.BuiltInKeys(buildVersion)
		if err != nil {
			log.Fatal(err)
		}
		for _, k := range keys {
			fmt.Println(update.KeyNumber(k))
		}
		return
	}
	if *liveGuard { // a second process, beside us (vst3scan/guard.go)
		os.Exit(vst3.Guard(os.Stdin, os.Stdout))
	}
	if *finish {
		os.Exit(finishUpdate(*finishDir, *finishRust))
	}

	// Load config
	if err := loadConfig(*configPath); err != nil {
		log.Fatalf("load config: %v", err)
	}

	if *portOverride != 0 {
		config.Port = *portOverride
	}

	// Init file operations with allowed roots
	fileOps = NewFileOps(config.AllowedRoots, config.Settings.ShowHidden)

	updateDir = updateDirFor(*configPath) // last_result.json, for the screen
	if dir, err := filepath.Abs(filepath.Dir(*configPath)); err == nil {
		presetIndexPath, presetMetaPath = filepath.Join(dir, "presets.json"), filepath.Join(dir, "preset_meta.json")
	}

	// Not the screen and MIDI when a system update comes next (safestart_http.go)
	watchShm()
	chooseStart()
	startParts(*configPath) // in the background

	// Set MIDI config persistence path (same directory as hack.json)
	midiConfigPath = filepath.Join(filepath.Dir(*configPath), "midi.json")
	loadMidiPersist()

	// Register MIDI chord bindings (in-memory; no device access)
	initMidiChords()

	// Shadow UI tab order + web/shadow visibility switches (see ui_tabs.go)
	uiTabsPath = filepath.Join(filepath.Dir(*configPath), "ui_tabs.json")
	loadUITabs()

	startDevices() // screen, if it is ours (inside.go), and /dev/snd after the early boot window

	// Routes
	mux := http.NewServeMux()
	registerRoutes(mux)
	inside.set(insideRoutes(mux))

	go endWell()

	handler := webHandler(mux) // origin.go: no changes from other web sites

	addr := fmt.Sprintf(":%d", config.Port)
	log.Printf("Push Manager %s (%s %s) starting on %s", config.Version, brand.Name, buildVersion, addr)
	log.Printf("Allowed roots: %s", strings.Join(config.AllowedRoots, ", "))

	srv := httpx.NewServer(addr, handler) // WriteTimeout is long (5min) for large downloads

	if err := srv.ListenAndServe(); err != nil {
		log.Fatalf("server error: %v", err)
	}
}

// endWell: SIGTERM ends us as before, but no PIN stays on the screen.
func endWell() {
	term := make(chan os.Signal, 1)
	signal.Notify(term, syscall.SIGTERM)
	<-term
	giveScreenBack()
	signal.Reset(syscall.SIGTERM)
	syscall.Kill(os.Getpid(), syscall.SIGTERM) //nolint:errcheck
}
