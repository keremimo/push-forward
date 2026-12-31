/* extra.c -- what test/compare does not look at. Program called Push3, hook in LD_PRELOAD.
 *   Push3 errno    a good call leaves errno alone
 *   Push3 cancel   thread cancelled inside the real write and open: thread ends, Push3 lives
 *   Push3 pending  cancel already waiting when the hook does its own file work: hook part ends whole, then the thread
 *   Push3 plugins  flag show-plugins: logging file of Python has our script at its end, all else is real
 *   Push3 unseen   browser code without a logging file before it: one line in the log
 *   Push3 lights   lights file: whose it is, each light that Push3 sends, held back or not
 *   Push3 region   a region of pads in midipass: who gets each pad, and a release goes where its press went
 *   Push3 full     no room for the shared files: Push3 lives, frames and events go through
 *   Push3 submit   first call is libusb_submit_transfer
 *   Push3 load     the shared files are there and Push3 can use them
 *   Push3 long     3 GiB of pixels without a new header: C hook writes before mirror, ours must not
 *   Push3 splash   mode 3: our picture in the first 12 s, also while mode 2 waits. Then Push3's again, by itself
 *   Push3 bench    1000 frames each: passthrough, takeover
 * With -DLIB: fake libusb and libasound for it. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

int libusb_bulk_transfer(void *, unsigned char, unsigned char *, int, int *, unsigned int);
int snd_seq_event_input(void *seq, void **ev);
struct libusb_transfer {
    void *dev; uint8_t flags; unsigned char ep, type; unsigned int timeout;
    int status, length, actual; void *cb, *user; unsigned char *buf; int iso;
};
int libusb_submit_transfer(struct libusb_transfer *);

#ifdef LIB
int libusb_bulk_transfer(void *h, unsigned char ep, unsigned char *d, int n, int *done, unsigned int ms) {
    (void)h; (void)ep; (void)d; (void)n; (void)done; (void)ms;
    return 0;
}
int libusb_submit_transfer(struct libusb_transfer *t) { (void)t; return 5; }

/* EINTR=n: first n calls for room are broken off by a signal. */
static int broken_off(void) {
    static int left = -1;
    if (left < 0) left = getenv("EINTR") ? atoi(getenv("EINTR")) : 0;
    return left > 0 && left--;
}
int posix_fallocate(int fd, off_t at, off_t n) {
    if (broken_off()) return EINTR;
    return syscall(SYS_fallocate, fd, 0, at, n) == 0 ? 0 : errno;
}
int fallocate(int fd, int mode, off_t at, off_t n) {
    if (broken_off()) { errno = EINTR; return -1; }
    return (int)syscall(SYS_fallocate, fd, mode, at, n);
}
/* The event that the sequencer gives next: type, channel, note, velocity. The program sets it. */
unsigned char next_event[4] = { 6 };
int snd_seq_event_input(void *seq, void **ev) {
    static unsigned char e[28];
    (void)seq;
    memset(e, 0, sizeof e);
    e[0] = next_event[0]; e[16] = next_event[1]; e[17] = next_event[2]; e[18] = next_event[3];
    *ev = e;
    return 1;
}
#else

#define DIR "/data/push-hack/hacks/push-display/"
#define FRAME 655360
#define FOLDER "/tmp/cpython/Lib/logging"
#define CODE "browser code \n"   /* 14 bytes */
#define LOGGING "/tmp/cpython/Lib/logging/__init__.py"
#define BROWSER "/tmp/products/push3/python/Push2/browser_component.pyc"
static int bad;
static void check(int ok, const char *what) { printf("%s: %s\n", ok ? "ok" : "FAIL", what); if (!ok) bad = 1; }

