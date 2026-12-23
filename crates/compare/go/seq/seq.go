// Package seq stands in for package syscall in core/alsaseq (overlay.py changes
// the import). It writes down each call with all its bytes, and answers like the
// kernel's sequencer (5.15.48, sound/core/seq). Never opens a device.
package seq

import (
	"encoding/binary"
	"fmt"
	"sort"
	"sync"
	"syscall"
	"unsafe"

	"github.com/federico-pepe/ableton-push-hack/core/rec"
)

const (
	O_RDWR    = syscall.O_RDWR
	O_CLOEXEC = syscall.O_CLOEXEC
	SYS_IOCTL = syscall.SYS_IOCTL
	ENOSPC    = syscall.ENOSPC
	EINTR     = syscall.EINTR

	eventSize = 28
	varLen    = 4 // flag
)

type Errno = syscall.Errno

type port struct {
	queue  [][]byte // events: head, then SysEx bytes without filling
	lost   bool     // overflow
	wake   chan struct{}
	closed chan struct{}
}

// The kernel. Reset before each case.
var (
	mu      sync.Mutex
	ports   map[int]*port
	nextFD  int
	Client  int                // number of the next client
	Port    byte               // number of the next port
	Fail    map[string][]Errno // next answers of a call. 0 = works
	Pool    int                // cells for waiting events. Kernel: 200, a program can ask for more
	Quiet   bool               // do not write down reads
	OnOpen  func()             // before each open
	OnWrite func() bool        // false: not written down
	Loose   bool               // Go's order is by chance: the writes of one moment are sorted
	loose   []string
	Clock   func() int64 // ms. Set: a line "at" when time went on
	lastAt  int64
)

// at writes the time, if it is another one. Holds mu.
func at() {
	if Clock == nil {
		return
	}
	if now := Clock(); now != lastAt {
		flush()
		lastAt = now
		rec.Line("at", now)
	}
}

func Reset() {
	mu.Lock()
	defer mu.Unlock()
	ports, nextFD, Client, Port, Fail, Pool = map[int]*port{}, 100, 129, 0, map[string][]Errno{}, 200
	Quiet, Loose, OnOpen, OnWrite, Clock, lastAt, loose = false, false, nil, nil, nil, 0, nil
}

// Plan lets the next calls answer these errors, one each. 0: works.
func Plan(call string, errs ...Errno) {
	n := make([]int, len(errs))
	for i, e := range errs {
		n[i] = int(e)
	}
	rec.Line("plan", call, n)
	mu.Lock()
	Fail[call] = errs
	mu.Unlock()
}

// SetPool: the kernel has this many cells.
func SetPool(n int) {
	rec.Line("pool", n)
	Pool = n
}

// Moment is for lines that are not MIDI: the time before them.
func Moment() {
	mu.Lock()
	defer mu.Unlock()
	at()
}

// Flush writes down the loose writes of this moment.
func Flush() {
	mu.Lock()
	defer mu.Unlock()
	flush()
}

func flush() {
	if len(loose) > 0 {
		sort.Strings(loose)
		rec.Line("writes", loose)
		loose = nil
	}
}

// answer takes the next planned error of a call. Holds mu.
func answer(call string) Errno {
	q := Fail[call]
	if len(q) == 0 {
		return 0
	}
	Fail[call] = q[1:]
	return q[0]
}

func no(e Errno) error {
	if e == 0 {
		return nil
	}
	return e
}

func Open(path string, flags int, mode uint32) (int, error) {
	if OnOpen != nil {
		OnOpen()
	}
	mu.Lock()
	defer mu.Unlock()
	at()
	e := answer("open")
	rec.Line("open", path, flags, int(e))
	if e != 0 {
		return -1, e
	}
	fd := nextFD
	nextFD++
	ports[fd] = &port{wake: make(chan struct{}, 1), closed: make(chan struct{})}
	return fd, nil
}

func Close(fd int) error {
	mu.Lock()
	defer mu.Unlock()
	at()
	rec.Line("close", fd)
	p := ports[fd]
	if p == nil {
		return syscall.EBADF
	}
	delete(ports, fd)
	close(p.closed)
	return nil
}

func Write(fd int, b []byte) (int, error) {
	mu.Lock()
	defer mu.Unlock()
	if OnWrite != nil && !OnWrite() {
		return len(b), nil
	}
	at()
	e := answer("write")
	if Loose && e == 0 {
		loose = append(loose, rec.Hex(b))
	} else {
		rec.Line("write", fd, rec.Hex(b), int(e))
	}
	if e != 0 {
		return -1, e
	}
	return len(b), nil
}

// The numbers as the kernel has them, not from core/alsaseq: a wrong one there
// must show.
var names = map[uintptr]string{
	0x80045301: "CLIENT_ID", 0xC0A85320: "CREATE_PORT", 0x40505330: "SUBSCRIBE_PORT",
	0x40505331: "UNSUBSCRIBE_PORT", 0xC0BC5310: "GET_CLIENT_INFO", 0x40BC5311: "SET_CLIENT_INFO",
}

