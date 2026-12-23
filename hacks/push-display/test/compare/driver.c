/* driver.c -- the program called Push3: do what Push3 do, record all that come back.
 * One run = one scene (argv[1]). Hook sit between this file and the fakes.
 *
 * Time is real. launch.c start us just after a full second. until(x) wait for a
 * moment, by(x) check that we are not past it. Late = exit 75, scene run again. */
#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <syslog.h>
#include "fake.h"
#include "rec.h"

#define HOOK_DIR "/data/push-hack/hacks/push-display/"
#define BROWSER  "files/products/push3/python/Push2/browser_component.pyc"
#define LOGGING  "files/cpython/Lib/logging/__init__.py"
#define HALF     327680
#define FRAME    655360
#define ROOM     (FRAME + 8192)

struct libusb_transfer {
    void *dev; uint8_t flags; unsigned char ep, type; unsigned int timeout;
    int status, length, actual; void *cb, *user; unsigned char *buf; int iso;
};
int libusb_bulk_transfer(void *, unsigned char, unsigned char *, int, int *, unsigned int);
int libusb_submit_transfer(struct libusb_transfer *);
int snd_seq_event_input(void *seq, void **ev);

/* --- small tools --- */

static void broken(const char *what) {
    fprintf(stderr, "test broken: %s: %s\n", what, strerror(errno));
    exit(EXIT_SETUP);
}

static void say(const char *fmt, ...) {   /* start of a case */
    char b[128];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(b, sizeof b, fmt, ap);
    va_end(ap);
    rec("case", b, (size_t)n);
}

static time_t t0;
static double since(void) {
    struct timeval t;
    gettimeofday(&t, NULL);
    return (double)(t.tv_sec - t0) + (double)t.tv_usec / 1e6;
}
static void until(double x) { double d; while ((d = x - since()) > 0) usleep((useconds_t)(d * 1e6) + 1); }
static void by(double x) { if (since() > x) exit(EXIT_LATE); }

static uint64_t seed = 0x5055534848414B31ull;   /* fixed: same bytes for both hooks */
static uint32_t rnd(void) { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; return (uint32_t)(seed >> 16); }
static void rnd_fill(void *p, size_t n) { for (size_t i = 0; i < n; i++) ((uint8_t *)p)[i] = (uint8_t)rnd(); }

static uint64_t hash(const uint8_t *p, size_t n) {
    uint64_t h = 1469598103934665603ull;
    for (size_t i = 0; i < n; i++) h = (h ^ p[i]) * 1099511628211ull;
    return h;
}