static void *map(const char *path, size_t n) {
    int fd = open(path, O_RDWR);
    void *m = mmap(NULL, n, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (fd < 0 || m == MAP_FAILED) { perror(path); exit(1); }
    close(fd);
    return m;
}

static void test_errno(void) {
    unsigned char *filt = map(DIR "midiflt", 16), note[28] = { 6 };
    void *ev = NULL;
    int fd = open("/tmp/plain", O_RDWR | O_CREAT, 0600);
    filt[4] = 1;   /* on, and no midipass: hook tries to open it and fails inside */
    errno = 77;
    int r = snd_seq_event_input(NULL, &ev);
    check(r == 1 && ev && *(unsigned char *)ev == 0, "event held");
    check(errno == 77, "errno after a good event");
    errno = 77;
    check(write(fd, note, 28) == 28 && errno == 77, "errno after a good write");
}

static int pipe_fd[2];
static void *stuck_write(void *a) { static char b[1 << 20]; (void)a; for (;;) if (write(pipe_fd[1], b, sizeof b) < 0) return NULL; }
static void *stuck_open(void *a) { (void)a; open("/tmp/fifo", O_RDONLY); return NULL; }
static void cancel(void *(*run)(void *), const char *what) {
    pthread_t t;
    void *end = NULL;
    pthread_create(&t, NULL, run, NULL);
    usleep(300000);
    pthread_cancel(t);
    pthread_join(t, &end);
    check(end == PTHREAD_CANCELED, what);
}

/* Each thread asks for its own end first, then calls the hook. */
static const char *step;
static int seq_fd, came_back;
static void *with_pending(void *a) {
    unsigned char d[28] = { 6 };
    void *ev = NULL;
    int old = -1, fd;
    (void)a;
    pthread_setcancelstate(PTHREAD_CANCEL_DISABLE, NULL);
    pthread_cancel(pthread_self());
    pthread_setcancelstate(PTHREAD_CANCEL_ENABLE, NULL);   /* waits for the next cancellation point */
    if (!strcmp(step, "event")) snd_seq_event_input(NULL, &ev);
    if (!strcmp(step, "log")) libusb_bulk_transfer(NULL, 0x83, d, 4, NULL, 0);
    if (!strcmp(step, "write")) write(seq_fd, d, 28);      /* real write ends the thread */
    if (!strcmp(step, "logging") && (fd = open(LOGGING, O_RDONLY)) >= 0) {
        struct stat st;
        came_back = fstat(fd, &st) == 0 && st.st_nlink == 0;   /* the copy in memory */
    } else came_back = 1;
    pthread_setcancelstate(PTHREAD_CANCEL_DISABLE, &old);
    if (old != PTHREAD_CANCEL_ENABLE) came_back = 2;
    pthread_setcancelstate(old, NULL);
    pthread_testcancel();
    return NULL;
}
static void pending(const char *which, int back, const char *what) {
    pthread_t t;
    void *end = NULL;
    step = which; came_back = 0;
    pthread_create(&t, NULL, with_pending, NULL);
    pthread_join(t, &end);
    check(end == PTHREAD_CANCELED && came_back == back, what);
    fflush(stdout);
}
static int in_log(const char *text) {
    static char b[1 << 16];
    int fd = open("/data/push-hack/logs/push-hook.log", O_RDONLY);
    ssize_t n = read(fd, b, sizeof b - 1);
    close(fd);
    b[n > 0 ? n : 0] = 0;
    return strstr(b, text) != NULL;
}
static void put(const char *path, const void *data, size_t n) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    check(fd >= 0 && write(fd, data, n) == (ssize_t)n, path);
    close(fd);
}

/* One event from the sequencer, through the hook: does Push3 get it? */
extern unsigned char next_event[4];
static int passes(unsigned char type, unsigned char channel, unsigned char note, unsigned char velocity) {
    void *ev = NULL;
    next_event[0] = type; next_event[1] = channel; next_event[2] = note; next_event[3] = velocity;
    return snd_seq_event_input(NULL, &ev) == 1 && ev && *(unsigned char *)ev == type;
}

/* A region of pads in the real library: only there the pads that are down are kept (state.rs).
 * 6 = press, 7 = release, 8 = pressure of one pad, 13 = bend. The rules: src/midi.rs. */
