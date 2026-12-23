// Package rec writes down what the Go code does: one JSON array for each fact.
// Only in the overlay (overlay.py): never part of a shipped program.
// Lines are described in ../../README.md. Same input, same file, always.
package rec

import (
	"bufio"
	"bytes"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"hash/fnv"
	"image"
	"image/color"
	"os"
	"path/filepath"
	"reflect"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unsafe"
)

var (
	mu     sync.Mutex // MIDI is written from several goroutines
	file   *os.File
	out    *bufio.Writer
	name   string          // of the running case
	seen   map[string]bool // case names of this file: each only once
	icons  map[string]bool // already in this file
	themes = map[string]string{}
	depth  int // > 0: inside a recorded call
	canvas *image.NRGBA
	before []byte           // canvas after the last recorded call
	Now    func() time.Time = time.Now
)

// On: a recording runs. Off: REC_OUT is not set, tests skip.
func On() bool { return os.Getenv("REC_OUT") != "" }

// Open starts the file REC_OUT/n. The returned function ends it.
func Open(n string) func() {
	f, err := os.Create(filepath.Join(os.Getenv("REC_OUT"), n))
	if err != nil {
		panic(err)
	}
	file, out = f, bufio.NewWriter(f)
	name, seen, icons = "", map[string]bool{}, map[string]bool{}
	return func() {
		Stop()
		if err := out.Flush(); err != nil {
			panic(err)
		}
		if err := f.Close(); err != nil {
			panic(err)
		}
		out = nil
	}
}

// Case starts a case. All lines up to the next one belong to it.
func Case(n string) {
	if seen[n] {
		panic("two cases with the name " + n)
	}
	seen[n] = true
	name, depth, canvas, before = n, 0, nil, nil
	Line("case", n)
}

// Stop: calls from now on belong to no case.
func Stop() { name, canvas, before = "", nil, nil }

// Line writes one fact.
func Line(v ...any) {
	mu.Lock()
	defer mu.Unlock()
	if out == nil {
		return
	}
	line := list(v)
	out.WriteString(line)
	out.WriteByte('\n')
}

func list(v []any) string {
	parts := make([]string, len(v))
	for i, a := range v {
		parts[i] = value(reflect.ValueOf(a))
	}
	return "[" + strings.Join(parts, ",") + "]"
}

// Theme gives a theme a name: calls then only say the name.
func Theme(n string, t any) {
	text := value(reflect.ValueOf(t))
	Line("theme", n, t)
	themes[text] = n
}

// Hex as bytes in lines.
func Hex(b []byte) string { return hex.EncodeToString(b) }

func Hash(b []byte) string {
	h := fnv.New64a()
	h.Write(b)
	return fmt.Sprintf("%016x", h.Sum64())
}

func colour(c color.NRGBA) string { return fmt.Sprintf(`"#%02x%02x%02x%02x"`, c.R, c.G, c.B, c.A) }

func text(s string) string {
	var b bytes.Buffer
	e := json.NewEncoder(&b)
	e.SetEscapeHTML(false)
	if err := e.Encode(s); err != nil {
		panic(err)
	}
	return strings.TrimSuffix(b.String(), "\n")
}

