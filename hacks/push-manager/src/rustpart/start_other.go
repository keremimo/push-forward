//go:build !linux

package rustpart

import (
	"errors"
	"net"
	"os"
	"os/exec"
)

type memfd struct{}

var memfdCreate memfd

func launch(memfd) (*exec.Cmd, *net.UnixConn, error) {
	return nil, nil, errors.New("only on Linux")
}

func Become(string, ...string) error { return errors.New("only on Linux") }

func passes(error) bool { return false }

func pair() (net.Conn, *os.File, error) { return nil, nil, errors.New("only on Linux") }

func sendWith(*net.UnixConn, []byte, *os.File) error { return errors.New("only on Linux") }

func receive(*net.UnixConn, []byte) (int, []*os.File, error) {
	return 0, nil, errors.New("only on Linux")
}
