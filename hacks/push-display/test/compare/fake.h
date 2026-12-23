/* fake.h -- what driver and fakes share. */
#ifndef FAKE_H
#define FAKE_H
#include <stdint.h>

#define STEP_KEEP  0   /* leave *ev alone */
#define STEP_EVENT 1
#define STEP_NULL  2   /* *ev = NULL */
struct step { int32_t ret; uint32_t kind; uint8_t ev[28]; };

#define FAKE_FDS 8192
#define FD_SEQ   1     /* record, never reach kernel */
#define FD_PASS  2     /* record, then kernel */
#define JUNK_MODE 0xBAD0u

extern int fake_quiet, fake_open_rec;
extern unsigned long fake_calls;
extern void *fake_want;
extern unsigned char fake_fd[FAKE_FDS];
int fake_script(const char *path);

/* exit codes of driver */
#define EXIT_LATE  75  /* machine too slow, time window missed: try again */
#define EXIT_SETUP 76  /* test itself broken, for example no hook loaded */
#endif
