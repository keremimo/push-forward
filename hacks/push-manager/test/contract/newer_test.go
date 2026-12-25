//go:build newer

package contract

import (
	"encoding/hex"
	"fmt"
	"image"
	"net"
	"net/http"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/audiobus"
	"github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/harmony"
	"github.com/federico-pepe/ableton-push-hack/core/pmclient"
)

// Push: a raw frame when it fits, else a picture.
func TestPush(t *testing.T) {
	pm := pmclient.New(base)
	ok(t, pm.SetMode(2))
	ok(t, pm.Push(picture(8)))
	if !shown(t, picture(8)) {
		t.Error("other pixels in framebuf")
	}
	ok(t, pm.Push(image.NewGray(image.Rect(0, 0, 100, 100))))
	ok(t, pm.SetMode(0))
}

// The mirror, as core reads it, and the same picture from Push Manager.
func TestMirror(t *testing.T) {
	var m display.Mirror
	m.Ensure()
	if !m.Connected() {
		t.Fatal("no mirror")
	}
	if code, data := ask(http.MethodGet, base+"/api/display/mirror/frame", "", nil); code != 200 || !strings.HasPrefix(string(data), "\x89PNG") {
		t.Errorf("mirror/frame: %d", code)
	}
}

// Pads stay with Live, and the app is told how it was opened.
func TestPadsAndFocusInfo(t *testing.T) {
	byHand(t, "pads")
	pm := pmclient.New(base)
	pm.App = "pads"
	infos := make(chan pmclient.FocusInfo, 9)
	go pm.RunSurface(t.Context(), []int{85, 100}, pmclient.SurfaceHandler{Pads: true, OnFocusInfo: func(i pmclient.FocusInfo) { infos <- i }}) //nolint:errcheck
	until(t, "pads to be connected", 10*time.Second, func() bool { return running(t, "pads") })
	ok(t, pm.SurfaceOpen())
	select {
	case i := <-infos:
		if !i.Input || i.DeviceView {
			t.Errorf("%+v", i)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("no focus")
	}
	if pads := file(t, "midipass")[4]; pads != 1 {
		t.Errorf("midipass: pads %d", pads)
	}
	ok(t, pm.SurfaceLeave("live"))
	if pads := file(t, "midipass")[4]; pads != 0 {
		t.Errorf("midipass after it: pads %d", pads)
	}
}

// The probe finds the audio service by its port in /api/hacks/installed.
func TestAudioProbe(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	ok(t, err)
	defer l.Close()
	go http.Serve(l, http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { fmt.Fprint(w, `{"mode":"link"}`) })) //nolint:errcheck
	const id = "push-audio-loopback"
	write(hacks+"/"+id+"/hack.json", fmt.Appendf(nil, `{"id":%q,"name":"Audio","binary":%q,"port":%d}`, id, id, l.Addr().(*net.TCPAddr).Port), 0o644)
	defer os.RemoveAll(hacks + "/" + id)
	p := audiobus.NewLinkProbe()
	until(t, "Link mode", 5*time.Second, p.Link)
}

// The example of docs/harmony-sync.md.
func TestHarmony(t *testing.T) {
	const text = "f07d504801010015350901097f000601f7"
	raw, _ := hex.DecodeString(text)
	m, good := harmony.Decode(raw)
	if !good || m.Delta != 6 || m.Harmony.Key != 0 || m.Harmony.Root != 9 || !m.Harmony.Playing {
		t.Fatalf("%+v %v", m, good)
	}
	if got := hex.EncodeToString(harmony.Encode(m.Harmony, 6)); got != text {
		t.Errorf("encoded: %s", got)
	}
}