static void test_region(void) {
    static const unsigned char with[16] = { 0x4D, 0x50, 0x41, 0x53, 0, 0, 0, 0, 0, 0, 0xA5, 4, 0, 4, 4, 0 };
    unsigned char *filt = map(DIR "midiflt", 16);
    filt[4] = 0;
    put(DIR "midipass", with, 16);
    unsigned char *pass = map(DIR "midipass", 16);
    check(passes(6, 0, 36, 90) && passes(6, 0, 41, 90), "filter off: Push3 gets all pads");
    filt[4] = 1;   /* a hack takes the 4 x 4 pads at the bottom right: notes 40-43, 48-51, 56-59, 64-67 */
    check(passes(8, 0, 41, 50) && passes(7, 0, 41, 0), "pad in the region, held since before: Push3 gets pressure and release");
    check(!passes(6, 0, 41, 90) && !passes(8, 0, 41, 50) && !passes(7, 0, 41, 0), "pressed again: the hack's");
    check(passes(6, 0, 37, 90) && passes(6, 0, 99, 90), "pads outside of the region: Push3's");
    check(!passes(6, 5, 40, 90), "pad in the region: held back");
    check(!passes(13, 5, 0, 0) && passes(13, 6, 0, 0) && passes(13, 0, 0, 0), "bend: all but the channel of that finger");
    pass[10] = 0;  /* no region, pads off: a hack has all pads */
    check(passes(8, 0, 37, 50) && passes(7, 0, 37, 0) && passes(6, 0, 99, 0), "pads held since before: Push3 gets their release");
    check(passes(7, 0, 36, 0), "also the one from before the filter");
    check(!passes(6, 0, 37, 90) && !passes(7, 0, 37, 0), "pressed again: the hack's");
    pass[4] = 1;   /* Push3 gets all pads back. The finger of the hack is still down */
    check(!passes(13, 5, 0, 0) && !passes(7, 5, 40, 0), "pad of the hack, held since before: Push3 gets nothing of it");
    check(passes(6, 5, 40, 90) && passes(13, 5, 0, 0) && passes(7, 5, 40, 0), "pressed again: Push3's");
    filt[4] = 0;
}
static int times_in_log(const char *text) {
    static char b[1 << 16];
    int fd = open("/data/push-hack/logs/push-hook.log", O_RDONLY), n = 0;
    ssize_t got = read(fd, b, sizeof b - 1);
    close(fd);
    b[got > 0 ? got : 0] = 0;
    for (char *p = b; (p = strstr(p, text)); p++) n++;
    return n;
}

/* File has exactly these bytes, then, with `script`, a line end and plugins.py (/src/plugins.py). */
static char all[3 << 20], got[3 << 20];
static int holds(int fd, const char *data, size_t n, int script) {
    ssize_t len;
    size_t have = 0;
    int s;
    memcpy(all, data, n);
    if (script) {
        all[n++] = '\n';
        s = open("/src/plugins.py", O_RDONLY);
        len = read(s, all + n, 1 << 20);
        close(s);
        if (len < 1000) return 0;
        n += (size_t)len;
    }
    if (fd < 0) return 0;
    while ((len = read(fd, got + have, sizeof got - have)) > 0) have += (size_t)len;
    close(fd);
    return have == n && memcmp(all, got, n) == 0;
}
static void test_plugins(void) {
    static const char real[] = "import sys\n# end";
    static char big[(1 << 20) + 1];
    size_t n = sizeof real - 1;
    struct stat a, b;
    int fd;
    memset(big, '\n', sizeof big);
    unlink(DIR "show-plugins");
    chmod(FOLDER, 0755);
    put(LOGGING, real, n);
    chmod(FOLDER, 0555);
    put(BROWSER, CODE, 14);
    check(holds(open(LOGGING, O_RDONLY), real, n, 0), "no flag: real logging file");
    check(holds(open(BROWSER, O_RDONLY), CODE, 14, 0) && !in_log("browser:"), "no flag: real browser file, no word in the log");
    put(DIR "show-plugins", "", 0);
    check(holds(open(LOGGING, O_RDONLY), real, n, 1), "flag: logging file with script");
    check(holds(open64(LOGGING, O_RDONLY | O_CLOEXEC), real, n, 1), "flag: second time too, open64");
    fd = open(LOGGING, O_RDONLY | O_CLOEXEC);
    check(fcntl(fd, F_GETFD) & FD_CLOEXEC, "copy closes in a child");
    close(fd);
    check(times_in_log("browser: waiting for Push's browser\n") == 1, "one line in the log");
    check(holds(open(BROWSER, O_RDONLY), CODE, 14, 0) && holds(open64(BROWSER, O_RDONLY), CODE, 14, 0), "flag: browser file is the real one");
    check(!in_log("not seen"), "browser file after the logging file: no word");
    stat(LOGGING, &a);
    fd = open(LOGGING, O_RDWR);
    check(fstat(fd, &b) == 0 && a.st_ino == b.st_ino && a.st_dev == b.st_dev && holds(fd, real, n, 0), "open to read and write: real file");
    fd = open(LOGGING, O_WRONLY | O_APPEND);
    check(fstat(fd, &b) == 0 && a.st_ino == b.st_ino && a.st_dev == b.st_dev, "open to write: real file");
    close(fd);
    chmod(FOLDER, 0755);
    check(holds(open(LOGGING, O_RDONLY), real, n, 0), "folder writable: real file");
    check(times_in_log("left alone (folder of Python's logging is writable)\n") == 1, "one line says it");
    mkdir(FOLDER "/__pycache__", 0755);
    chmod(FOLDER, 0555);
    check(holds(open(LOGGING, O_RDONLY), real, n, 0), "only __pycache__ writable: real file");
    chmod(FOLDER "/__pycache__", 0555);
    check(holds(open(LOGGING, O_RDONLY), real, n, 1), "nothing writable: with script");
    chmod(FOLDER, 0755);
    put("/tmp/cpython/Lib/logging/handlers.py", real, n);
    chmod(FOLDER, 0555);
    check(holds(open("/tmp/cpython/Lib/logging/handlers.py", O_RDONLY), real, n, 0), "other Python file: real one");
    put(LOGGING, "", 0);
    check(holds(open(LOGGING, O_RDONLY), "", 0, 0), "empty: real file");
    put(LOGGING, big, sizeof big);
    check(holds(open(LOGGING, O_RDONLY), big, sizeof big, 0), "too large: real file");
    check(times_in_log("left alone (Python's logging file not usable)\n") == 1, "one line says it");
    put(LOGGING, big, sizeof big - 1);
    check(holds(open(LOGGING, O_RDONLY), big, sizeof big - 1, 1), "largest: with script");
    chmod(FOLDER, 0755);
    unlink(LOGGING);
    errno = 0;
    check(open(LOGGING, O_RDONLY) == -1 && errno == ENOENT, "missing: error of the real open");
}
static void test_unseen(void) {
    check(holds(open(BROWSER, O_RDONLY), CODE, 14, 0), "real browser file");
    close(open(BROWSER, O_RDONLY));
    check(times_in_log("left alone (Python's logging file not seen)\n") == 1, "one line says it");
}