func Syscall(trap, fd, request, arg uintptr) (r1, r2 uintptr, err Errno) {
	mu.Lock()
	defer mu.Unlock()
	at()
	if trap != SYS_IOCTL {
		panic(fmt.Sprintf("system call %d", trap))
	}
	n := names[request]
	size := int(request >> 16 & 0x3FFF)
	b := unsafe.Slice(*(**byte)(unsafe.Pointer(&arg)), size)
	in := rec.Hex(b)
	e := answer(n)
	if n == "" {
		e = syscall.ENOTTY
	}
	if e == 0 {
		switch n {
		case "CLIENT_ID":
			binary.LittleEndian.PutUint32(b, uint32(Client))
			Client++
		case "CREATE_PORT":
			b[1] = Port
		case "GET_CLIENT_INFO": // all but the number: something, to see that it goes back
			for i := 4; i < size; i++ {
				b[i] = junk(i)
			}
		}
	}
	line := []any{"ioctl", int(fd), fmt.Sprintf("%08x", request), in, int(e)}
	if request>>31 == 1 && e == 0 { // the kernel writes back
		line = append(line, rec.Hex(b))
	}
	rec.Line(line...)
	return 0, 0, e
}

// junk is byte i of what stood in the memory before. Reads as events: 10 is a
// controller.
func junk(i int) byte { return byte(i*29 + 10) }

// cells of the kernel's memory that an event takes: one, and one for each 28 bytes behind it.
func cells(ev []byte) int { return 1 + (len(ev)-1)/eventSize }

// Send puts an event into the queue of each open client, as snd_seq_fifo_event_in. All
// that waits shares the pool (snd_seq_event_dup, Linux 5.15): no cell left, and the
// event is lost and the next read says so.
func Send(ev []byte) {
	rec.Line("send", rec.Hex(ev))
	mu.Lock()
	defer mu.Unlock()
	for _, p := range ports {
		used := cells(ev)
		for _, e := range p.queue {
			used += cells(e)
		}
		if used > Pool {
			p.lost = true
		} else {
			p.queue = append(p.queue, ev)
		}
		select {
		case p.wake <- struct{}{}:
		default:
		}
	}
}

// Read is snd_seq_read.
func Read(fd int, buf []byte) (n int, err error) {
	defer func() {
		if Quiet {
			return
		}
		e, _ := err.(Errno)
		rec.Line("read", fd, max(n, 0), int(e))
	}()
	mu.Lock()
	p := ports[fd]
	mu.Unlock()
	if p == nil {
		return -1, syscall.EBADF
	}
	for {
		mu.Lock()
		if e := answer("read"); e != 0 {
			mu.Unlock()
			return -1, e
		}
		if p.lost { // what waits is gone too
			p.lost, p.queue = false, nil
			mu.Unlock()
			return -1, ENOSPC
		}
		var e Errno
		p.queue, n, e = Fill(p.queue, buf)
		mu.Unlock()
		if n > 0 || e != 0 {
			return n, no(e)
		}
		select {
		case <-p.wake:
		case <-p.closed:
			return -1, syscall.EBADF
		}
	}
}

// Fill gives waiting events to a reader: SysEx filled to a multiple of 28, the
// filling is junk. An event that does not fit stays in front.
func Fill(queue [][]byte, buf []byte) (rest [][]byte, n int, e Errno) {
	for len(queue) > 0 && len(buf)-n >= eventSize {
		ev := queue[0]
		copy(buf[n:], ev[:eventSize])
		if ev[1]&varLen == 0 {
			n += eventSize
			queue = queue[1:]
			continue
		}
		size := (len(ev) - 1) / eventSize * eventSize // roundup(len(ev)-28, 28)
		if len(buf)-n-eventSize < size {
			if n == 0 {
				e = syscall.EAGAIN
			}
			break
		}
		at := n + eventSize
		n = at + size
		for i := at + copy(buf[at:], ev[eventSize:]); i < n; i++ {
			buf[i] = junk(i)
		}
		queue = queue[1:]
	}
	return queue, n, e
}

// Event is one of 28 bytes from a client and port.
func Event(typ, client, prt byte, data ...byte) []byte {
	ev := make([]byte, eventSize)
	ev[0], ev[3], ev[12], ev[13], ev[14] = typ, 253, client, prt, 130
	copy(ev[16:], data)
	return ev
}

// Control is an event with a channel, a number and a value.
func Control(typ, ch byte, param uint32, val int32) []byte {
	d := make([]byte, 12)
	d[0] = ch
	binary.LittleEndian.PutUint32(d[4:], param)
	binary.LittleEndian.PutUint32(d[8:], uint32(val))
	return Event(typ, 16, 0, d...)
}

// SysEx with its bytes behind it.
func SysEx(payload []byte) []byte {
	ev := Event(130, 16, 0)
	ev[1] = varLen
	binary.LittleEndian.PutUint32(ev[16:], uint32(len(payload)))
	return append(ev, payload...)
}

// Payload is a SysEx of n bytes in all.
func Payload(n int) []byte {
	p := make([]byte, n)
	for i := range p {
		p[i] = byte(i*5+1) & 0x7F
	}
	if n > 0 {
		p[0], p[n-1] = 0xF0, 0xF7
	}
	return p
}