// value: numbers with a point are text, so that every bit survives. Structs
// leave out what is not set. Times are ms from now.
func value(v reflect.Value) string {
	if !v.IsValid() {
		return "null"
	}
	switch v.Type() {
	case reflect.TypeOf(color.NRGBA{}):
		return colour(color.NRGBA{uint8(v.Field(0).Uint()), uint8(v.Field(1).Uint()), uint8(v.Field(2).Uint()), uint8(v.Field(3).Uint())})
	case reflect.TypeOf((*image.NRGBA)(nil)):
		if v.IsNil() {
			return "null"
		}
		return icon((*image.NRGBA)(v.UnsafePointer()))
	case reflect.TypeOf(time.Time{}):
		if !v.CanInterface() {
			if !v.CanAddr() {
				panic("time that cannot be read: give a pointer")
			}
			v = reflect.NewAt(v.Type(), unsafe.Pointer(v.UnsafeAddr())).Elem()
		}
		return strconv.FormatInt(v.Interface().(time.Time).Sub(Now()).Milliseconds(), 10)
	}
	switch v.Kind() {
	case reflect.Bool:
		return strconv.FormatBool(v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return strconv.FormatInt(v.Int(), 10)
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		return strconv.FormatUint(v.Uint(), 10)
	case reflect.Float64:
		return `"` + strconv.FormatFloat(v.Float(), 'g', -1, 64) + `"`
	case reflect.String:
		return text(v.String())
	case reflect.Interface, reflect.Pointer:
		if v.IsNil() {
			return "null"
		}
		return value(v.Elem())
	case reflect.Slice, reflect.Array:
		parts := make([]string, v.Len())
		for i := range parts {
			parts[i] = value(v.Index(i))
		}
		return "[" + strings.Join(parts, ",") + "]"
	case reflect.Map:
		var parts []string
		for _, k := range v.MapKeys() {
			parts = append(parts, text(fmt.Sprint(k))+":"+value(v.MapIndex(k)))
		}
		sort.Strings(parts)
		return "{" + strings.Join(parts, ",") + "}"
	case reflect.Struct:
		var parts []string
		for i := 0; i < v.NumField(); i++ {
			f := v.Field(i)
			if f.IsZero() || skip(f) {
				continue
			}
			parts = append(parts, text(v.Type().Field(i).Name)+":"+value(f))
		}
		s := "{" + strings.Join(parts, ",") + "}"
		if n, ok := themes[s]; ok {
			return text(n)
		}
		return s
	}
	panic("cannot write a " + v.Type().String())
}

func skip(v reflect.Value) bool {
	switch v.Kind() {
	case reflect.Func, reflect.Chan:
		return true
	}
	return v.Type().PkgPath() == "sync" || v.Type().PkgPath() == "sync/atomic"
}

// icon: the pixels once in each file, then the hash.
func icon(m *image.NRGBA) string {
	b := m.Bounds()
	id := Hash(append(binary.LittleEndian.AppendUint32(nil, uint32(b.Dx())), m.Pix...))
	if out != nil && !icons[id] {
		icons[id] = true
		fmt.Fprintf(out, "[\"icon\",%q,%d,%d,%q]\n", id, b.Dx(), b.Dy(), Hex(m.Pix))
	}
	return text(id)
}

// Canvas is a new picture for a drawing case. "clear": all 0, as Go makes it.
// "pattern": byte i is (i*7 + i/256*13) mod 256, so that a pixel in the wrong place
// or a blend shows.
func Canvas(w, h int, ground string) *image.NRGBA {
	m := image.NewNRGBA(image.Rect(0, 0, w, h))
	if ground == "pattern" {
		for i := range m.Pix {
			m.Pix[i] = uint8(i*7 + i/256*13)
		}
	}
	Line("canvas", w, h, ground)
	canvas, before = m, bytes.Clone(m.Pix)
	return m
}

// Enter is the start of a drawing call. The returned function is its end, with
// what the call gave back. Calls inside a call are not written.
func Enter(fn string, img *image.NRGBA, args ...any) func(ret ...any) {
	depth++
	if depth > 1 || name == "" || out == nil {
		return func(...any) { depth-- }
	}
	own(img)
	return func(ret ...any) {
		depth--
		if len(ret) > 0 {
			Line(append([]any{fn, args}, ret...)...)
		} else {
			Line(fn, args)
		}
		before = append(before[:0], img.Pix...)
	}
}

// own writes the pixels that changed outside of a drawing call, by colour, as
// x, y, length.
func own(img *image.NRGBA) {
	if img != canvas {
		b := img.Bounds()
		Line("canvas", b.Dx(), b.Dy(), "clear")
		canvas, before = img, make([]byte, len(img.Pix))
	}
	if bytes.Equal(img.Pix, before) {
		return
	}
	w := img.Bounds().Dx()
	runs, order := map[[4]byte][]int{}, [][4]byte{}
	at := func(i int) [4]byte { return [4]byte(img.Pix[i*4 : i*4+4]) }
	changed := func(i int) bool { return at(i) != [4]byte(before[i*4:i*4+4]) }
	for i := 0; i < len(img.Pix)/4; {
		if !changed(i) {
			i++
			continue
		}
		c, from := at(i), i
		for i++; i%w != 0 && changed(i) && at(i) == c; i++ {
		}
		if runs[c] == nil {
			order = append(order, c)
		}
		runs[c] = append(runs[c], from%w, from/w, i-from)
	}
	for _, c := range order {
		Line("pixels", color.NRGBA{c[0], c[1], c[2], c[3]}, runs[c])
	}
}

// Try draws without writing it down.
func Try(f func()) {
	depth++
	f()
	depth--
}

// Put says which file a case makes: name, size, the first bytes, the filling, the last
// bytes. Byte i of the filling is i*3 + FILL. null: zeros. A short file is all in the first bytes.
func Put(name string, b []byte) {
	if len(b) <= 64 {
		Line("put", name, len(b), Hex(b), nil, "")
		return
	}
	var fill any
	at := func(int) byte { return 0 }
	if b[16] != 0 || b[17] != 0 {
		f := b[16] - 48
		fill, at = f, func(i int) byte { return byte(i*3) + f }
	}
	end := 16
	for end < len(b) && b[end] == at(end) {
		end++
	}
	if len(b)-end > 16 {
		panic("a file that follows no rule")
	}
	Line("put", name, len(b), Hex(b[:16]), fill, Hex(b[end:]))
}

// End writes the hash of the picture, and of the frame for the screen if there
// is one. img nil: the screen made a frame without a picture.
func End(img *image.NRGBA, frame []byte) {
	if name == "" {
		return
	}
	line := []any{"end", nil, nil}
	if img != nil {
		own(img)
		line[1] = Hash(img.Pix)
		show(img)
	}
	if frame != nil {
		line[2] = Hash(frame)
	}
	Line(line...)
	Stop()
}

// show keeps the picture of the case REC_SHOW: "W H", new line, pixels.
func show(img *image.NRGBA) {
	if os.Getenv("REC_SHOW") != name {
		return
	}
	b := img.Bounds()
	data := append([]byte(fmt.Sprintf("%d %d\n", b.Dx(), b.Dy())), img.Pix...)
	if err := os.WriteFile(filepath.Join(os.Getenv("REC_OUT"), "show.rgba"), data, 0o644); err != nil {
		panic(err)
	}
}
