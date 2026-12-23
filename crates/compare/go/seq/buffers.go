package seq

import (
	"fmt"
	"math/rand/v2"
)

// Buffer is what one read gives.
type Buffer struct {
	Name  string
	Bytes []byte
}

// read lets the kernel fill a buffer with these events.
func read(events ...[]byte) []byte {
	buf := make([]byte, 1<<20)
	rest, n, _ := Fill(events, buf)
	if len(rest) > 0 {
		panic("buffer too small")
	}
	return buf[:n]
}

// Buffers are the cases for what comes in: for core/alsaseq and for Push Manager.
func Buffers() (all []Buffer) {
	add := func(name string, events ...[]byte) { all = append(all, Buffer{name, read(events...)}) }
	press, release, play := Control(10, 0, 49, 127), Control(10, 0, 49, 0), Control(10, 0, 85, 127)

	add("empty")
	var each [][]byte
	for typ := 0; typ < 256; typ++ {
		each = append(each, Event(byte(typ), byte(typ), byte(typ/3), 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12))
	}
	add("every type", each...)
	for _, typ := range []byte{6, 7, 8} { // note on, note off, key pressure
		var ev [][]byte
		for ch := byte(0); ch < 16; ch++ {
			for _, v := range []byte{0, 1, 127} {
				ev = append(ev, Event(typ, 16, 0, ch, 36+ch*4, v, 64))
			}
		}
		ev = append(ev, Event(typ, 16, 0, 0, 127, 128), Event(typ, 16, 0, 16, 255, 255), Event(typ, 255, 255, 255, 0, 200))
		add(fmt.Sprint("notes/type ", typ), ev...)
	}
	limits := []int32{0, 1, 63, 64, 126, 127, 128, 255, 8191, 8192, 8193, 16383, 16384, -1, -127, -128, -8191, -8192, -8193, 1<<31 - 1, -1 << 31}
	for _, typ := range []byte{10, 11, 12, 13, 14, 15, 20} { // CC, program, pressure, bend, and more with a value
		var ev [][]byte
		for ch := byte(0); ch < 16; ch++ {
			ev = append(ev, Control(typ, ch, uint32(ch)*8, int32(ch)*7))
		}
		add(fmt.Sprintf("values/type %d, channels", typ), ev...)
		ev = nil
		for _, v := range limits {
			ev = append(ev, Control(typ, 0, 7, v), Control(typ, 0, uint32(v), 3))
		}
		add(fmt.Sprintf("values/type %d, limits", typ), ev...)
	}
	for flags := 0; flags < 16; flags++ {
		if flags&varLen == 0 {
			e := Control(10, 0, 49, 127)
			e[1] = byte(flags)
			add(fmt.Sprint("flags/", flags), e, release)
		}
	}

	for _, n := range []int{0, 1, 10, 27, 28, 29, 56, 300} {
		add(fmt.Sprint("SysEx/", n, " bytes"), press, SysEx(Payload(n)), release, play)
		add(fmt.Sprint("SysEx/", n, " bytes, last"), press, SysEx(Payload(n)))
	}
	add("SysEx/three in a row", SysEx(Payload(10)), SysEx(Payload(29)), SysEx(Payload(28)), release)
	power := []byte{0xF0, 0, 0x21, 0x1D, 1, 1, 0x3A, 0x22, 0x63, 0xF7}
	palette := []byte{0xF0, 0, 0x21, 0x1D, 1, 1, 4, 9, 0x7F, 1, 5, 0, 0x11, 1, 0, 8, 0xF7}
	add("SysEx/of the Push", SysEx(power), release, SysEx(palette), play)
	other := SysEx(Payload(10))
	other[0] = 131 // not a SysEx, but with bytes behind it
	add("SysEx/other type with bytes", other, release)

	whole := read(press, SysEx(Payload(10)), release)
	for n := range whole {
		all = append(all, Buffer{fmt.Sprintf("cut/%03d", n), whole[:n]})
	}

	d := rand.New(rand.NewPCG(20, 26))
	random := func(p []byte) []byte {
		for i := range p {
			p[i] = byte(d.IntN(256))
		}
		return p
	}
	for i := 0; i < 200; i++ {
		var ev [][]byte
		for n := d.IntN(12); n >= 0; n-- {
			switch d.IntN(5) {
			case 0:
				ev = append(ev, SysEx(random(make([]byte, d.IntN(70)))))
			case 1:
				e := random(make([]byte, eventSize))
				e[1] &^= varLen
				ev = append(ev, e)
			case 2:
				ev = append(ev, Event([]byte{6, 7, 8}[d.IntN(3)], 16, 0, byte(d.IntN(16)), byte(d.IntN(128)), byte(d.IntN(128))))
			default:
				ev = append(ev, Control([]byte{10, 11, 12, 13, 42}[d.IntN(5)], byte(d.IntN(16)), uint32(d.IntN(128)), int32(d.IntN(16384)-8192)))
			}
		}
		add(fmt.Sprint("random events/", i), ev...)
	}
	for i := 0; i < 200; i++ { // not even events. Lengths are often small, so that some fit
		p := random(make([]byte, d.IntN(300)))
		for n := 0; n+eventSize <= len(p); n += eventSize {
			if d.IntN(2) == 0 {
				copy(p[n+16:], []byte{byte(d.IntN(120)), 0, 0, 0})
			}
		}
		all = append(all, Buffer{fmt.Sprint("random bytes/", i), p})
	}
	return all
}
