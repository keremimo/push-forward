// MIDI: what comes in, what goes out, and the lists of ports.
package cases

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"testing/synctest"

	"github.com/federico-pepe/ableton-push-hack/core/alsaseq"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
	"github.com/federico-pepe/ableton-push-hack/core/rec/seq"
)

// writer writes down what Walk hands out.
type writer struct{}

func (writer) Fixed(typ uint8, src alsaseq.Addr, data []byte) {
	rec.Line("fixed", typ, src, rec.Hex(data))
}
func (writer) VarLen(typ uint8, src alsaseq.Addr, payload []byte) {
	rec.Line("bytes", typ, src, rec.Hex(payload))
}

func TestMidiIn(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("midi_in.txt")()
	for _, b := range seq.Buffers() {
		rec.Case(b.Name)
		rec.Line("buffer", rec.Hex(b.Bytes))
		alsaseq.Walk(b.Bytes, writer{})
	}

	// The loop around it: what waits in the kernel, and how the loop goes on
	press, release := seq.Control(10, 0, 49, 127), seq.Control(10, 0, 49, 0)
	loop := func(name string, prepare func(), events ...[]byte) {
		rec.Case("loop/" + name)
		seq.Reset()
		prepare()
		synctest.Test(t, func(t *testing.T) {
			c, err := alsaseq.Open()
			if err != nil {
				t.Fatal(err)
			}
			for _, e := range events {
				seq.Send(e)
			}
			done := make(chan error)
			go func() { done <- c.ReadLoop(writer{}) }()
			synctest.Wait()
			select {
			case err := <-done:
				rec.Line("loop ends", errno(err))
				c.Close()
				return
			default:
			}
			seq.Send(release) // still reads?
			synctest.Wait()
			c.Close()
			rec.Line("loop ends", errno(<-done))
		})
	}
	nothing := func() {}
	big := func(n int) []byte { return seq.SysEx(payload(n)) }
	loop("one read for all", nothing, press, big(10), release)
	loop("no memory for more events, EINTR", func() { seq.Plan("read", seq.ENOSPC, seq.EINTR, seq.ENOSPC) }, press)
	// The kernel has 200 cells of 28 bytes for all that waits: less than our buffer
	loop("SysEx that takes all cells", nothing, big(199*28))
	loop("press and SysEx that take all cells", nothing, press, big(198*28))
	// One cell too many: the kernel drops all that waits, also the press
	loop("press and SysEx, one cell too many", nothing, press, big(199*28), release)
	loop("SysEx, one byte too many", nothing, big(199*28+1), release)
	var many [][]byte
	for i := 0; i < 201; i++ {
		many = append(many, seq.Control(10, 0, uint32(i%128), int32(i/128)))
	}
	loop("200 presses", nothing, many[:200]...)
	loop("201 presses", nothing, many...)
	// Only if a program asks the kernel for more than 200 cells: Go does not
	more := func() { seq.SetPool(2000) }
	loop("larger pool, more than one read", more, big(5000), press, big(5000), release)
	loop("larger pool, largest SysEx for our buffer", more, press, big(291*28), release)
	// The event stays in front, so that each later read with this buffer fails too
	loop("larger pool, SysEx too large for our buffer", more, press, big(8149), release)
	rec.Line("differs", "Go ends its loop here with EAGAIN (11). Rust must read on: see README.md")
	loop("device gone", func() { seq.Plan("read", 0, syscall.ENODEV) }, press)
}

func payload(n int) []byte { return seq.Payload(n) }

func errno(err error) int {
	var e syscall.Errno
	errors.As(err, &e)
	return int(e)
}

