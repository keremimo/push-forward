/* hook.c -- plays Push3 with a real hook in it, and asks hook_side (push-screen) to draw and to hold
 * buttons. Uses the driver of the hook's comparison and its fakes. Run by hook.sh.
 *   Push3 first|restart|again      hook_side stays the same one. restart: Push3 started again on the
 *                                  same files. again: with new files */
#define main driver_main
#include "driver.c"
#undef main

static int bad;
static void check(int ok, const char *what) { printf("%s: %s\n", ok ? "ok" : "FAIL", what); fflush(stdout); if (!ok) bad = 1; }

static int ask_fd, answer_fd;
static int ask(const char *order) {
    char b[8] = { 0 };
    size_t n = 0;
    dprintf(ask_fd, "%s\n", order);
    while (n < sizeof b - 1 && read(answer_fd, b + n, 1) == 1 && b[n] != '\n') n++;
    return strncmp(b, "yes", 3) == 0;
}

/* One frame of Live through the hook. Is picture n what goes out, both times? */
static int goes_out(int n) {
    uint8_t *want = malloc(FRAME);
    int same = 1;
    for (int i = 0; i < FRAME; i++) want[i] = (uint8_t)(i % HALF * 11 + i % HALF / 256 + n);
    usb(0, 1, frame_head, 16);
    for (int off = 0; off < FRAME; off += 16384) {
        usb(off & 16384, 1, wire + off, 16384);
        for (int i = 0; i < 16384; i++) same &= (usb_end[i - 16384] ^ (uint8_t)(0xFFE7F3E7u >> i % 4 * 8)) == want[off + i];
    }
    free(want);
    return same;
}
static int lives_own(void) {   /* Live's frame goes out as it is */
    int same = 1;
    usb(0, 1, frame_head, 16);
    for (int off = 0; off < FRAME; off += 16384) { usb(0, 1, wire + off, 16384); same &= memcmp(usb_end - 16384, wire + off, 16384) == 0; }
    return same;
}

/* Does Live get this event? type 6: note n, 10: controller n */
static int arrives(int type, uint32_t n) {
    struct step s = { 1, STEP_EVENT, { (uint8_t)type } };
    void *ev = NULL;
    if (type == 6) { s.ev[17] = (uint8_t)n; s.ev[18] = 100; } else { memcpy(s.ev + 20, &n, 4); s.ev[24] = 127; }
    raw_file("/tmp/script", &s, sizeof s, sizeof s, 0600);
    if (fake_script("/tmp/script") != 0) broken("script");
    snd_seq_event_input((void *)0x55, &ev);
    return ev && memcmp(ev, s.ev, 28) == 0;
}

/* Push3 lights a pad. Does it go out? */
static int pad(uint8_t n, uint8_t color) {
    uint8_t e[28] = { 6, [17] = n, [18] = color };
    write(40, e, sizeof e);
    return e[0] == 6;
}

int main(int argc, char **argv) {
    struct timeval t;
    gettimeofday(&t, NULL);
    t0 = t.tv_sec;
    int again = argc > 1 && strcmp(argv[1], "again") == 0;
    usb_end = guarded(ROOM);
    rnd_fill(wire, sizeof wire);
    ask_fd = raw_open("/tmp/ask", O_RDWR, 0);
    answer_fd = raw_open("/tmp/answer", O_RDWR, 0);
    if (ask_fd < 0 || answer_fd < 0) broken("fifo");
    dev_at("/dev/snd/seq", 40);
    arrives(6, 60);   /* first event: hook has made midiflt now, if not before */
    if (argc > 1 && strcmp(argv[1], "restart") == 0) {
        check(!arrives(10, 50) && lives_own(), "started again: Live has the screen, but not the buttons");
        check(ask("restarted"), "only restarted says so, once");
        check(ask("no_lights"), "lights of the last Push3 do not count");
        check(pad(60, 33) && ask("pad 60 33"), "but its own are known (pads were left to Live)");
        check(ask("live") && lives_own() && arrives(6, 60) && arrives(10, 50), "Live has all back");
        return bad;
    }
    if (again) check(ask("recheck"), "new files are found, all of them");
    else check(ask("connect"), "connected to the files of the hook");
    check(ask("no_lights") && pad(60, 21) && ask("pad 60 21"), "filter off: a light goes out, and is known");
    check(ask("draw 0 0") && lives_own(), "mode 0: Live's own picture");
    check(ask("draw 5 2") && lives_own(), "the hook's first 8 s: Live's picture, also if we want the screen");
    check(arrives(6, 60) && arrives(10, 50), "filter off: Live gets a pad and a button");
    check(ask("hold 85 118 0"), "hold the buttons");
    arrives(10, 1);
    usleep(2500000);  /* hook looks for midipass every 2 s */
    arrives(10, 1);
    check(!arrives(6, 60) && !arrives(10, 50) && !arrives(10, 86) && !arrives(10, 117), "Live does not get them");
    check(!pad(60, 99) && ask("pad 60 99"), "filter on: a light is held back, and is known");
    check(arrives(10, 85) && arrives(10, 118), "but the ones in both pass lists");
    check(ask("hold 86 119 1") && arrives(6, 60) && arrives(10, 86) && arrives(10, 119) && !arrives(10, 85) && !arrives(10, 118), "other lists, and the pads");
    until(9.5);
    check(goes_out(5) && ask("shows 5"), "then our picture goes to the screen, and mirror shows it");
    check(ask("draw 77 2") && goes_out(77) && ask("shows 77") && !ask("shows 5"), "the next one");
    if (!again) return bad;   /* ends while we have screen and buttons */
    check(ask("live") && lives_own() && arrives(6, 60) && arrives(10, 50), "Live has all back");
    return bad;
}