static void test_pending(void) {   /* run.sh made midiflt a folder: hook could not open it at start */
    int fd;
    rmdir(DIR "midiflt");
    pending("event", 1, "cancel waits, midiflt made");
    check(in_log("midi_filt: recovered"), "log line of midiflt");
    unsigned char *filt = map(DIR "midiflt", 16);
    filt[4] = 1;
    pending("event", 1, "cancel waits, midipass missing");
    fd = open(DIR "midipass", O_RDWR | O_CREAT, 0644);
    check(ftruncate(fd, 16) == 0, "midipass");
    close(fd);
    usleep(2100000);   /* hook looks again after 2 s */
    seq_fd = open("/dev/snd/seq", O_PATH);
    pending("write", 0, "cancel waits, LED write maps midipass, real write ends the thread");
    check(in_log("midi_pass: mapped"), "log line of midipass");
    check(in_log("led_filter: 1 LED"), "log line of the LED write");
    pending("log", 1, "cancel waits, log line");
    check(in_log("MIDI    ep=0x83"), "log line whole");
    put(LOGGING, "import sys\n", 11);
    put(DIR "show-plugins", "", 0);
    chmod(FOLDER, 0555);
    pending("logging", 1, "cancel waits, logging file");
    unsigned char d[4] = { 9 };
    libusb_bulk_transfer(NULL, 0x03, d, 4, NULL, 0);
    check(in_log("MIDI    ep=0x03 OUT"), "other thread can log after that");
}

static void light(int fd, unsigned char type, unsigned char channel, unsigned char n, int value, unsigned char *e) {
    memset(e, 0, 28);
    e[0] = type; e[16] = channel;
    if (type == 10) { e[20] = n; memcpy(e + 24, &value, 4); } else { e[17] = n; e[18] = (unsigned char)value; }
    write(fd, e, 28);   /* real one fails: node without driver. hook part runs before */
}