func TestMidiOut(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("midi_out.txt")()

	const all = alsaseq.PortTypeMidi | alsaseq.PortTypeApp
	live := alsaseq.Addr{Client: 16}
	start := func(name string) {
		rec.Case(name)
		seq.Reset()
	}
	did := func(err error) {
		if err != nil {
			rec.Line("error", errno(err), err.Error())
		} else {
			rec.Line("ok")
		}
	}
	open := func() *alsaseq.Client {
		rec.Line("do", "Open")
		c, err := alsaseq.Open()
		did(err)
		return c
	}
	port := func(c *alsaseq.Client, name string, caps, typ uint32) {
		rec.Line("do", "CreatePort", name, caps, typ)
		n, err := c.CreatePort(name, caps, typ)
		did(err)
		rec.Line("address", c.Addr(), n)
	}
	name := func(c *alsaseq.Client, n string) {
		rec.Line("do", "SetName", n)
		did(c.SetName(n))
	}
	subscribe := func(c *alsaseq.Client, a alsaseq.Addr) {
		rec.Line("do", "Subscribe", a)
		did(c.Subscribe(a))
	}
	end := func(c *alsaseq.Client) {
		rec.Line("do", "Close")
		did(c.Close())
	}
	ready := func(name string) *alsaseq.Client {
		start(name)
		seq.Port = 3
		c := open()
		port(c, "Push Manager", alsaseq.CapRead|alsaseq.CapSubsRead, all)
		return c
	}

	start("open/all steps")
	c := open()
	name(c, "Push Manager Device View")
	port(c, "Device View", alsaseq.CapWrite|alsaseq.CapSubsWrite, all)
	subscribe(c, live)
	rec.Line("do", "FD", c.FD())
	end(c)
	for _, id := range []int{0, 128, 191, 255} {
		start(fmt.Sprint("open/client ", id))
		seq.Client = id
		seq.Port = byte(id)
		c := open()
		port(c, "In", alsaseq.CapWrite, all)
		subscribe(c, alsaseq.Addr{Client: 20, Port: 2})
		end(c)
	}
	for _, e := range []seq.Errno{syscall.ENOENT, syscall.EACCES, syscall.EBUSY, syscall.ENODEV} {
		start(fmt.Sprint("open/no device, ", int(e)))
		seq.Plan("open", e)
		open()
	}
	start("open/no client number")
	seq.Plan("CLIENT_ID", syscall.EFAULT)
	open()

	for i, n := range []string{"", "P", strings.Repeat("n", 63), strings.Repeat("n", 64), strings.Repeat("n", 70), strings.Repeat("n", 200), "Grüße"} {
		start(fmt.Sprint("port/name ", i, ", ", len(n), " bytes"))
		c := open()
		port(c, n, alsaseq.CapRead|alsaseq.CapSubsRead, all)
	}
	for _, v := range [][2]uint32{{0, 0}, {alsaseq.CapRead, alsaseq.PortTypeMidi}, {alsaseq.CapWrite | alsaseq.CapSubsWrite, alsaseq.PortTypeApp}, {0xFFFFFFFF, 0x12345678}} {
		start(fmt.Sprintf("port/caps %x type %x", v[0], v[1]))
		c := open()
		port(c, "Out", v[0], v[1])
	}
	start("port/not allowed")
	seq.Plan("CREATE_PORT", syscall.EPERM)
	port(open(), "Out", 1, all)

	for i, n := range []string{"", "N", strings.Repeat("n", 62), strings.Repeat("n", 63), strings.Repeat("n", 64), strings.Repeat("n", 100), "Grüße"} {
		start(fmt.Sprint("client name/", i, ", ", len(n), " bytes"))
		name(open(), n)
	}
	for _, call := range []string{"GET_CLIENT_INFO", "SET_CLIENT_INFO"} {
		start("client name/" + call + " fails")
		seq.Plan(call, syscall.EINVAL)
		name(open(), "N")
	}

	for _, e := range []seq.Errno{syscall.EBUSY, syscall.EINVAL, syscall.EPERM, syscall.ENXIO} {
		start(fmt.Sprint("subscribe/error ", int(e)))
		c := open()
		seq.Plan("SUBSCRIBE_PORT", e)
		subscribe(c, live)
		subscribe(c, live)
	}

	c = ready("send/CC")
	for _, v := range [][3]int{{0, 0, 0}, {0, 102, 127}, {15, 127, 1}, {5, 30, -1}, {0, 255, 2147483647}, {255, 49, -2147483648}} {
		rec.Line("do", "SendCC", live, v[0], v[1], v[2])
		did(c.SendCC(live, byte(v[0]), byte(v[1]), int32(v[2])))
	}
	c = ready("send/note")
	for _, v := range [][3]int{{0, 36, 127}, {0, 99, 0}, {15, 127, 1}, {255, 255, 255}} {
		rec.Line("do", "SendNote", live, v[0], v[1], v[2])
		did(c.SendNote(live, byte(v[0]), byte(v[1]), byte(v[2])))
	}
	c = ready("send/SysEx")
	for _, n := range []int{0, 1, 2, 9, 27, 28, 29, 56, 300, 5572} {
		rec.Line("do", "SendSysEx", live, rec.Hex(payload(n)))
		did(c.SendSysEx(live, payload(n)))
	}
	c = ready("send/event")
	for typ := 0; typ < 256; typ += 15 {
		data := []byte{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, byte(typ)}
		dst := alsaseq.Addr{Client: byte(typ), Port: byte(255 - typ)}
		rec.Line("do", "WriteEvent", typ, dst, rec.Hex(data))
		did(c.WriteEvent(byte(typ), dst, data))
	}
	c = ready("send/errors")
	seq.Plan("write", syscall.EAGAIN, syscall.ENODEV, syscall.EINTR, syscall.ENXIO)
	rec.Line("do", "SendCC", live, 0, 1, 2)
	did(c.SendCC(live, 0, 1, 2))
	rec.Line("do", "SendNote", live, 0, 1, 2)
	did(c.SendNote(live, 0, 1, 2))
	rec.Line("do", "SendSysEx", live, "f0f7")
	did(c.SendSysEx(live, []byte{0xF0, 0xF7}))
	rec.Line("do", "WriteEvent", 6, live, "")
	did(c.WriteEvent(6, live, nil))
	end(c)
	rec.Line("do", "SendCC", live, 0, 1, 2)
	rec.Stop()
}

