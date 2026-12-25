package rustpart

import (
	_ "embed"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"syscall"

	"golang.org/x/sys/unix"
)

// `make rust` builds it.
//
//go:embed program
var program []byte

type memfd func(name string, flags int) (int, error)

var memfdCreate memfd = unix.MemfdCreate // var: tests

// launch starts the program from memory: no file that can be old or cut. The
// other end of link is its standard input, and all that it gets.
func launch(create memfd) (*exec.Cmd, *net.UnixConn, error) {
	file, err := inMemory(create)
	if err != nil {
		return nil, nil, err
	}
	defer file.Close()
	conn, theirs, err := socketPair(unix.SOCK_SEQPACKET)
	if err != nil {
		return nil, nil, err
	}
	defer theirs.Close() // else we never see that the part closed its end
	path := os.Getenv("PATH")
	if path == "" {
		path = "/usr/sbin:/usr/bin:/sbin:/bin"
	}
	cmd := &exec.Cmd{
		Path:   fmt.Sprintf("/proc/self/fd/%d", file.Fd()),
		Args:   []string{"pm-parts"}, // never "push-manager": /api/stats looks for that
		Dir:    "/",
		Env:    []string{"PATH=" + path},
		Stdin:  theirs,
		Stderr: os.Stderr,
	}
	if err := cmd.Start(); err != nil {
		conn.Close()
		return nil, nil, err
	}
	return cmd, conn.(*net.UnixConn), nil
}

func inMemory(create memfd) (*os.File, error) {
	fd, err := create("pm-parts", unix.MFD_CLOEXEC|unix.MFD_EXEC)
	if err == unix.EINVAL { // before Linux 6.3
		fd, err = create("pm-parts", unix.MFD_CLOEXEC)
	}
	if err != nil {
		return nil, fmt.Errorf("memfd: %w", err)
	}
	file := os.NewFile(uintptr(fd), "pm-parts")
	if _, err := file.Write(program); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

// Become makes this process the Rust program, with these arguments. Comes back only with an error,
// and then nothing has changed.
func Become(name string, args ...string) error {
	file, err := inMemory(memfdCreate)
	if err != nil {
		return err
	}
	defer file.Close()
	return syscall.Exec(fmt.Sprintf("/proc/self/fd/%d", file.Fd()), append([]string{name}, args...), os.Environ())
}

// passes: too much is open or running just now. Other errors of launch stay.
func passes(err error) bool {
	for _, e := range []error{unix.EMFILE, unix.ENFILE, unix.ENOMEM, unix.EAGAIN, unix.ENOBUFS} {
		if errors.Is(err, e) {
			return true
		}
	}
	return false
}

// pair: an HTTP connection, and its end for the part.
func pair() (net.Conn, *os.File, error) { return socketPair(unix.SOCK_STREAM) }

func socketPair(kind int) (net.Conn, *os.File, error) {
	fds, err := unix.Socketpair(unix.AF_UNIX, kind|unix.SOCK_CLOEXEC, 0)
	if err != nil {
		return nil, nil, fmt.Errorf("socketpair: %w", err)
	}
	ours, theirs := os.NewFile(uintptr(fds[0]), "part"), os.NewFile(uintptr(fds[1]), "part")
	defer ours.Close() // FileConn has its own
	conn, err := net.FileConn(ours)
	if err != nil {
		theirs.Close()
		return nil, nil, err
	}
	return conn, theirs, nil
}

func sendWith(link *net.UnixConn, text []byte, with *os.File) error {
	var rights []byte
	if with != nil {
		rights = unix.UnixRights(int(with.Fd()))
	}
	_, _, err := link.WriteMsgUnix(text, rights, nil)
	return err
}

// receive reads one message. Files can come with errCut too.
func receive(link *net.UnixConn, space []byte) (int, []*os.File, error) {
	var room [64]byte // more than one descriptor: else a wrong message looks good
	n, rights, flags, _, err := link.ReadMsgUnix(space, room[:])
	var with []*os.File
	if all, e := unix.ParseSocketControlMessage(room[:rights]); e == nil {
		for _, m := range all {
			fds, _ := unix.ParseUnixRights(&m)
			for _, fd := range fds {
				with = append(with, os.NewFile(uintptr(fd), "file"))
			}
		}
	}
	if err == nil && flags&(syscall.MSG_TRUNC|syscall.MSG_CTRUNC) != 0 {
		err = errCut
	}
	return n, with, err
}
