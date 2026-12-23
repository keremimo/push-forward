/* through.c -- C hook that starts as always, but its six functions only call the real ones.
 * What Push3 must see when every hook part of the Rust hook panics. */
#include <dlfcn.h>
#include <fcntl.h>
#include <sys/types.h>
#include <unistd.h>

#define HIDDEN __attribute__((visibility("hidden")))
HIDDEN int c_open(const char *path, int flags, ...);
#define libusb_bulk_transfer   HIDDEN c_bulk
#define libusb_submit_transfer HIDDEN c_submit
#define snd_seq_event_input    HIDDEN c_input
#define open64                 HIDDEN c_open64
#define write                  HIDDEN c_write
#define open                   c_open
#include "push_hook.c"
#undef libusb_bulk_transfer
#undef libusb_submit_transfer
#undef snd_seq_event_input
#undef open64
#undef write
#undef open

static void *real(const char *name) { return dlsym(RTLD_NEXT, name); }
static void *usb(const char *name) {
    void *f = real(name), *lib;
    if (!f && (lib = dlopen("/opt/push3/lib/libusb-1.0.so", RTLD_NOW | RTLD_GLOBAL))) f = dlsym(lib, name);
    return f;
}

int libusb_bulk_transfer(libusb_device_handle *h, unsigned char ep, unsigned char *d, int n, int *done, unsigned int ms) {
    bulk_xfer_fn f = (bulk_xfer_fn)usb("libusb_bulk_transfer");
    return f ? f(h, ep, d, n, done, ms) : -99;
}
int libusb_submit_transfer(struct libusb_transfer *t) {
    submit_xfer_fn f = (submit_xfer_fn)usb("libusb_submit_transfer");
    return f ? f(t) : -99;
}
int snd_seq_event_input(void *seq, void **ev) {
    seq_event_input_fn f = (seq_event_input_fn)real("snd_seq_event_input");
    return f ? f(seq, ev) : -1;
}
int open(const char *path, int flags, ...) {
    mode_t mode = 0;
    OPEN_MODE(flags, mode);
    return ((open_fn)real("open64"))(path, flags, mode);
}
int open64(const char *path, int flags, ...) {
    mode_t mode = 0;
    OPEN_MODE(flags, mode);
    return ((open_fn)real("open64"))(path, flags, mode);
}
ssize_t write(int fd, const void *buf, size_t n) { return ((write_fn)real("write"))(fd, buf, n); }