/* Memory with a forbidden page before and after: one byte too far = crash. */
static uint8_t *guarded(size_t room) {
    room = (room + 4095) & ~4095ul;
    uint8_t *m = mmap(NULL, room + 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (m == MAP_FAILED || mprotect(m, 4096, PROT_NONE) != 0 || mprotect(m + 4096 + room, 4096, PROT_NONE) != 0) broken("mmap");
    return m + 4096 + room;   /* the END */
}

/* Files the way push-manager touch them: never by way of the hook. */
static int raw_open(const char *path, int flags, mode_t mode) { return (int)syscall(SYS_openat, AT_FDCWD, path, flags, mode); }
static void raw_file(const char *path, const void *p, size_t n, off_t size, mode_t mode) {
    int fd = raw_open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0 || syscall(SYS_write, fd, p, n) != (long)n || ftruncate(fd, size) != 0 || fchmod(fd, mode) != 0) broken(path);
    close(fd);
}
static void *map_file(const char *path, size_t n) {
    int fd = raw_open(path, O_RDWR, 0);
    if (fd < 0) return NULL;
    void *m = mmap(NULL, n, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    return m == MAP_FAILED ? NULL : m;
}

static volatile uint32_t *fb;   /* framebuf: magic, version, mode, seq, pixels */
static volatile uint32_t *mir;  /* mirror: magic, version, seq, 0, pixels */
static uint8_t *filt;           /* midiflt: magic, enabled at 4, pass_cc at 5 */
static uint8_t *pass;           /* midipass: magic, pads at 4, pass_hi at 5 */

static void set_mode(uint32_t m) { if (fb) fb[2] = m; }
static void rec_mode(void)   { rec_int("mode", fb ? (int64_t)fb[2] : -1); }
static void rec_mirror(void) { if (mir) rec("mirror", (void *)mir, 16 + HALF); }
static void new_pixels(void) { if (fb) rnd_fill((void *)(fb + 4), FRAME); }

static int count_dir(const char *path) {   /* open files or threads of us */
    DIR *d = opendir(path);
    int n = 0;
    if (!d) broken(path);
    while (readdir(d)) n++;
    closedir(d);
    return n - 2;
}

static void rec_threads(void) { rec_int("threads", count_dir("/proc/self/task")); }

/* --- USB --- */

static uint8_t *usb_end;             /* chunk end here, then forbidden page */
static uint8_t  wire[ROOM];          /* what Live wants on screen */
static const uint8_t frame_head[16] = { 0xFF, 0xCC, 0xAA, 0x88 };

struct usb_back { int64_t ret, actual; uint64_t after; };

/* One transfer. async: 0 bulk, 1 submit. */
static void usb(int async, unsigned char ep, const void *data, int len) {
    static unsigned int no;
    size_t n = len > 0 ? (size_t)len : 0;
    uint8_t *p = data ? usb_end - (n ? n : 1) : NULL;
    if (n && p) memcpy(p, data, n);
    struct usb_back b = { 0, -1234, 0 };
    int actual = -1234;
    fake_want = p;
    no++;
    if (async) {
        struct libusb_transfer t, was;
        memset(&t, 0, sizeof t);   /* holes between fields too: memcmp below read them */
        t.dev = (void *)0x1234; t.flags = (uint8_t)no; t.ep = ep; t.type = 2; t.timeout = no; t.status = 3;
        t.length = len; t.actual = 9; t.cb = (void *)0x77; t.user = (void *)(uintptr_t)no; t.buf = p; t.iso = 5;
        memcpy(&was, &t, sizeof t);
        b.ret = libusb_submit_transfer(&t);
        b.actual = memcmp(&t, &was, sizeof t) == 0;   /* hook must leave struct alone */
    } else {
        b.ret = libusb_bulk_transfer((void *)0x1234, ep, p, len, &actual, no);
        b.actual = actual;
    }
    if (p) b.after = hash(p, n);
    rec("back", &b, sizeof b);
}

/* Header, then `total` bytes in pieces. piece 0: random sizes. */
static void frame(int async, int piece, int total) {
    usb(async, 1, frame_head, 16);
    for (int off = 0; off < total; ) {
        int n = piece ? piece : 17 + (int)(rnd() % 40000);
        if (n > total - off) n = total - off;
        usb(async, 1, wire + off, n);
        off += n;
    }
}

static const char *fn_name(int async) { return async ? "submit" : "bulk"; }

static void frames(const char *when, uint32_t mode, int full) {
    static const int pieces[] = { 655360, 16384, 17, 1, 15, 16, 0 };
    static const char *names[] = { "passthrough", "bar", "takeover" };
    set_mode(mode);
    for (int async = 0; async < 2; async++)
        for (size_t i = 0; i < (full ? sizeof pieces / sizeof *pieces : 2); i++) {
            int p = pieces[i], total = FRAME;
            if (p == 17 && async) total = 50001;                /* small pieces cost time */
            if (p && p < 17) total = 40 * p;                    /* 16 or less end the frame */
            say("%s, %s, %s, pieces of %d", when, names[mode], fn_name(async), p);
            frame(async, p, total);
            if (p && p < 17) { usb(async, 1, wire, 16384); usb(async, 1, wire, 40000); }
            rec_mirror();
        }
}

static void scene_usb(void) {   /* what is logged, and odd arguments */
    static const uint8_t eps[] = { 0x83, 0x03, 0x84, 0x04, 0x02, 0x81, 0x00, 0xFF };
    set_mode(7);
    say("vendor endpoints before any frame");
    for (int i = 0; i < 4; i++) { usb(0, 0x84, wire + i, 1 + i); usb(0, 0x04, wire + i, 6 - i); usb(1, 0x84, wire, 8); }
    say("chunks without any header");
    usb(0, 1, wire, 1); usb(1, 1, wire + 5, 5); usb(0, 1, wire + 9, 20);
    usb(0, 1, wire, 16384); usb(0, 0x84, wire, 4); usb(0, 0x84, wire, 4);
    usb(0, 1, wire, 16384); usb(0, 0x84, wire, 4);
    rec_mirror();
    say("no data, zero and negative length");
    for (size_t i = 0; i < sizeof eps; i++)
        for (int async = 0; async < 2; async++) {
            usb(async, eps[i], NULL, 16); usb(async, eps[i], NULL, 0);
            usb(async, eps[i], wire, 0);  usb(async, eps[i], wire, -5);
        }
    fake_want = NULL;   /* no place for the length either */
    rec_int("ret", libusb_bulk_transfer(NULL, 1, NULL, 0, NULL, 0));
    rec_int("ret", libusb_submit_transfer(NULL));
    say("MIDI endpoints: first 50 of each way in the log");
    for (int i = 0; i < 70; i++) { usb(i % 3 == 0, 0x83, wire + i, 1 + i % 6); usb(i % 4 == 0, 0x03, wire + 2 * i, 1 + i % 5); }
    say("other endpoints");
    for (size_t i = 0; i < sizeof eps; i++) { usb(0, eps[i], wire + i, 64); usb(1, eps[i], wire + i, 64); }
    rec_threads();
}

static void scene_modes(void) {
    say("files at start"); rec("framebuf", (void *)fb, 16 + FRAME); rec_mirror();
    new_pixels();
    frames("grace", 1, 0); frames("grace", 2, 0); frames("grace", 0, 0);
    by(6.8);
    until(7.4);
    set_mode(1); say("grace, last moment, bar");      frame(0, 16384, FRAME);
    set_mode(2); say("grace, last moment, takeover"); frame(1, 16384, FRAME);
    by(7.9);
    /* mode stay 2 over the end of grace: hook must not show its splash */
    until(8.6);
    say("grace just over, takeover"); rec_mode(); frame(0, 16384, FRAME);
    set_mode(1); say("grace just over, bar"); frame(0, 16384, FRAME);
    frames("after grace", 1, 1); frames("after grace", 2, 1); frames("after grace", 0, 1);
    for (uint32_t m = 0; m < 3; m++) {
        set_mode(m);
        rnd_fill(wire, 4096);
        say("mode %u, one chunk longer than a frame", m); frame(0, FRAME + 4096, FRAME + 4096); rec_mirror();
        say("mode %u, chunks go on after the frame", m);  frame(0, 16384, FRAME); usb(0, 1, wire, 16384); usb(1, 1, wire, 17); rec_mirror();
        say("mode %u, half a frame, then a new one", m);  frame(0, 16384, 100000); rec_mirror(); frame(1, 40961, FRAME); rec_mirror();
        say("mode %u, short chunk ends the frame", m);    frame(0, 30001, 90003); usb(0, 1, wire, 3); usb(0, 1, wire, 16384); rec_mirror();
        say("mode %u, two headers", m); usb(0, 1, frame_head, 16); frame(0, 40959, FRAME); rec_mirror();
        for (int i = 0; i < 16; i++) {   /* only first four bytes count */
            uint8_t h[17]; memcpy(h, frame_head, 16); h[16] = 0; h[i] ^= 0x40;
            say("mode %u, header with byte %d changed", m, i);
            usb(0, 1, wire, 2); usb(0, 1, h, 16); usb(0, 1, wire, 16384);
        }
        say("mode %u, header of 15 and 17 bytes", m);
        uint8_t h[17]; memcpy(h, frame_head, 16); h[16] = 0;
        usb(0, 1, wire, 2); usb(0, 1, h, 15); usb(0, 1, wire, 5000); usb(0, 1, h, 17); usb(0, 1, wire, 5000);
        usb(0, 1, h, 16); usb(0, 1, h, 17); usb(0, 1, wire, 5000); rec_mirror();
    }
    set_mode(3);           say("unknown mode 3");          frame(0, 16384, FRAME);
    set_mode(0xFFFFFFFFu); say("unknown mode 0xFFFFFFFF"); frame(0, 16384, FRAME);
    set_mode(2);
    say("files renamed away while running");
    if (rename(HOOK_DIR "framebuf", HOOK_DIR "framebuf.gone") || rename(HOOK_DIR "mirror", HOOK_DIR "mirror.gone")) broken("rename");
    new_pixels(); frame(0, 16384, FRAME); rec_mirror(); rec_mode();
}

static void scene_splash(void) {
    say("before the splash"); rec_mode(); rec_threads(); frame(0, FRAME, FRAME);
    until(7.6); say("grace not over: no splash"); rec_mode(); frame(0, 16384, FRAME); by(7.9);
    until(8.7); say("splash on screen"); rec_mode(); frame(0, 16384, FRAME); rec_mirror();
    until(10.7); say("splash still there"); rec_mode(); frame(1, FRAME, FRAME); by(11.05);
    until(11.8); say("splash over"); rec_mode(); frame(0, 16384, FRAME); rec_mirror(); rec_threads();
    by(25);   /* nothing changes any more: only the 30 s limit count */
}

static void scene_interrupt(void) {   /* mirror cannot be opened here */
    until(9.3); say("splash, no mirror"); rec_mode(); frame(0, 16384, FRAME);
    set_mode(1); say("bar wins over the splash"); frame(0, 16384, FRAME); by(11.0);
    until(11.8); say("bar stays after splash time"); rec_mode(); frame(0, 16384, FRAME); frame(1, 0, FRAME);
}

static pthread_barrier_t gate;
static void *sender(void *arg) {
    int piece = arg ? 16384 : 40001, clean = 1;
    uint8_t *p = guarded(FRAME);
    pthread_barrier_wait(&gate);
    for (int f = 0; f < 60; f++) {
        memcpy(p - 16, frame_head, 16);
        libusb_bulk_transfer(NULL, 1, p - 16, 16, NULL, 0);
        for (int off = 0; off < FRAME; off += piece) {
            int n = piece < FRAME - off ? piece : FRAME - off;
            memcpy(p - n, wire + off, (size_t)n);
            libusb_bulk_transfer(NULL, 1, p - n, n, NULL, 0);
            clean &= memcmp(p - n, wire + off, (size_t)n) == 0;
        }
    }
    return (void *)(intptr_t)clean;
}

/* Two threads share ONE frame. Each picture word is its own number, so a chunk
 * that comes back tell which place in the frame the hook gave it. With the lock
 * every place is given once. Without it two chunks get the same place. */
#define WORDS (FRAME / 4)
#define ROUNDS 100
static uint32_t given[WORDS];   /* how often each word went out */
static int      torn;           /* chunk not in one piece, or outside the frame */

static void *half_sender(void *arg) {
    uint32_t r = (uint32_t)(uintptr_t)arg;
    uint8_t *end = guarded(65536);
    int left = WORDS / 2;
    pthread_barrier_wait(&gate);
    while (left) {
        r = r * 1103515245u + 12345u;
        int n = 5 + (int)((r >> 16) % 6000);   /* words. 5 = 20 bytes: 16 and less end the frame */
        if (n > left || left - n < 5) n = left;
        uint32_t *p = (uint32_t *)(end - n * 4);
        memset(p, 0xFF, (size_t)n * 4);
        libusb_bulk_transfer(NULL, 1, (uint8_t *)p, n * 4, NULL, 0);
        for (int i = 0; i < n; i++) {
            uint32_t w = p[i] ^ 0xFFE7F3E7u;
            if (w >= WORDS || w != (p[0] ^ 0xFFE7F3E7u) + (uint32_t)i) { __atomic_store_n(&torn, 1, __ATOMIC_SEQ_CST); break; }
            __atomic_add_fetch(&given[w], 1, __ATOMIC_SEQ_CST);
        }
        left -= n;
    }
    munmap(end - 65536 - 4096, 65536 + 8192);
    return NULL;
}

static void shared_frames(void) {
    int once = 1, even = 1, same = 1;
    set_mode(2);
    for (uint32_t i = 0; i < WORDS; i++) fb[4 + i] = i;
    fake_quiet = 1;
    for (uintptr_t k = 0; k < ROUNDS; k++) {
        pthread_t a, b;
        memset(given, 0, sizeof given);
        memset((void *)(mir + 4), 0, HALF);
        libusb_bulk_transfer(NULL, 1, memcpy(usb_end - 16, frame_head, 16), 16, NULL, 0);
        if (pthread_create(&a, NULL, half_sender, (void *)(2 * k + 1)) || pthread_create(&b, NULL, half_sender, (void *)(2 * k + 2))) broken("thread");
        pthread_join(a, NULL); pthread_join(b, NULL);
        for (int i = 0; i < WORDS; i++) once &= given[i] == 1;
        for (uint32_t i = 0; i < HALF / 4; i++) same &= mir[4 + i] == (i ^ 0xFFE7F3E7u);
        even &= !(mir[2] & 1);
    }
    fake_quiet = 0;
    rec_int("torn", torn); rec_int("once", once); rec_int("mirror.same", same); rec_int("seq.even", even);
}

/* Order of two threads is never the same twice. So only facts that hold in
 * any order: call count, no crash, no hang, next whole frame is right, and
 * (shared_frames) no place in a frame given twice. Not proved: that the lock
 * cover every single line, for example the frame counter. */
static void scene_threads(void) {
    set_mode(2);   /* no splash */
    say("three calls, so the log is full"); for (int i = 0; i < 3; i++) usb(0, 1, wire, 2);
    until(8.6);
    for (uint32_t m = 0; m < 3; m++) {
        pthread_t a, b; void *ca, *cb;
        set_mode(m);
        say("two threads, mode %u", m);
        fake_quiet = 1; fake_calls = 0;
        pthread_barrier_init(&gate, NULL, 2);
        if (pthread_create(&a, NULL, sender, NULL) || pthread_create(&b, NULL, sender, (void *)1)) broken("thread");
        pthread_join(a, &ca); pthread_join(b, &cb);
        fake_quiet = 0;
        rec_int("calls", (int64_t)fake_calls);
        if (m == 0) rec_int("untouched", ca && cb);
        say("whole frame after two threads, mode %u", m);
        fake_calls = 0; frame(0, 16384, FRAME);
        rec_int("seq.odd", mir[2] & 1); rec("mirror.pix", (void *)(mir + 4), HALF);
    }
    say("two threads share one frame"); shared_frames();
    mir[2] &= 1;   /* the count itself depend on thread order */
}

/* --- MIDI --- */

static void set_filter(int on) { filt[4] = (uint8_t)on; }
static void rnd_pass(void) { rnd_fill(filt + 5, 11); if (pass) { pass[4] = (uint8_t)(rnd() % 3 * 100); rnd_fill(pass + 5, 5); } }

static void put_pass(uint32_t magic, off_t size) {   /* whole new file, then rename: hook never see half */
    uint8_t d[16] = { 0 };
    memcpy(d, &magic, 4); d[4] = 1; rnd_fill(d + 5, 5);
    raw_file(HOOK_DIR "midipass.new", d, (size_t)size, size, 0644);
    if (rename(HOOK_DIR "midipass.new", HOOK_DIR "midipass") != 0) broken("midipass");
    if (size == 16) pass = map_file(HOOK_DIR "midipass", 16);
}

static void rnd_event(uint8_t *e) {
    static const uint8_t types[] = { 6, 6, 7, 7, 8, 10, 10, 10, 10, 12, 13, 9, 11, 0, 5, 14, 36, 40, 42, 130, 255 };
    rnd_fill(e, 28);
    if (rnd() % 8) e[0] = types[rnd() % sizeof types];
    if (rnd() % 4) e[17] &= 0x7F;
    uint32_t cc = rnd() % 8 ? rnd() % 140 : rnd();
    memcpy(e + 20, &cc, 4);
}

static void play(const struct step *s, size_t n) {
    raw_file("script", s, n * sizeof *s, (off_t)(n * sizeof *s), 0600);
    if (fake_script("script") != 0) broken("script");
    uint8_t mine[28];
    for (size_t i = 0; i < n; i++) {
        memset(mine, 6, sizeof mine);   /* looks like a note: hook may touch it or not, compare */
        void *ev = mine;
        struct { int64_t ret, where; uint8_t ev[28]; } b;
        memset(&b, 0, sizeof b);
        b.ret = snd_seq_event_input((void *)0x55, &ev);
        b.where = !ev ? 0 : ev == mine ? 1 : 2;
        if (ev) memcpy(b.ev, ev, 28);
        rec("event", &b, sizeof b);
    }
}

static void play_random(size_t n) {
    static struct step s[10000];
    memset(s, 0, sizeof s);
    for (size_t i = 0; i < n; i++) {
        s[i].ret = rnd() % 16 ? (int32_t)(rnd() % 100) : -11;
        s[i].kind = rnd() % 32 ? STEP_EVENT : rnd() % 3;
        rnd_event(s[i].ev);
    }
    play(s, n);
}

/* Every type, every note, every controller number. */
static void play_all(void) {
    static struct step s[1400];
    size_t n = 0;
    memset(s, 0, sizeof s);
    for (int i = 0; i < 256; i++) { s[n].ev[17] = 60; s[n].ev[20] = 1; s[n++].ev[0] = (uint8_t)i; }
    for (int t = 6; t <= 8; t++) for (int i = 0; i < 256; i++) { s[n].ev[0] = (uint8_t)t; s[n++].ev[17] = (uint8_t)i; }
    for (uint32_t i = 0; i < 300; i++) { s[n].ev[0] = 10; memcpy(s[n++].ev + 20, &i, 4); }
    for (uint32_t i = 0; i < 20; i++) { uint32_t c = 0xFFFFFFFFu - i * 0x0FFFFFF1u; s[n].ev[0] = 10; memcpy(s[n++].ev + 20, &c, 4); }
    for (size_t i = 0; i < n; i++) { s[i].ret = 1; s[i].kind = STEP_EVENT; }
    play(s, n);
}

static void scene_midi_in(void) {
    static struct step one = { 1, STEP_EVENT, { 6, [17] = 60 } };
    filt[4] = 1;
    say("filter on, first event, no midipass"); play(&one, 1);
    put_pass(0x5341504D, 16);
    by(0.75);
    until(1.2); say("midipass there, too early to look again"); play_random(300); by(1.9);
    until(3.1); say("filter on, midipass right, every event"); play_all();
    say("CC 86 passes"); memset(filt + 5, 0, 11); filt[5 + 85 / 8] = 1 << 85 % 8 | 1 << 86 % 8; play_all();
    pass[4] = 0; say("filter on, midipass right, pads off, every event"); play_all();
    for (int i = 0; i < 10; i++) { rnd_pass(); say("filter on, midipass right, random events %d", i); play_random(1000); }
    say("filter value 200"); set_filter(200); play_random(500);
    say("filter off, random events"); set_filter(0); play_random(10000); play_all();
    say("midipass mapped, magic gone"); set_filter(1); pass[0] ^= 1; play_all(); play_random(1000); pass[0] ^= 1;
    say("both files removed while running");
    if (unlink(HOOK_DIR "midiflt") || unlink(HOOK_DIR "midipass")) broken("unlink");
    play_all(); rnd_pass(); play_random(1000);
    say("no place for the event");
    rec_int("ret", snd_seq_event_input((void *)0x55, NULL));
}

static void scene_midi_miss(void) {
    say("filter off, nothing else there"); play_random(500);
    rnd_pass(); set_filter(1);
    say("filter on, midipass missing, every event"); play_all();
    say("filter on, midipass missing, random events"); play_random(10000);
    say("filter on, midipass too short"); put_pass(0x5341504D, 15);
    until(since() + 2.4); play_all(); play_random(1000);
    say("filter on, midipass with wrong magic"); put_pass(0x5341504E, 16);
    until(since() + 2.4); play_all();
    for (int i = 0; i < 10; i++) { rnd_pass(); play_random(1000); }
    say("wrong magic made right"); pass[0] = 0x4D; play_all();
}

/* --- sequencer writes --- */

static uint8_t *out_end;

static void put_write(int fd, const uint8_t *b, size_t n) {
    uint8_t *p = b ? out_end - (n ? n : 1) : NULL;
    if (b) memcpy(p, b, n);
    errno = 0;
    ssize_t r = write(fd, p, n);
    int64_t v[2] = { r, r < 0 ? errno : 0 };   /* errno of a good call means nothing */
    rec("written", v, sizeof v);
    if (b) rec("buf.after", p, n);
}

/* C hook add 28 + length in 32 bits. Length 0xFFFFFFE4 make 0: it never end.
 * Known, C hook stay so. Leave ONLY this length out. Walk like the hook does:
 * after another wrapped length it read lengths from the middle of an event. */
#define HANGS_C_HOOK 0xFFFFFFE4u
static void no_hang(uint8_t *b, size_t n) {
again:
    for (size_t off = 0; off + 28 <= n; ) {
        uint32_t ext = 0;
        if (b[off + 1] & 4) memcpy(&ext, b + off + 16, 4);
        if (ext == HANGS_C_HOOK) { b[off + 1] &= (uint8_t)~4; goto again; }
        off += (uint32_t)(28 + ext);
    }
}

static size_t rnd_write(uint8_t *b) {   /* 1-6 events, some lengths are lies */
    size_t n = 0;
    for (uint32_t k = 1 + rnd() % 6; k; k--) {
        uint8_t *e = b + n;
        rnd_event(e);
        n += 28;
        if (rnd() % 3) { e[1] &= (uint8_t)~4; continue; }
        e[1] |= 4;
        uint32_t ext = rnd() % 40;
        rnd_fill(b + n, ext);
        n += ext;
        switch (rnd() % 8) {
        case 0: ext = rnd(); break;                        /* far past the end */
        case 1: ext = 0xFFFFFFFFu - rnd() % 64; break;     /* wraps in 32 bits */
        case 2: ext += 1 + rnd() % 30; break;              /* a bit too long */
        case 3: ext /= 2; break;                           /* too short: rest read as event */
        }
        memcpy(e + 16, &ext, 4);
    }
    if (rnd() % 8 == 0) n -= rnd() % 28;                   /* cut in the last event */
    no_hang(b, n);
    return n;
}

static void write_random(int fd, int n) {
    uint8_t b[6 * 28 + 6 * 40 + 28];
    for (int i = 0; i < n; i++) { size_t len = rnd_write(b); put_write(fd, b, len); }
}

static void write_all(int fd) {
    uint8_t e[28] = { 0 };
    e[17] = 60; e[20] = 1;
    for (int i = 0; i < 256; i++) { e[0] = (uint8_t)i; put_write(fd, e, 28); }
    for (int i = 0; i < 256; i++) { e[0] = 6 + (i & 1); e[17] = (uint8_t)i; put_write(fd, e, 28); e[0] ^= 1; put_write(fd, e, 28); }
    e[0] = 10;
    for (uint32_t i = 0; i < 300; i++) { memcpy(e + 20, &i, 4); put_write(fd, e, 28); }
    for (uint32_t i = 0; i < 20; i++) { uint32_t c = 0xFFFFFFFFu - i * 0x0FFFFFF1u; memcpy(e + 20, &c, 4); put_write(fd, e, 28); }
}

/* Every wrapped length on its own, except the one. */
static void write_wrapped(int fd) {
    for (uint32_t back = 0; back < 64; back++) {
        uint8_t b[84];
        uint32_t ext = 0xFFFFFFFFu - back;
        if (ext == HANGS_C_HOOK) continue;
        memset(b, 6, sizeof b);
        b[1] = 4; memcpy(b + 16, &ext, 4);
        no_hang(b, sizeof b);
        put_write(fd, b, sizeof b);
    }
}

/* Device without driver: O_PATH need no driver, and fstat still tell 116:1.
 * The write itself end in the fake. */
static int dev_at(const char *path, int want) {
    int fd = raw_open(path, O_PATH, 0);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) != 0) broken(path);
    if (dup2(fd, want) != want) broken("dup2");
    close(fd);
    fake_fd[want] = FD_SEQ;
    return want;
}

