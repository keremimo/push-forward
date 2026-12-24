package vst3scan

import (
	"syscall"
	"unsafe"
)

// limitsOfInit gives process pid the limits (ulimit) of init, as a boot does.
func limitsOfInit(pid int) {
	const count = 16 // RLIM_NLIMITS
	for what := range uintptr(count) {
		var l [2]uint64
		_, _, e := syscall.Syscall6(syscall.SYS_PRLIMIT64, 1, what, 0, uintptr(unsafe.Pointer(&l)), 0, 0)
		if e == 0 {
			_, _, _ = syscall.Syscall6(syscall.SYS_PRLIMIT64, uintptr(pid), what, uintptr(unsafe.Pointer(&l)), 0, 0, 0)
		}
	}
}