static void test_lights(void) {
    struct stat st;
    unsigned char e[28];
    char boot[9] = { 0 };
    int zero = 1, plain, seq = open("/dev/snd/seq", O_PATH), id = open("/proc/sys/kernel/random/boot_id", O_RDONLY);
    if (stat(DIR "lights", &st) != 0) { check(0, "lights is there"); return; }
    check(st.st_size == 1040, "lights has its size");
    volatile uint32_t *w = map(DIR "lights", 1040), *all = w + 4;
    unsigned char *filt = map(DIR "midiflt", 16);
    check(w[0] == 0x4C495445 && w[1] == 1, "magic and version");
    check(read(id, boot, 8) == 8 && w[2] == (uint32_t)getpid() && w[3] == strtoul(boot, NULL, 16), "this Push3, this boot");
    for (int i = 0; i < 256; i++) zero &= all[i] == 0;
    check(zero, "a new Push3 has sent no light: nothing of the last one");
    filt[4] = 0;
    light(seq, 6, 0, 60, 21, e);
    check(all[60] == 0x1501 && e[0] == 6, "filter off: pad noted, and sent");
    filt[4] = 1;
    light(seq, 10, 0, 85, 127, e);
    check(all[128 + 85] == 0x7F01 && e[0] == 0, "filter on: button noted, and held back");
    light(seq, 10, 8, 85, 3, e);
    check(all[128 + 85] == 0x08037F01, "it pulses");
    filt[4] = 0;
    /* number of a text file, then the sequencer's: "no sequencer" must not stick */
    plain = open("/tmp/text", O_RDWR | O_CREAT, 0600);
    check(write(plain, "a line of text, long enough for it\n", 35) == 35, "text goes through");
    light(plain, 6, 0, 61, 9, e);
    check(all[61] == 0, "an event into a file is no light");
    dup2(seq, plain);
    light(plain, 6, 0, 62, 9, e);
    check(all[62] == 0x0901, "number used again for the sequencer: noted");
    errno = 77;
    check(write(open("/tmp/text", O_RDWR), e, 28) == 28 && errno == 77, "errno after a good write");
}

static void test_full(void) {
    static unsigned char head[16] = { 0xFF, 0xCC, 0xAA, 0x88 }, wire[FRAME];
    void *ev = NULL;
    for (int i = 0; i < 2; i++) {
        libusb_bulk_transfer(NULL, 1, head, 16, NULL, 0);
        libusb_bulk_transfer(NULL, 1, wire, FRAME, NULL, 0);
    }
    check(snd_seq_event_input(NULL, &ev) == 1 && ev, "Push3 lives");
    check(in_log("shm: ftruncate failed") && in_log("mirror: ftruncate failed"), "log says it");
}

/* Offset goes past 2^31. Only the first half frame may reach mirror, nothing after it is painted. */
static void test_long(void) {
    static unsigned char head[16] = { 0xFF, 0xCC, 0xAA, 0x88 }, wire[FRAME], first[327680];
    volatile uint32_t *fb = map(DIR "framebuf", 16 + FRAME);
    unsigned char *mir = map(DIR "mirror", 16 + 327680);
    int same = 1;
    fb[2] = 3;
    sleep(9);
    fb[2] = 2;
    libusb_bulk_transfer(NULL, 1, head, 16, NULL, 0);
    memset(wire, 0x5A, FRAME);
    libusb_bulk_transfer(NULL, 1, wire, FRAME, NULL, 0);
    memcpy(first, mir + 16, sizeof first);
    memset(wire, 0x5A, FRAME);
    for (long sent = FRAME; sent < 3L << 30; sent += FRAME) libusb_bulk_transfer(NULL, 1, wire, FRAME, NULL, 0);
    for (int i = 0; i < FRAME; i++) same &= wire[i] == 0x5A;
    check(same, "3 GiB without header: pieces left alone");
    check(memcmp(first, mir + 16, sizeof first) == 0 && ((uint32_t *)mir)[2] == 2, "3 GiB without header: mirror left alone");
    memset(wire, 0x5A, FRAME);
    libusb_bulk_transfer(NULL, 1, head, 16, NULL, 0);
    libusb_bulk_transfer(NULL, 1, wire, FRAME, NULL, 0);
    check(memcmp(first, mir + 16, sizeof first) == 0 && ((uint32_t *)mir)[2] == 4, "next frame right again");
}