static const uint8_t note[28] = { 6, [17] = 3 };

static void scene_seq_out(void) {
    int fd = dev_at("/dev/snd/seq", 40);
    set_filter(1);
    say("filter on, first held note: log line"); put_write(fd, note, 28); by(0.75);
    set_filter(0); say("filter off, random writes"); write_random(fd, 10000);
    rnd_pass(); set_filter(1);
    say("filter on, midipass missing, every event"); write_all(fd);
    say("filter on, wrapped lengths"); write_wrapped(fd);
    say("filter on, midipass missing, random writes"); write_random(fd, 10000);
    say("filter on, midipass too short"); put_pass(0x5341504D, 15);
    until(since() + 2.4); write_all(fd);
    say("filter on, midipass with wrong magic"); put_pass(0x5341504E, 16);
    until(since() + 2.4); write_all(fd);
    for (int i = 0; i < 10; i++) { rnd_pass(); write_random(fd, 1000); }
    say("filter on, midipass right, every event"); pass[0] = 0x4D; pass[4] = 1; write_all(fd);
    pass[4] = 0; say("filter on, midipass right, pads off, every event"); write_all(fd);
    for (int i = 0; i < 10; i++) { rnd_pass(); say("filter on, midipass right, random writes %d", i); write_random(fd, 1000); }
    say("CC 86 passes"); memset(filt + 5, 0, 11); filt[5 + 85 / 8] = 1 << 85 % 8 | 1 << 86 % 8; write_all(fd);
    by(9.3);
    until(9.4); say("less than 10 s after the first log line: no new one"); put_write(fd, note, 28); by(9.9);
    until(11.0); say("10 s later: one new log line"); put_write(fd, note, 28); put_write(fd, note, 28);
}

