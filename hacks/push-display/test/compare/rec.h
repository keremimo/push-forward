/* rec.h -- recording: one file per scene. Raw syscalls: never go through hook. */
#ifndef REC_H
#define REC_H
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <unistd.h>

#define REC_FD  900   /* launcher open it, driver and fakes inherit it */
#define REC_TAG 12

struct rec_head { char tag[REC_TAG]; uint32_t len; };

/* No buffer: crash keep all records before it. errno stay as it was. */
static inline void rec(const char *tag, const void *p, size_t n) {
    int e = errno;
    struct rec_head h;
    memset(&h, 0, sizeof h);
    for (int i = 0; i < REC_TAG - 1 && tag[i]; i++) h.tag[i] = tag[i];
    h.len = p ? (uint32_t)n : 0;
    struct iovec v[2] = { { &h, sizeof h }, { (void *)p, h.len } };
    syscall(SYS_writev, REC_FD, v, 2);
    errno = e;
}

static inline void rec_int(const char *tag, int64_t v) { rec(tag, &v, sizeof v); }

#endif
