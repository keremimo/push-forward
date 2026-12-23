// push-catalog daemon — the web face of Push Hack Catalog.
//
// It does almost nothing itself: serves one page and shells out to the embedded
// push-catalog.sh for every action, so the install logic has exactly one home.
// Runs as root under init.d (installing hacks needs it); when root, the script's
// as_root calls are no-ops.
package main

import (
	_ "embed"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"log"
	"net/http"
	"os"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
)

//go:embed push-catalog.sh
var storeScript string

//go:embed index.html
var indexHTML []byte

// Hack ids flow from HTTP straight into a shell argument — validate hard.
var idRe = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,63}$`)

// progressFile: same default as PROGRESS_FILE in push-catalog.sh.
const progressFile = "/tmp/push-catalog-progress"

type config struct {
	Port     int `json:"port"`
	Settings struct {
		Registry string `json:"registry"`
	} `json:"settings"`
}

// runStore runs a command of the script. One that changes something takes the
// lock first: errBusy when another one holds it for longer than lockWait.
func runStore(registry string, args ...string) (string, error) {
	if changes[args[0]] {
		unlock, err := lockStore(lockWait)
		if err != nil {
			return "", err
		}
		defer unlock()
	}
	return runScript(registry, args...)
}

// runScript pipes the embedded script into bash: `bash -s -- <args>`.
func runScript(registry string, args ...string) (string, error) {
	cmd := exec.Command("bash", append([]string{"-s", "--"}, args...)...)
	cmd.Stdin = strings.NewReader(storeScript)
	cmd.Env = append(os.Environ(), "PUSH_CATALOG_VERSION="+buildVersion) // for the User-Agent
	if registry != "" {
		cmd.Env = append(cmd.Env, "PUSH_CATALOG_REGISTRY="+registry)
	}
	out, err := cmd.CombinedOutput()
	return string(out), err
}

// buildVersion is the repo release this binary was built from. The Makefile
// sets it from the VERSION file; "dev" means a plain `go build`.
var buildVersion = "dev"

// brandName is the product's name. The Makefile sets it from brand.env.
var brandName = "dev"

// pickVerb: which one-shot command the flags ask for, "" for none. Two at once
// is refused: they undo each other.
func pickVerb(repair, suspend, resume bool) (string, error) {
	var verbs []string
	if repair {
		verbs = append(verbs, "repair")
	}
	if suspend {
		verbs = append(verbs, "suspend")
	}
	if resume {
		verbs = append(verbs, "resume")
	}
	switch len(verbs) {
	case 0:
		return "", nil
	case 1:
		return verbs[0], nil
	}
	return "", fmt.Errorf("use only one of -repair, -suspend, -resume (got %s)", strings.Join(verbs, ", "))
}

// actionHandler: install/remove/disable/enable. POST, id validated, output
// returned for the log pane. 409 when another action runs.
func actionHandler(registry, verb string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost {
			http.Error(w, "POST only", http.StatusMethodNotAllowed)
			return
		}
		id := r.URL.Query().Get("id")
		if !idRe.MatchString(id) {
			http.Error(w, "invalid id", http.StatusBadRequest)
			return
		}
		out, err := runStore(registry, verb, id)
		if errors.Is(err, errBusy) {
			http.Error(w, err.Error(), http.StatusConflict)
			return
		}
		if err != nil {
			log.Printf("%s %s: %v", verb, id, err)
			if out == "" { // no lock, no bash: the error is all there is to show
				out = err.Error()
			}
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(map[string]any{"ok": err == nil, "output": out})
	}
}

func main() {
	cfgPath := flag.String("config", "hack.json", "path to hack.json")
	addr := flag.String("addr", "", "override listen address (default :<port from config>)")
	showVersion := flag.Bool("version", false, "print the "+brandName+" release this binary is from and exit")
	repair := flag.Bool("repair", false, "after a system update: bring back the hacks' services and exit (run as root)")
	suspend := flag.Bool("suspend", false, "before a system update: turn off the hacks, keep the list, and exit (run as root)")
	resume := flag.Bool("resume", false, "turn the listed hacks on again and exit (run as root)")
	flag.Parse()
	if *showVersion {
		fmt.Println(buildVersion)
		return
	}
	verb, err := pickVerb(*repair, *suspend, *resume)
	if err != nil {
		log.Fatal(err)
	}
	if verb != "" {
		os.Exit(runOnce(verb, os.Stdout, os.Stderr))
	}

	cfg := config{Port: 7702}
	if b, err := os.ReadFile(*cfgPath); err != nil {
		log.Printf("no config at %s, using defaults", *cfgPath)
	} else if len(strings.TrimSpace(string(b))) == 0 {
		log.Printf("empty config %s, using defaults", *cfgPath)
	} else if err := json.Unmarshal(b, &cfg); err != nil {
		log.Fatalf("bad %s: %v", *cfgPath, err)
	}
	registry := cfg.Settings.Registry

	remember(registry, log.Printf)

	listen := *addr
	if listen == "" {
		listen = ":" + strconv.Itoa(cfg.Port)
	}
	log.Printf("push-catalog listening on %s (registry: %s)", listen, registry)
	log.Fatal(http.ListenAndServe(listen, webHandler(registry)))
}

// webHandler: all routes, behind the gate of origin.go.
func webHandler(registry string) http.Handler {
	writeJSON := func(w http.ResponseWriter, v any) {
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(v)
	}

	mux := http.NewServeMux()

	mux.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/" {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Write(indexHTML)
	})

	// catalog: proxy the script's JSON straight through.
	mux.HandleFunc("/api/catalog", func(w http.ResponseWriter, r *http.Request) {
		out, err := runStore(registry, "catalog")
		if err != nil {
			http.Error(w, out, http.StatusBadGateway)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.Write([]byte(out))
	})

	// installed: "<id>\t<true|false>" per line -> [{id, enabled}].
	mux.HandleFunc("/api/installed", func(w http.ResponseWriter, r *http.Request) {
		out, _ := runStore(registry, "installed")
		type installedHack struct {
			ID      string `json:"id"`
			Enabled bool   `json:"enabled"`
		}
		hacks := []installedHack{}
		for _, line := range strings.Split(strings.TrimSpace(out), "\n") {
			if line = strings.TrimSpace(line); line == "" {
				continue
			}
			parts := strings.SplitN(line, "\t", 2)
			h := installedHack{ID: parts[0], Enabled: true}
			if len(parts) == 2 {
				h.Enabled = parts[1] == "true"
			}
			hacks = append(hacks, h)
		}
		writeJSON(w, hacks)
	})

	// progress of the running download: fetch() in push-catalog.sh writes
	// "<done> <total>" bytes. push-manager polls it for its progress bar.
	mux.HandleFunc("/api/progress", func(w http.ResponseWriter, r *http.Request) {
		var p struct {
			Done  int64 `json:"done"`
			Total int64 `json:"total"`
		}
		if b, err := os.ReadFile(progressFile); err == nil {
			fmt.Sscan(string(b), &p.Done, &p.Total) //nolint:errcheck // unreadable = 0 0
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(p) //nolint:errcheck
	})
	mux.HandleFunc("/api/install", actionHandler(registry, "install"))
	mux.HandleFunc("/api/remove", actionHandler(registry, "remove"))
	mux.HandleFunc("/api/disable", actionHandler(registry, "disable"))
	mux.HandleFunc("/api/enable", actionHandler(registry, "enable"))
	return refuseCrossSite(mux)
}