static void read_back(const char *path) {
    static uint8_t b[4096];
    int fd = raw_open(path, O_RDONLY, 0);
    ssize_t n = read(fd, b, sizeof b);
    close(fd);
    rec("content", b, n > 0 ? (size_t)n : 0);
}

static void write_kinds(int seq) {
    uint8_t two[56]; memcpy(two, note, 28); memcpy(two + 28, note, 28);
    static const size_t sizes[] = { 0, 1, 27, 28, 29, 55, 56 };
    for (size_t i = 0; i < sizeof sizes / sizeof *sizes; i++) { say("sequencer, n = %zu", sizes[i]); put_write(seq, two, sizes[i]); }
    say("sequencer, null pointer"); put_write(seq, NULL, 28); put_write(seq, NULL, 0);
    int f = raw_open("files/plain", O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (f < 0 || dup2(f, 50) != 50) broken("plain");
    close(f);
    fake_fd[50] = FD_PASS;
    for (size_t i = 0; i < sizeof sizes / sizeof *sizes; i++) { say("plain file, n = %zu", sizes[i]); put_write(50, two, sizes[i]); }
    say("plain file, null pointer"); put_write(50, NULL, 0); put_write(50, NULL, 27); put_write(50, NULL, 28);
    say("plain file, content"); read_back("files/plain");
    say("bad file numbers");
    static const int bad[] = { -1, -2147483647 - 1, 60, 5000, 2147483647 };
    for (size_t i = 0; i < sizeof bad / sizeof *bad; i++) { put_write(bad[i], two, 56); put_write(bad[i], two, 27); put_write(bad[i], NULL, 28); put_write(bad[i], two, 0); }
    say("file open for reading only");
    f = raw_open("files/plain", O_RDONLY, 0); if (f < 0 || dup2(f, 51) != 51) broken("plain"); close(f);
    put_write(51, two, 56);
    say("pipe without reader");
    int p[2]; if (pipe(p) != 0 || dup2(p[1], 52) != 52) broken("pipe");
    close(p[0]); close(p[1]); put_write(52, two, 56); close(52);
    say("number used first by nothing, then by the sequencer"); dev_at("/dev/snd/seq", 60); put_write(60, two, 56);
    say("sequencer number closed, used by a file, then sequencer again");
    dev_at("/dev/snd/seq", 61); put_write(61, two, 56);
    if (dup2(50, 61) != 61) broken("dup2");
    fake_fd[61] = FD_PASS; put_write(61, two, 56);
    dev_at("/dev/snd/seq", 61); put_write(61, two, 56);
    say("plain file number, then sequencer"); dev_at("/dev/snd/seq", 50); put_write(50, two, 56);
    say("sequencer number closed"); dev_at("/dev/snd/seq", 62); put_write(62, two, 56); close(62); fake_fd[62] = 0; put_write(62, two, 56);
    say("file numbers 4095 and 4096"); dev_at("/dev/snd/seq", 4095); put_write(4095, two, 56); dev_at("/dev/snd/seq", 4096); put_write(4096, two, 56);
    say("other devices");
    static const char *devs[] = { "/dev/snd/controlC0", "/dev/snd/timer", "/dev/other117", "/dev/block116" };
    for (int i = 0; i < 4; i++) { dev_at(devs[i], 70 + i); put_write(70 + i, two, 56); }
}

static void scene_write(void) {
    set_filter(0); say("--- filter off"); write_kinds(dev_at("/dev/snd/seq", 40));
    for (int fd = 50; fd < 80; fd++) { close(fd); fake_fd[fd] = 0; }
    set_filter(1); say("--- filter on"); write_kinds(dev_at("/dev/snd/seq", 41));
}

/* midipass is there from the start, but hook may look only when the filter is on.
 * Just before that the file is replaced: who looked too early hold the old one.
 * One scene for each way in, because the file is mapped once per process. */
static int log_says(const char *what) {
    static char b[65536];
    int fd = raw_open("/data/push-hack/logs/push-hook.log", O_RDONLY, 0);
    ssize_t n = read(fd, b, sizeof b - 1);
    close(fd);
    b[n > 0 ? n : 0] = 0;
    return strstr(b, what) != NULL;
}

static void scene_late(int out) {
    int fd = dev_at("/dev/snd/seq", 40);
    put_pass(0x5341504D, 16);
    for (int i = 0; i < 3; i++) {
        if (i) until(since() + 2.4);
        say("filter off, midipass right, round %d", i);
        if (out) { write_all(fd); write_random(fd, 500); } else { play_all(); play_random(500); }
        rec_int("mapped", log_says("midi_pass: mapped"));
    }
    put_pass(0x5341504D, 16);
    pass[4] = 0;   /* old file: pads on. New one: off. */
    set_filter(1);
    say("filter on, midipass was replaced just before");
    if (out) write_all(fd); else play_all();
    rec_int("mapped", log_says("midi_pass: mapped"));
}
static void scene_late_in(void)  { scene_late(0); }
static void scene_late_out(void) { scene_late(1); }

/* --- open --- */

static void done_open(int fd) {   /* what came back, then close it */
    static uint8_t b[65536];
    int e = errno;
    char link[64], name[256] = { 0 };
    struct stat st;
    int64_t v[7] = { fd >= 0, fd >= 0 ? 0 : e };
    if (fd >= 0 && fstat(fd, &st) == 0) {
        v[2] = fcntl(fd, F_GETFD); v[3] = fcntl(fd, F_GETFL); v[4] = lseek(fd, 0, SEEK_CUR);
        v[5] = st.st_mode; v[6] = S_ISDIR(st.st_mode) ? 0 : st.st_size;
    }
    rec("opened", v, sizeof v);
    if (fd < 0) return;
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t n = readlink(link, name, sizeof name - 1);
    if (!strstr(name, "/#")) rec("name", name, n > 0 ? (size_t)n : 0);   /* O_TMPFILE: name is a number */
    if (S_ISREG(st.st_mode))
        for (off_t o = 0; (n = pread(fd, b, sizeof b, o)) > 0; o += n) rec("content", b, (size_t)n);
    close(fd);
}

static void open_plain(void) {
    static const int flags[] = { O_RDONLY, O_WRONLY, O_RDWR, O_RDONLY | O_CLOEXEC, O_WRONLY | O_APPEND | O_NONBLOCK };
    fake_open_rec = 1;
    umask(0);
    raw_file("files/a", "hello", 5, 5, 0640);
    for (int is64 = 0; is64 < 2; is64++) {
        int (*op)(const char *, int, ...) = is64 ? open64 : open;
        const char *nm = is64 ? "open64" : "open";
        /* third argument is junk on purpose: without O_CREAT nobody may use it */
        say("%s without O_CREAT", nm);
        for (size_t i = 0; i < sizeof flags / sizeof *flags; i++) done_open(op("files/a", flags[i], JUNK_MODE));
        done_open(op("files/none", O_RDONLY, JUNK_MODE)); done_open(op("files", O_RDONLY | O_DIRECTORY, JUNK_MODE));
        done_open(op("files/a", O_RDONLY | O_DIRECTORY, JUNK_MODE)); done_open(op("", O_RDONLY, JUNK_MODE)); done_open(op(NULL, O_RDONLY, JUNK_MODE));
        static const mode_t modes[] = { 0600, 0644, 0, 0777, 04711 };
        for (size_t i = 0; i < sizeof modes / sizeof *modes; i++) {
            say("%s with O_CREAT, mode %o", nm, modes[i]);
            unlink("files/new"); done_open(op("files/new", O_RDWR | O_CREAT | O_EXCL, modes[i]));
            done_open(op("files/new", O_RDWR | O_CREAT | O_EXCL, modes[i]));
            unlink("files/new"); done_open(op("files/new", O_RDONLY | O_CREAT, modes[i]));
        }
        say("%s with O_TMPFILE", nm); done_open(op("/dev/shm", O_RDWR | O_TMPFILE, 0640));
    }
    fake_open_rec = 0;
}

static void open_browser(const char *what) {
    static const int flags[] = { O_RDONLY, O_RDONLY | O_CLOEXEC, O_RDWR, O_WRONLY, O_RDONLY | O_CREAT };
    for (size_t i = 0; i < sizeof flags / sizeof *flags; i++) {
        say("browser: %s, flags %o", what, (unsigned)flags[i]);
        int before = count_dir("/proc/self/fd");
        errno = 0;
        done_open(i & 1 ? open64(BROWSER, flags[i], 0600) : open(BROWSER, flags[i], 0600));
        rec_int("fds.left", count_dir("/proc/self/fd") - before);
    }
}

static const uint8_t code[14] = "browser code 1";

static void browser_file(size_t size, int hits, ...) {   /* random bytes, code at these places */
    uint8_t *d = malloc(size + 1);
    va_list ap;
    rnd_fill(d, size);
    va_start(ap, hits);
    while (hits--) memcpy(d + va_arg(ap, int), code, 14);
    va_end(ap);
    raw_file(BROWSER, d, size, (off_t)size, 0644);
    free(d);
}

/* Flag show-plugins is never there: how to show Plugins is not the same in C and Rust.
 * C: test/filter_test.c. Rust: hook/test/extra.c. Without flag: every file is the real one. */
static void browser_cases(void) {
    static const char *dirs[] = { "files/products", "files/products/push3", "files/products/push3/python", "files/products/push3/python/Push2",
                                  "files/cpython", "files/cpython/Lib", "files/cpython/Lib/logging" };
    for (int i = 0; i < 7; i++) if (mkdir(dirs[i], 0755) != 0) broken(dirs[i]);
    browser_file(5000, 1, 1234); open_browser("good code");
    browser_file(0, 0);          open_browser("empty");
    browser_file(5000, 1, 1234);
    say("browser: link to it"); symlink(BROWSER + 6, "files/link"); done_open(open("files/link", O_RDONLY));
    raw_file("files/products/push3/python/Push2/browser_item.pyc", code, 14, 14, 0644);
    say("browser: neighbour file"); done_open(open("files/products/push3/python/Push2/browser_item.pyc", O_RDONLY));
    say("browser: file not readable"); chmod(BROWSER, 0); open_browser("not readable");
    unlink(BROWSER); say("browser: file missing"); done_open(open(BROWSER, O_RDONLY)); done_open(open64(BROWSER, O_RDONLY | O_CLOEXEC));
    mkdir(BROWSER, 0755); say("browser: folder"); done_open(open(BROWSER, O_RDONLY)); rmdir(BROWSER);
    say("logging file missing"); done_open(open(LOGGING, O_RDONLY));
    raw_file(LOGGING, "import sys\n", 11, 11, 0644);
    say("logging file"); done_open(open(LOGGING, O_RDONLY)); done_open(open64(LOGGING, O_RDONLY | O_CLOEXEC)); done_open(open(LOGGING, O_RDWR));
}

/* --- start and files --- */

static void start_files(void) {
    say("files right after start");
    if (fb) rec("framebuf", (void *)fb, 16 + FRAME);
    rec_mirror();
    if (filt) rec("midiflt", filt, 16);
}

static void scene_start(void) {   /* short, old, rotate, limit, nolog, syslog, full */
    start_files();
    /* scene "full": our recording must stay small too */
    say("first frame"); frame(0, 16384, fb ? FRAME : 20000); rec_mirror();
    say("first events"); play_all();
    if (filt) { set_filter(1); say("filter on"); play_all(); put_write(dev_at("/dev/snd/seq", 40), note, 28); }
    /* Name in front of our own line: hook must not call openlog */
    syslog(LOG_INFO, "a line of Push3 itself");
    by(7.0);   /* splash not yet */
}

static void scene_locked(void) {
    static struct step one = { 1, STEP_EVENT, { 6, [17] = 60 } };
    say("no file can be opened"); play(&one, 1);
    put_write(dev_at("/dev/snd/seq", 40), note, 28);
    if (unlink(HOOK_DIR "midiflt") != 0) broken("unlink");
    by(0.75);
    frame(0, 16384, FRAME);
    until(1.2); say("midiflt free, too early to look again"); play(&one, 1); rec_int("there", access(HOOK_DIR "midiflt", F_OK)); by(1.9);
    /* a call that brings no event must look for the file too */
    static struct step none = { -11, STEP_KEEP, { 0 } };
    until(3.1); say("midiflt made on the second try, by a call that returns an error"); play(&none, 1); rec_int("there", access(HOOK_DIR "midiflt", F_OK));
    filt = map_file(HOOK_DIR "midiflt", 16);
    if (filt) { rec("midiflt", filt, 16); set_filter(1); }
    say("filter works after that"); play_all(); put_write(40, note, 28);
}

/* Any other program: call through, no log, no file, no thread. */
static void scene_other(void) {
    say("not Push3: usb"); rec_threads();
    frame(0, 16384, FRAME); frame(1, 16384, FRAME); usb(0, 0x83, wire, 4); usb(0, 0x03, wire, 4); usb(0, 0x84, wire, 4); usb(1, 0x83, wire, 4);
    rec_int("ret", libusb_submit_transfer(NULL));
    say("not Push3: events"); play_all();
    say("not Push3: writes"); write_all(dev_at("/dev/snd/seq", 40)); write_random(40, 200);
    open_plain();
    browser_cases();
    rec_threads();
}

int main(int argc, char **argv) {
    static const struct { const char *name; void (*run)(void); } scenes[] = {
        { "usb", scene_usb }, { "modes", scene_modes }, { "splash", scene_splash }, { "interrupt", scene_interrupt },
        { "threads", scene_threads }, { "midi-in", scene_midi_in }, { "midi-miss", scene_midi_miss },
        { "seq-out", scene_seq_out }, { "late-in", scene_late_in }, { "late-out", scene_late_out },
        { "write", scene_write }, { "locked", scene_locked }, { "other", scene_other }, { "lower", scene_other },
    };
    struct timeval t;
    struct rlimit nofile = { 8192, 8192 };
    Dl_info who;
    gettimeofday(&t, NULL);
    t0 = t.tv_sec;
    if (t.tv_usec < 100000 || t.tv_usec > 550000) return EXIT_LATE;
    if (argc != 2 || setrlimit(RLIMIT_NOFILE, &nofile) != 0) broken("start");
    /* loader only warn when it cannot load a hook. Then all is equal, and wrong. */
    if (!dladdr(dlsym(RTLD_DEFAULT, "write"), &who) || !strstr(who.dli_fname, "push_hook.so")) broken("hook not loaded");
    signal(SIGPIPE, SIG_IGN);
    usb_end = guarded(ROOM);
    out_end = guarded(4096);
    rnd_fill(wire, sizeof wire);
    if (strcmp(argv[1], "other") != 0 && strcmp(argv[1], "lower") != 0) {
        fb = map_file(HOOK_DIR "framebuf", 16 + FRAME);
        mir = map_file(HOOK_DIR "mirror", 16 + HALF);
        filt = map_file(HOOK_DIR "midiflt", 16);
    }
    /* Splash come 8 s after start and change mode and log. Scene that is about
     * something else and may still run then: unknown mode, so no splash. */
    static const char *no_splash[] = { "usb", "midi-in", "midi-miss", "seq-out", "write", "open", "late-in", "late-out" };
    for (size_t i = 0; i < sizeof no_splash / sizeof *no_splash; i++) if (strcmp(argv[1], no_splash[i]) == 0) set_mode(3);
    if (strcmp(argv[1], "full") == 0) fb = mir = NULL;   /* files too short: touch = SIGBUS */
    say("start");
    void (*run)(void) = scene_start;
    if (strcmp(argv[1], "open") == 0) { open_plain(); browser_cases(); run = NULL; }
    for (size_t i = 0; i < sizeof scenes / sizeof *scenes; i++) if (strcmp(argv[1], scenes[i].name) == 0) run = scenes[i].run;
    if (run) run();
    rec("end", NULL, 0);
    return 0;
}