/* Is what goes to the screen Push3's own? */
static int own_picture(void) {
    static unsigned char head[16] = { 0xFF, 0xCC, 0xAA, 0x88 }, wire[FRAME];
    int same = 1;
    memset(wire, 0x5A, FRAME);
    libusb_bulk_transfer(NULL, 1, head, 16, NULL, 0);
    libusb_bulk_transfer(NULL, 1, wire, FRAME, NULL, 0);
    for (int i = 0; i < FRAME; i++) same &= wire[i] == 0x5A;
    return same;
}

static void test_splash(void) {
    volatile uint32_t *fb = map(DIR "framebuf", 16 + FRAME);
    check(own_picture(), "splash: Push3's picture before anybody asks");
    fb[2] = 2; check(own_picture(), "splash: mode 2 waits");
    fb[2] = 3; check(!own_picture(), "splash: mode 3 paints at once");
    fb[2] = 0; check(own_picture(), "splash: mode 0 gives it back");
    fb[2] = 3;
    sleep(9);
    check(!own_picture(), "splash: mode 3 still paints after 9 s");
    sleep(4);
    check(own_picture(), "splash: mode 3 ends by itself");
}

static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec / 1e9; }

/* Best of 5 rounds: other work on the machine only makes it slower. */
static void bench(volatile uint32_t *fb, uint32_t mode, int piece, const char *what) {
    static unsigned char head[16] = { 0xFF, 0xCC, 0xAA, 0x88 }, wire[FRAME];
    double best = 1e9;
    for (int round = 0; round < 5; round++) {
        fb[2] = mode;
        double t = now();
        for (int f = 0; f < 1000; f++) {
            libusb_bulk_transfer(NULL, 1, head, 16, NULL, 0);
            for (int off = 0; off < FRAME; off += piece) libusb_bulk_transfer(NULL, 1, wire + off, piece, NULL, 0);
        }
        t = now() - t;
        if (t < best) best = t;
    }
    printf("%s, pieces of %d: %.2f ms for 1000 frames\n", what, piece, best * 1e3);
}

int main(int argc, char **argv) {
    const char *what = argc > 1 ? argv[1] : "";
    if (!strcmp(what, "errno")) test_errno();
    else if (!strcmp(what, "long")) test_long();
    else if (!strcmp(what, "splash")) test_splash();
    else if (!strcmp(what, "pending") && argc > 2) {   /* only the log line */
        pending("log", 1, "cancel waits, log line, alone");
        unsigned char d[4] = { 9 };
        libusb_bulk_transfer(NULL, 0x03, d, 4, NULL, 0);
        check(in_log("MIDI    ep=0x03 OUT"), "other thread can log");
    }
    else if (!strcmp(what, "pending")) test_pending();
    else if (!strcmp(what, "plugins")) test_plugins();
    else if (!strcmp(what, "unseen")) test_unseen();
    else if (!strcmp(what, "lights")) test_lights();
    else if (!strcmp(what, "region")) test_region();
    else if (!strcmp(what, "full")) test_full();
    else if (!strcmp(what, "load")) check(in_log("shm=0x") && in_log("mirror: ready") && in_log("midi_filt: initialized") && in_log("lights: ready"), "all shared files in use");
    else if (!strcmp(what, "submit")) {
        unsigned char d[4] = { 1, 2, 3, 4 };
        struct libusb_transfer t = { .ep = 0x83, .length = 4, .buf = d };
        check(libusb_submit_transfer(&t) == 5, "answer of the real submit");
    }
    else if (!strcmp(what, "cancel")) {
        if (pipe(pipe_fd) != 0 || (mkfifo("/tmp/fifo", 0600) != 0 && errno != EEXIST)) return 1;
        cancel(stuck_write, "write cancelled");
        ((unsigned char *)map(DIR "midiflt", 16))[4] = 1;   /* now the hook part runs first */
        cancel(stuck_write, "write cancelled, filter on");
        cancel(stuck_open, "open cancelled");
    } else if (!strcmp(what, "bench")) {
        volatile uint32_t *fb = map(DIR "framebuf", 16 + FRAME);
        sleep(9);    /* grace over */
        for (int piece = 16384; piece <= FRAME; piece *= 40) {
            bench(fb, 0, piece, "passthrough");
            bench(fb, 2, piece, "takeover");
        }
    } else return 1;
    return bad;
}
#endif