func TestPorts(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("ports.txt")()
	dir := t.TempDir()

	list := func(name, text string) {
		rec.Case(name)
		rec.Line("list", text)
		file := filepath.Join(dir, "clients")
		if err := os.WriteFile(file, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
		alsaseq.RecClients(file)
		all, err := alsaseq.ParseClients(strings.NewReader(text))
		rec.Line("ports", all, err != nil)
		for _, caps := range []uint32{0, alsaseq.CapRead, alsaseq.CapWrite, alsaseq.CapRead | alsaseq.CapWrite} {
			p, err := alsaseq.EnumPorts(caps)
			var at []alsaseq.Addr
			for _, x := range p {
				at = append(at, x.Addr)
			}
			rec.Line("with", caps, at, err != nil)
			for _, n := range []string{alsaseq.Push3LivePortName, "Ableton Internal Output", "Ableton Internal Input", "Live Port", ""} {
				x, ok := alsaseq.FindByName(n, caps)
				rec.Line("find", n, caps, x, ok)
			}
		}
		// Every pair of addresses in the list, and one that is not there
		at := []alsaseq.Addr{{Client: 250, Port: 9}, {Client: 128}}
		for _, p := range all {
			at = append(at, p.Addr)
		}
		var yes [][2]alsaseq.Addr
		for _, a := range at {
			for _, b := range at {
				if alsaseq.Subscribed(a, b) {
					yes = append(yes, [2]alsaseq.Addr{a, b})
				}
			}
		}
		rec.Line("subscribed", yes) // all others are not
		p := &alsaseq.Push3{}
		rec.Line("Push3", p.Refresh(), p.Is(alsaseq.Addr{Client: 16, Port: 5}), p.IsLivePort(alsaseq.Addr{Client: 20}))
	}

	list("empty", "")
	rec.Case("no file")
	alsaseq.RecClients(filepath.Join(dir, "nothing"))
	p, err := alsaseq.EnumPorts(0)
	rec.Line("ports", p, err != nil)
	x, ok := alsaseq.FindByName("Live Port", 0)
	rec.Line("find", "Live Port", 0, x, ok)
	rec.Line("subscribed", alsaseq.Subscribed(alsaseq.Addr{Client: 16}, alsaseq.Addr{Client: 128}))

	real := map[string]string{}
	files := []string{"seq_clients_bare.txt", "seq_clients_usb_attached.txt", "seq_clients_device_v323.txt"}
	for _, f := range files {
		b, err := os.ReadFile(filepath.Join(os.Getenv("REC_DATA"), f))
		if err != nil {
			t.Fatal(err)
		}
		real[f] = string(b)
		list("real/"+f, string(b))
	}
	rec.Case("Push 3 moves, then is gone") // the last known address stays
	follow := &alsaseq.Push3{}
	rec.Line("Push3", follow.Addr())
	for _, l := range []string{real[files[1]], "", real[files[0]]} {
		file := filepath.Join(dir, "clients")
		if err := os.WriteFile(file, []byte(l), 0o644); err != nil {
			t.Fatal(err)
		}
		alsaseq.RecClients(file)
		rec.Line("list", l)
		rec.Line("Push3", follow.Refresh())
	}
	// Broken ones from the longest: cut at 40 places, and lines lost or changed
	text := real[files[2]]
	d := diceFor("ports")
	for i := 0; i < 40; i++ {
		list(fmt.Sprint("cut/", i), text[:len(text)*i/40])
	}
	lines := strings.Split(text, "\n")
	for i := 0; i < 40; i++ {
		l := append([]string(nil), lines...)
		for n := 0; n < 4; n++ {
			k := d.IntN(len(l))
			switch s := l[k]; d.IntN(4) {
			case 0:
				l[k] = ""
			case 1:
				l[k] = s[:d.IntN(len(s)+1)]
			case 2:
				l[k] = strings.Map(func(r rune) rune {
					if d.IntN(9) == 0 {
						return []rune(`"():, 9x`)[d.IntN(8)]
					}
					return r
				}, s)
			case 3:
				j := d.IntN(len(l))
				l[k], l[j] = l[j], l[k]
			}
		}
		list(fmt.Sprint("changed/", i), strings.Join(l, "\n"))
	}
	for i, s := range []string{
		"Client 300 : \"Too big\" [User]\n  Port 300 : \"P\" (RW)\n    Connecting To: 1:2\n",
		"Client -1 : \"N\"\n Port 0 : \"P\" (RW)\n", "Client x : \"N\"\n Port 0 : \"P\" (RW)\n", "Client 5 \"N\"\n Port 0 : \"P\" (RW)\n",
		" Port 0 : \"P\" (RW)\n", "Client 16 : \"N\"\nPort x : \"P\" (R)\nPort 1 \"P\" (R)\nPort 2 : \"P\"\nPort 3 : P (W)\nPort 4 : \"P (R)\nPort 5 : \"a (b) c\" (RWe)\nPort 6 : \"P\" )R(\n",
		"Client info\nClient 1 : a:b \"N\" \"M\"\nPort 1 : \"a\" \"b\" (R) (W)\r\n",
		"Client 16 : \"N\"\nPort 0 : \"P\" (R)\nConnecting To: 128:0[real:1], 250:9\nConnected From: 128:0\n",
		"Client 16 : \"N\"\nPort 0 : \"P\" (R)\nConnecting To:250:9 , 128:01, 128:0[\n",
		"Client 16 : \"" + strings.Repeat("n", 70000) + "\"\nPort 0 : \"P\" (R)\n", // longer than Go reads
	} {
		list(fmt.Sprint("odd/", i), s)
	}
	rec.Stop()
}
