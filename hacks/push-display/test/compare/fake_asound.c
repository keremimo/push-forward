/* fake_asound.c -- stand in for libasound (events come from a script file),
 * and last stop before kernel for open and write.
 * Kernel end live here, not in driver: hook look for the NEXT open/write
 * after itself. This library is next, driver is before. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdarg.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include "fake.h"
#include "rec.h"

/* --- sequencer input --- */

static const struct step *script;
static size_t script_n, script_at;
static unsigned char *event_at;   /* 28 bytes, then a page nobody may touch */

int fake_script(const char *path) {
    struct stat st;
    if (!event_at) {
        event_at = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        mprotect(event_at + 4096, 4096, PROT_NONE);
        event_at += 4096 - 28;
    }
    if (script) munmap((void *)script, script_n * sizeof *script);
    int fd = (int)syscall(SYS_openat, AT_FDCWD, path, O_RDONLY);
    if (fd < 0 || fstat(fd, &st) != 0) return -1;
    script_n = (size_t)st.st_size / sizeof *script;
    script_at = 0;
    script = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);
    return script == MAP_FAILED ? -1 : 0;
}

int snd_seq_event_input(void *seq, void **ev) {
    rec_int("seq.in", (intptr_t)seq);
    if (script_at >= script_n) return -11;
    const struct step *s = &script[script_at++];
    if (ev && s->kind == STEP_EVENT) { memcpy(event_at, s->ev, 28); *ev = event_at; }
    if (ev && s->kind == STEP_NULL) *ev = NULL;
    return s->ret;
}

/* --- kernel end --- */

int           fake_open_rec;        /* 1: record open. Off for hook's own files. */
unsigned char fake_fd[FAKE_FDS];    /* what write does with this fd */

static int real_openat(const char *path, int flags, mode_t mode) {
    if (fake_open_rec) {
        int64_t a[3] = { flags, 0, 0 };
        if (flags & (O_CREAT | __O_TMPFILE)) a[1] = mode;
        else a[2] = mode == JUNK_MODE;   /* junk third argument came through */
        if (path) rec("open.path", path, strlen(path));
        rec("open", a, sizeof a);
    }
    if (!path) { errno = EFAULT; return -1; }   /* kernel say same. Rosetta on a Mac crash instead. */
    return (int)syscall(SYS_openat, AT_FDCWD, path, flags, mode);
}

#define MODE_ARG va_list ap; va_start(ap, flags); mode_t mode = va_arg(ap, mode_t); va_end(ap)
int open(const char *path, int flags, ...)   { MODE_ARG; return real_openat(path, flags, mode); }
int open64(const char *path, int flags, ...) { MODE_ARG; return real_openat(path, flags, mode); }

ssize_t write(int fd, const void *buf, size_t n) {
    static unsigned long calls;
    int k = fd >= 0 && fd < FAKE_FDS ? fake_fd[fd] : 0;
    if (!k) return syscall(SYS_write, fd, buf, n);
    int64_t a[3] = { fd, (int64_t)n, !buf };
    rec("write", a, sizeof a);
    if (buf) rec("write.data", buf, n);
    if (k == FD_PASS) return syscall(SYS_write, fd, buf, n);
    if (++calls % 7 == 0) { errno = EAGAIN; return -1; }
    return (ssize_t)n;
}
