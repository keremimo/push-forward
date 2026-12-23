// For bench.sh: a tab with a full list, drawn, made into a frame and written to the framebuf.
package main

import (
	"encoding/binary"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"testing"
	"time"

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
)

func TestBenchFrames(t *testing.T) {
	n, err := strconv.Atoi(os.Getenv("BENCH_FRAMES"))
	if err != nil {
		t.Skip("only for bench.sh")
	}
	log.SetOutput(io.Discard)
	b := make([]byte, 16+coredisplay.TotalBytes)
	binary.LittleEndian.PutUint32(b, 0x50555348)
	binary.LittleEndian.PutUint32(b[4:], 1)
	path := filepath.Join(t.TempDir(), "framebuf")
	if err := os.WriteFile(path, b, 0o644); err != nil {
		t.Fatal(err)
	}
	shm = &coredisplay.Shm{Path: path}
	shm.Ensure()
	b = nil

	fp := &FilePanel{stack: []string{"/data/Music"}}
	for i := 0; i < 20; i++ {
		fp.entries = append(fp.entries, filePanelEntry{name: fmt.Sprintf("A folder with a name, number %d", i), isDir: true})
	}
	s := &ShadowUI{active: true, panels: []Panel{fp}}
	s.renderFrame()
	runtime.GC()
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	start := time.Now()
	for i := 0; i < n; i++ {
		s.renderFrame()
	}
	took := time.Since(start)
	runtime.ReadMemStats(&after)
	if shm.FrameSeq() != uint32(n+1) {
		t.Fatalf("%d frames written", shm.FrameSeq())
	}
	fmt.Printf("%d frames, %.3f ms each, %d KB new memory each\n", n, took.Seconds()*1000/float64(n), (after.TotalAlloc-before.TotalAlloc)/uint64(n)/1024)
	status, _ := os.ReadFile("/proc/self/status")
	for _, l := range strings.Split(string(status), "\n") {
		if strings.HasPrefix(l, "VmRSS") || strings.HasPrefix(l, "RssAnon") || strings.HasPrefix(l, "VmHWM") {
			fmt.Println(strings.Join(strings.Fields(l), " "))
		}
	}
}
