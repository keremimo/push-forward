package contract

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	"image/color"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/pmclient"
)

// picture: no two rows and columns alike.
func picture(seed int) *image.NRGBA {
	img := image.NewNRGBA(image.Rect(0, 0, 960, 160))
	for i := range 960 * 160 {
		x, y := i%960, i/960
		img.SetNRGBA(x, y, color.NRGBA{R: uint8(x*3 + seed), G: uint8(y*5 + seed), B: uint8(x/4 ^ y + seed), A: 255})
	}
	return img
}

func file(t testing.TB, name string) []byte {
	t.Helper()
	data, err := os.ReadFile(screen + "/" + name)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

// shown: both halves of the shared file have this picture.
func shown(t testing.TB, img image.Image) bool {
	return bytes.Equal(file(t, "framebuf")[16:], display.ToBGR565(img))
}

func mode(t testing.TB) byte { return file(t, "framebuf")[8] }

// filter: Live has no buttons, and the CCs that it still gets.
func filter(t testing.TB) (on bool, pass []int) {
	low := file(t, "midiflt")
	high, _ := os.ReadFile(screen + "/midipass") // not with old releases
	for cc := range 128 {
		switch {
		case cc < 88 && low[5+cc/8]>>(cc%8)&1 == 1, cc >= 88 && len(high) == 16 && high[5+(cc-88)/8]>>(cc%8)&1 == 1:
			pass = append(pass, cc)
		}
	}
	return low[4] != 0, pass
}

func ok(t testing.TB, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

// A hack from before Home, for example Keyboard Visualizer: takes the screen by itself.
func TestOldHackTakesTheScreen(t *testing.T) {
	pm := pmclient.New(base)
	st, err := pm.DisplayStatus()
	ok(t, err)
	if !st.Connected || st.Mode != 0 {
		t.Fatalf("status %+v", st)
	}
	ok(t, pm.SetMode(2))
	if st, _ = pm.DisplayStatus(); st.Mode != 2 || mode(t) != 2 {
		t.Fatalf("mode %+v, file %d", st, mode(t))
	}
	ok(t, pm.PushImage(picture(1)))
	if !shown(t, picture(1)) {
		t.Fatal("PushImage: other pixels in framebuf")
	}
	ok(t, pm.PushFrame(picture(2)))
	if !shown(t, picture(2)) {
		t.Fatal("PushFrame: other pixels in framebuf")
	}
	small := image.NewNRGBA(image.Rect(0, 0, 480, 80))
	for i := range small.Pix {
		small.Pix[i] = 0xFF
	}
	ok(t, pm.PushImage(small))
	ok(t, pm.SetMidiFilterPass(true, []int{85, 86}))
	if on, pass := filter(t); !on || !slices.Equal(pass, []int{85, 86}) {
		t.Fatalf("midiflt: %v %v", on, pass)
	}
	f, err := pm.MidiFilterStatus()
	ok(t, err)
	if !f.Enabled || !f.SurfaceOwning || !slices.Equal(f.PassCC, []int{85, 86}) {
		t.Fatalf("filter %+v", f)
	}
	ok(t, pm.SetMidiFilter(true))
	if on, pass := filter(t); !on || pass != nil {
		t.Fatalf("midiflt without a list: %v %v", on, pass)
	}
	ok(t, pm.SetMidiFilter(false))
	if f, err = pm.MidiFilterStatus(); err != nil || f.Enabled || !f.SurfaceOwning || len(f.PassCC) != 0 {
		t.Fatalf("filter %+v %v", f, err)
	}
	ok(t, pm.SetMode(0))
	if on, _ := filter(t); on || mode(t) != 0 {
		t.Fatal("Live has not all back")
	}
}

// Hacks without core: other languages, curl. Same requests, less careful.
func TestRequestsWithoutCore(t *testing.T) {
	frame := make([]byte, display.FrameBytes)
	display.EncodeFrame(picture(3), frame)
	post := func(path, body string, headers map[string]string, want int) {
		t.Helper()
		if code, text := ask(http.MethodPost, base+path, body, headers); code != want {
			t.Errorf("%s %v: %d %s, want %d", path, headers, code, text, want)
		}
	}
	form := map[string]string{"Content-Type": "application/x-www-form-urlencoded"} // curl -d
	post("/api/display/mode", `{"mode":2}`, form, 200)
	post("/api/display/mode", `{"mode": 2, "unknown": [1]}`+"\n", nil, 200)
	post("/api/display/mode", `{"mode":3}`, nil, 400)
	post("/api/display/mode", ``, nil, 400)
	post("/api/display/frame", string(frame), form, 200)
	post("/api/display/frame", "short", nil, 400)
	post("/api/midi/filter", `{"enabled":false}`, form, 200)
	// in pieces, without a length
	resp, err := http.Post(base+"/api/display/frame", "", io.MultiReader(bytes.NewReader(frame)))
	ok(t, err)
	resp.Body.Close()
	if resp.StatusCode != 200 || !shown(t, picture(3)) {
		t.Errorf("frame in pieces: %s", resp.Status)
	}
	// curl waits for "100 Continue" with much data
	post("/api/display/frame", string(frame), map[string]string{"Expect": "100-continue"}, 200)
	// a hack's own page is on another port: may not post, its server may
	page := map[string]string{"Origin": "http://push.local:7711", "Sec-Fetch-Site": "same-site"}
	post("/api/display/mode", `{"mode":0}`, page, 403)
	if mode(t) != 2 {
		t.Error("a page changed the mode")
	}
	if code, _ := ask(http.MethodGet, base+"/api/display/status", "", page); code != 200 {
		t.Errorf("a page may read, but: %d", code)
	}
	post("/api/display/mode", `{"mode":0}`, nil, 200)
	// HTTP/1.0, and the connection ends
	c, err := net.Dial("tcp", "127.0.0.1:7701")
	ok(t, err)
	defer c.Close()
	fmt.Fprint(c, "GET /api/live/tempo HTTP/1.0\r\n\r\n")
	answer, _ := io.ReadAll(c)
	if !bytes.Contains(answer, []byte("200 OK")) || !bytes.Contains(answer, []byte(`"bpm": 97.5`)) {
		t.Errorf("HTTP/1.0: %s", answer)
	}
}

func TestLive(t *testing.T) {
	pm := pmclient.New(base)
	if bpm, err := pm.Tempo(); err != nil || bpm != 97.5 {
		t.Fatalf("tempo %v %v", bpm, err)
	}
	s, err := pm.LiveScale()
	ok(t, err)
	want := pmclient.Scale{Supported: true, Root: 9, Name: "Minor", Intervals: []int{0, 2, 3, 5, 7, 8, 10}, Mode: true}
	if fmt.Sprint(s) != fmt.Sprint(want) {
		t.Fatalf("scale %+v", s)
	}
	l, err := pm.LiveListen(true, "Contract")
	ok(t, err)
	if !l.OK || !l.On || !l.Track || l.Output != "Contract" || l.Source != "Bass" || l.Channel != "Post FX" {
		t.Fatalf("listen %+v", l)
	}
	if l, err = pm.LiveListen(true, "No such port"); err != nil || l.OK || l.Error == "" || len(l.Outputs) == 0 {
		t.Fatalf("listen to nothing: %+v %v", l, err)
	}
	if l, err = pm.LiveListen(false, ""); err != nil || !l.OK || l.On {
		t.Fatalf("listen off: %+v %v", l, err)
	}
	for _, path := range []string{"play", "stop"} {
		if code, text := ask(http.MethodPost, base+"/api/live/"+path, "", nil); code != 200 || !bytes.Contains(text, []byte(`"ok": true`)) {
			t.Errorf("%s: %d %s", path, code, text)
		}
	}
}

// Hacks talk to the script directly too: name, port, socket, first message.
func TestRemoteScript(t *testing.T) {
	for network, address := range map[string]string{"tcp": "127.0.0.1:7704", "unix": "/tmp/push-hack.sock"} {
		c, err := net.DialTimeout(network, address, 3*time.Second)
		ok(t, err)
		defer c.Close()
		c.SetDeadline(time.Now().Add(5 * time.Second)) //nolint:errcheck
		lines := bufio.NewScanner(c)
		var a struct {
			ID    int
			OK    bool
			T     string
			Topic string
			Data  struct {
				Protocol       int
				Script_version string
				Namespaces     []string
				Topics         []string
				Tempo          float64
			}
		}
		next := func(send string) {
			t.Helper()
			fmt.Fprint(c, send)
			if a.ID, a.OK, a.T = 0, false, ""; !lines.Scan() || json.Unmarshal(lines.Bytes(), &a) != nil {
				t.Fatalf("%s: %q %v", network, lines.Text(), lines.Err())
			}
		}
		next(`{"id":7,"cmd":"hello"}` + "\n")
		if d := a.Data; a.ID != 7 || !a.OK || d.Protocol != 1 || d.Script_version == "" {
			t.Fatalf("hello: %s", lines.Text())
		}
		for _, ns := range []string{"arrangement", "browser", "clip", "device", "listen", "notes", "session", "track", "transport"} {
			if !slices.Contains(a.Data.Namespaces, ns) {
				t.Errorf("%s is gone: %v", ns, a.Data.Namespaces)
			}
		}
		next(`{"id":8,"cmd":"subscribe","topics":["transport"]}` + "\n")
		if a.ID != 8 || !a.OK {
			t.Fatalf("subscribe: %s", lines.Text())
		}
		if next(""); a.T != "event" || a.Topic != "transport" || a.Data.Tempo != 97.5 {
			t.Fatalf("event: %s", lines.Text())
		}
	}
}

// app is a session in this process.
type app struct {
	*pmclient.Client
	told chan string
	end  context.CancelFunc
}

func session(t *testing.T, id string, pass ...int) *app {
	a := &app{pmclient.New(base), make(chan string, 9), nil}
	a.App = id
	var ctx context.Context
	ctx, a.end = context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() {
		done <- a.RunSurface(ctx, pass, pmclient.SurfaceHandler{
			OnFocus: func() { a.told <- "focus" },
			OnBlur:  func() { a.told <- "blur" },
		})
	}()
	t.Cleanup(func() {
		a.end()
		if err := <-done; !errors.Is(err, context.Canceled) {
			t.Errorf("RunSurface: %v", err)
		}
	})
	until(t, id+" to be connected", 10*time.Second, func() bool { return running(t, id) })
	return a
}

func (a *app) hears(t *testing.T, want string, limit time.Duration) {
	t.Helper()
	select {
	case got := <-a.told:
		if got != want {
			t.Fatalf("%s heard %s, not %s", a.App, got, want)
		}
	case <-time.After(limit):
		t.Fatalf("%s did not hear %s", a.App, want)
	}
}

type state struct {
	Owner, App string
	Entries    []struct {
		ID      string
		Label   string
		App     bool
		Running bool
		Status  []string
	}
}

func surface(t testing.TB) (s state) {
	t.Helper()
	code, text := ask(http.MethodGet, base+"/api/surface", "", nil)
	if err := json.Unmarshal(text, &s); code != 200 || err != nil {
		return state{} // it starts again
	}
	return s
}

func running(t testing.TB, id string) bool {
	for _, e := range surface(t).Entries {
		if e.ID == id {
			return e.App && e.Running
		}
	}
	return false
}

func byHand(t *testing.T, id string) {
	write(hacks+"/"+id+"/hack.json", fmt.Appendf(nil, `{"id":%q,"name":%q,"port":7790,"binary":"","surface":{"label":%q,"color":"violet"}}`, id, id, strings.ToUpper(id)), 0o644)
	t.Cleanup(func() { os.RemoveAll(hacks + "/" + id) })
}

func TestAppOfHome(t *testing.T) {
	byHand(t, "one")
	byHand(t, "two")
	if !pmclient.New(base).HasSwitcher() {
		t.Fatal("no switcher")
	}
	one, two := session(t, "one", 85, 86, 110), session(t, "two")
	ok(t, one.SurfaceStatus("LINE 1", "LINE 2"))
	for _, e := range surface(t).Entries {
		if e.ID == "one" && (e.Label != "ONE" || !slices.Equal(e.Status, []string{"LINE 1", "LINE 2"})) {
			t.Errorf("card: %+v", e)
		}
	}
	if one.PushFrame(picture(4)) == nil {
		t.Error("an app may draw before it has the surface")
	}
	ok(t, one.SurfaceOpen())
	one.hears(t, "focus", 3*time.Second)
	if on, pass := filter(t); !on || mode(t) != 2 || !slices.Equal(pass, []int{85, 86, 110}) {
		t.Fatalf("one has not the surface: %v %v, mode %d", on, pass, mode(t))
	}
	ok(t, one.PushFrame(picture(5)))
	ok(t, one.PushImage(picture(6)))
	if !shown(t, picture(6)) {
		t.Fatal("other pixels in framebuf")
	}
	// nobody else
	old := pmclient.New(base)
	for name, err := range map[string]error{
		"frame of two": two.PushFrame(picture(7)), "image of an old hack": old.PushImage(picture(7)), "mode": old.SetMode(0),
		"filter": two.SetMidiFilter(false), "open two": two.SurfaceOpen(), "leave as two": two.SurfaceLeave("live"),
	} {
		if err == nil || !strings.Contains(err.Error(), "409") {
			t.Errorf("%s: %v", name, err)
		}
	}
	if !shown(t, picture(6)) || mode(t) != 2 {
		t.Fatal("another one changed the screen")
	}
	// the old calls stay allowed for the owner
	ok(t, one.SetMode(2))
	ok(t, one.SetMidiFilterPass(true, []int{85}))
	// listening: Live has the buttons, the app the screen
	ok(t, one.SurfaceInput(false))
	if on, _ := filter(t); on || mode(t) != 2 {
		t.Fatal("screen only")
	}
	ok(t, one.SurfaceInput(true))
	if on, _ := filter(t); !on {
		t.Fatal("buttons again")
	}
	ok(t, one.SurfaceLeave("live"))
	one.hears(t, "blur", 3*time.Second)
	if on, _ := filter(t); on || mode(t) != 0 || surface(t).Owner != "outside" {
		t.Fatal("Live has not all back")
	}
	ok(t, two.SurfaceOpen())
	two.hears(t, "focus", 3*time.Second)
	ok(t, two.SurfaceLeave("home"))
	two.hears(t, "blur", 3*time.Second)
	if s := surface(t); s.Owner != "home" {
		t.Fatalf("%+v", s)
	}
	ok(t, two.SurfaceOpen())
	two.hears(t, "focus", 3*time.Second)
	// it crashes: Home, not a dead screen
	two.end()
	until(t, "Home", 5*time.Second, func() bool { return surface(t).Owner == "home" })
	ok(t, one.SurfaceOpen())
	ok(t, one.SurfaceLeave("live"))
}

// Only installed apps get a session.
func TestUnknownApp(t *testing.T) {
	code, text := ask(http.MethodGet, base+"/api/surface/session?app=nobody&pass_cc=", "", nil)
	if code != 404 {
		t.Fatalf("%d %s", code, text)
	}
}

// A tab in the list on the Push ("shadow_ui"): asked for its view again and again, and drawn. Presses need
// ALSA: screen/list/tests.rs.
func TestTabOfAHack(t *testing.T) {
	byHand(t, "one")
	var asked atomic.Int32
	l, err := net.Listen("tcp", "127.0.0.1:0")
	ok(t, err)
	defer l.Close()
	go http.Serve(l, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { //nolint:errcheck
		if r.Method != http.MethodGet || r.URL.Path != "/api/shadow" {
			http.Error(w, "", http.StatusTeapot)
			return
		}
		rows := []string{"row", "another row"}
		if asked.Add(1) > 4 {
			rows = append(rows, "a third row")
		}
		w.(http.Flusher).Flush()                                                                                                       // no length
		json.NewEncoder(w).Encode(map[string]any{"title": "T", "rows": rows, "cursor": 1, "buttons": []string{"", "DO"}, "hint": "H"}) //nolint:errcheck
	}))
	write(hacks+"/tab/hack.json", fmt.Appendf(nil, `{"id":"tab","name":"Tab","port":%d,"binary":"","shadow_ui":{"label":"TAB","path":"/api/shadow"}}`, l.Addr().(*net.TCPAddr).Port), 0o644)
	t.Cleanup(func() { os.RemoveAll(hacks + "/tab") })
	if code, text := ask(http.MethodPost, base+"/api/surface/open", `{"id":"tab"}`, nil); code != 200 {
		t.Fatalf("open: %d %s", code, text)
	}
	until(t, "3 questions", 5*time.Second, func() bool { return asked.Load() == 3 })
	before := file(t, "framebuf")
	if before[8] != 2 || bytes.Count(before[16:], []byte{0}) == len(before)-16 {
		t.Error("nothing on the screen")
	}
	until(t, "the third row on the screen", 5*time.Second, func() bool { return !bytes.Equal(before[16:], file(t, "framebuf")[16:]) })
	// an app closes the list
	a := session(t, "one")
	ok(t, a.SurfaceOpen())
	a.hears(t, "focus", 3*time.Second)
	ok(t, a.SurfaceLeave("live"))
	if on, _ := filter(t); on || mode(t) != 0 {
		t.Error("Live has not all back")
	}
}

// installed as /api/hacks/installed has it.
func installed(t testing.TB) map[string]map[string]any {
	_, text := ask(http.MethodGet, base+"/api/hacks/installed", "", nil)
	var all []map[string]any
	ok(t, json.Unmarshal(text, &all))
	out := map[string]map[string]any{}
	for _, h := range all {
		out[h["id"].(string)] = h
	}
	return out
}

func store(t *testing.T, what, id string) string {
	t.Helper()
	code, text := ask(http.MethodPost, catalog+"/api/"+what+"?id="+id, "", nil)
	var a struct {
		OK  bool   `json:"ok"`
		Log string `json:"log"`
	}
	if err := json.Unmarshal(text, &a); code != 200 || err != nil || !a.OK {
		t.Fatalf("%s %s: %d %s", what, id, code, text)
	}
	return a.Log
}

func links(id string) int {
	all, _ := filepath.Glob("/etc/rc?.d/S??push-hack-" + id)
	return len(all)
}

// From the catalog to the screen: install, service, port, log, start from Home, off, on, remove.
func TestHackFromTheCatalog(t *testing.T) {
	log := func() string { data, _ := os.ReadFile(top + "/logs/demo.log"); return string(data) }
	store(t, "install", "demo")
	t.Cleanup(func() { os.RemoveAll(hacks + "/demo") })
	const script = "/etc/init.d/push-hack-demo"
	if st, err := os.Stat(script); err != nil || st.Mode()&0o111 == 0 || links("demo") == 0 {
		t.Fatalf("no service %s: %v, %d links", script, err, links("demo"))
	}
	until(t, "the hack to be connected", 10*time.Second, func() bool { return running(t, "demo") })
	h := installed(t)["demo"]
	port, _ := h["port"].(float64)
	if port < 7711 || h["enabled"] != true || h["name"] != "Demo" || fmt.Sprint(h["web_ui"]) != "map[label:Demo path:/]" ||
		fmt.Sprint(h["shadow_ui"]) != "map[label:DEMO path:/api/shadow]" || fmt.Sprint(h["surface"]) != "map[color:violet label:DEMO]" {
		t.Fatalf("installed: %v", h)
	}
	if want := fmt.Sprintf("demo 1.2.3 on port %v", port); !strings.Contains(log(), want) {
		t.Fatalf("logs/demo.log has no %q: %s", want, log())
	}
	if _, text := ask(http.MethodGet, fmt.Sprintf("http://127.0.0.1:%v/x", port), "", nil); string(text) != "demo /x" {
		t.Fatalf("its page: %s", text)
	}
	list, err := os.ReadFile(top + "/enabled-hacks")
	if err != nil || string(list) != "demo\n" {
		t.Errorf("enabled-hacks: %q %v", list, err)
	}
	pm := pmclient.New(base)
	pm.App = "demo"
	focused := func() bool { return surface(t).App == "demo" && shown(t, picture(9)) }
	ok(t, pm.SurfaceOpen())
	until(t, "its picture", 5*time.Second, focused)
	ok(t, pm.SurfaceLeave("live"))
	until(t, "blur", 3*time.Second, func() bool { return strings.Contains(log(), "blur") })
	// Home starts one that ended
	service("demo", "stop")
	until(t, "its end", 5*time.Second, func() bool { return !running(t, "demo") })
	ok(t, pm.SurfaceOpen())
	until(t, "Home to start it", 15*time.Second, focused)
	ok(t, pm.SurfaceLeave("live"))
	// off: nowhere in Home, and it does not start with the Push
	store(t, "disable", "demo")
	until(t, "its end", 5*time.Second, func() bool { return !running(t, "demo") })
	if installed(t)["demo"]["enabled"] != false || links("demo") != 0 {
		t.Error("off, but it starts with the Push")
	}
	store(t, "enable", "demo")
	until(t, "the hack to be connected", 10*time.Second, func() bool { return running(t, "demo") })
	// an update keeps the port and the files of the hack
	write(hacks+"/demo/own.json", []byte("x"), 0o644)
	store(t, "install", "demo")
	if _, err := os.Stat(hacks + "/demo/own.json"); err != nil || installed(t)["demo"]["port"] != port {
		t.Errorf("after an update: %v, port %v", err, installed(t)["demo"]["port"])
	}
	store(t, "remove", "demo")
	_, err = os.Stat(hacks + "/demo")
	if _, svc := os.Stat(script); err == nil || svc == nil || links("demo") != 0 {
		t.Error("remove left something")
	}
}

// Push Manager starts again (an update, a crash): the app hears blur and is back by itself.
func TestManagerStartsAgain(t *testing.T) {
	byHand(t, "one")
	a := session(t, "one", 85)
	ok(t, a.SurfaceOpen())
	a.hears(t, "focus", 3*time.Second)
	service("push-manager", "restart")
	a.hears(t, "blur", 10*time.Second)
	if on, _ := filter(t); on || mode(t) != 0 {
		t.Error("Live has not all back")
	}
	until(t, "the app to be back", 15*time.Second, func() bool { return running(t, "one") })
	ok(t, a.SurfaceOpen())
	a.hears(t, "focus", 3*time.Second)
	ok(t, a.SurfaceLeave("live"))
}
