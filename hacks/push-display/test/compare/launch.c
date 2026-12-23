/* launch.c -- start every scene at the same time, each with its own /data.
 * /data is a link to /proc/self/cwd/data: own folder per process, no mount. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include "fake.h"
#include "rec.h"

#define USER 1000
#define TRIES 5
#define TIMEOUT_SECS 30   /* longest scene need 13. More = failure, compare name the case. */
#define HOOK_DIR "data/push-hack/hacks/push-display/"
#define LOG_DIR  "data/push-hack/logs"
#define LOG_FILE LOG_DIR "/push-hook.log"

/* Order = order of compare. First difference named comes from here. */
static const struct scene { const char *name, *exe; } scenes[] = {
    { "modes", "Push3" },    { "usb", "Push3" },       { "splash", "Push3" },    { "interrupt", "Push3" },
    { "threads", "Push3" },  { "midi-in", "Push3" },   { "midi-miss", "Push3" }, { "seq-out", "Push3" },
    { "late-in", "Push3" },  { "late-out", "Push3" },
    { "write", "Push3" },    { "open", "Push3" },      { "short", "Push3" },     { "old", "Push3" },
    { "locked", "Push3" },   { "full", "Push3" },      { "rotate", "Push3" },    { "limit", "Push3" },
    { "nolog", "Push3" },    { "syslog", "Push3" },    { "bare", "bare/Push3" },
    { "other", "Push3x" },   { "lower", "low/push3" },
};
#define N_SCENES (sizeof scenes / sizeof scenes[0])

static void die(const char *what) { perror(what); exit(EXIT_SETUP); }

static void put(const char *path, const void *p, size_t head, off_t size, mode_t mode, uid_t uid) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0 || ftruncate(fd, size) != 0 || pwrite(fd, p, head, 0) != (ssize_t)head
        || fchown(fd, uid, uid) != 0 || fchmod(fd, mode) != 0) die(path);
    close(fd);
}

static void setup(const char *s) {
    static const char *dirs[] = { "data", "data/push-hack", "data/push-hack/hacks", HOOK_DIR, "files" };
#define IS(x) (strcmp(s, x) == 0)
    umask(022);
    for (size_t i = 0; i < sizeof dirs / sizeof *dirs; i++)
        if (mkdir(dirs[i], 0755) != 0 || chown(dirs[i], USER, USER) != 0) die(dirs[i]);
    if (!IS("nolog") && !IS("syslog"))
        if (mkdir(LOG_DIR, 0755) != 0 || chown(LOG_DIR, USER, USER) != 0) die(LOG_DIR);
    if (IS("syslog") && mkdir("tmplog", 0755) != 0) die("tmplog");
    unsigned char junk[64];
    memset(junk, 0xEE, sizeof junk);
    if (IS("short")) {
        put(HOOK_DIR "framebuf", junk, 10, 10, 0644, USER);
        put(HOOK_DIR "mirror", junk, 64, 64, 0600, USER);
        put(HOOK_DIR "midiflt", junk, 10, 10, 0644, USER);
    }
    if (IS("old")) {   /* good files of root, 0666, some too long */
        uint32_t fb[8] = { 0x50555348, 9, 2, 77, 0x01020304 };
        uint32_t mi[8] = { 0x4D495252, 1, 7, 5, 0xCAFEBABE };
        uint32_t mf[6] = { 0x4D464C54, 0xFFFFFF01, 0xA5A5A5A5, 0x5A5A5A5A, 0x11111111, 0x22222222 };
        put(HOOK_DIR "framebuf", fb, sizeof fb, 655376 + 100, 0666, 0);
        put(HOOK_DIR "mirror", mi, sizeof mi, 327696, 0666, 0);
        put(HOOK_DIR "midiflt", mf, sizeof mf, sizeof mf, 0666, 0);
    }
    if (IS("rotate") || IS("limit")) {
        put(LOG_FILE, "old log\n", 8, 1024 * 1024 + (IS("rotate") ? 1 : 0), 0644, USER);
        /* mirror magic right, version from another time: start again */
        uint32_t mi[8] = { 0x4D495252, 2, 7, 5, 0xCAFEBABE };
        put(HOOK_DIR "mirror", mi, sizeof mi, 327696, 0644, USER);
    }
    if (IS("rotate")) put(LOG_FILE ".1", "older\n", 6, 6, 0644, USER);
    if (IS("locked")) {
        put(HOOK_DIR "framebuf", junk, 0, 655376, 0644, 0);
        put(HOOK_DIR "midiflt", junk, 0, 16, 0644, 0);
    }
    if (IS("locked") || IS("interrupt")) put(HOOK_DIR "mirror", junk, 0, 327696, 0644, 0);
    if (IS("other") || IS("lower")) {
        uint32_t mf[4] = { 0x4D464C54, 1 };
        put(HOOK_DIR "midiflt", mf, 16, 16, 0666, USER);
    }
}

/* Path is relative to cwd. Hook come in by /dev/log -> /proc/self/cwd/devlog. */
static int listen_syslog(void) {
    struct sockaddr_un a = { .sun_family = AF_UNIX, .sun_path = "devlog" };
    int s = socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    if (s < 0 || bind(s, (struct sockaddr *)&a, sizeof a) != 0 || chmod("devlog", 0777) != 0) die("devlog");
    return s;
}

/* One message without its time: "<14>Dec 23 12:00:00 name: text". */
static int drain_syslog(int s, FILE *out) {
    char b[2048];
    ssize_t n = recv(s, b, sizeof b - 1, MSG_DONTWAIT);
    if (n < 0) return 0;
    b[n] = 0;
    char *gt = strchr(b, '>');
    if (gt && strlen(gt) > 17) memmove(gt + 1, gt + 17, strlen(gt + 17) + 1);
    fprintf(out, "%s\n", b);
    return 1;
}

static double now(void) { struct timeval t; gettimeofday(&t, NULL); return (double)t.tv_sec + (double)t.tv_usec / 1e6; }

static void child(const struct scene *s, const char *tools, const char *hook) {
    char exe[512];
    snprintf(exe, sizeof exe, "%s/%s", tools, s->exe);
    int fd = open("rec", O_WRONLY | O_CREAT | O_TRUNC | O_APPEND, 0666);
    if (fd < 0 || dup2(fd, REC_FD) != REC_FD) die("rec");
    close(fd);
    if (strcmp(s->name, "full") == 0) {   /* no room: midiflt fits, the big two do not */
        struct rlimit l = { 300000, 300000 };
        signal(SIGXFSZ, SIG_IGN);
        setrlimit(RLIMIT_FSIZE, &l);
    }
    /* "short" run as root, like a start before the user change */
    if (strcmp(s->name, "short") != 0 && (setgid(USER) != 0 || setuid(USER) != 0)) die("setuid");
    setenv("LD_PRELOAD", hook, 1);
    /* Start just after a full second: hook count whole seconds with time(). */
    double t = now(), frac = t - (double)(time_t)t;
    usleep((useconds_t)(((frac < 0.10 ? 0.12 : 1.12) - frac) * 1e6));
    execl(exe, exe, s->name, (char *)NULL);
    die(exe);
}

static int run(const struct scene *s, const char *root, const char *tools, const char *hook) {
    char cmd[512];
    int st = 0;
    for (int try = 1; try <= TRIES; try++) {
        if (chdir(root) != 0) die(root);
        snprintf(cmd, sizeof cmd, "rm -rf ./%s", s->name);
        if (system(cmd) != 0 || mkdir(s->name, 0755) != 0 || chown(s->name, USER, USER) != 0 || chdir(s->name) != 0) die(s->name);
        setup(s->name);
        int sock = listen_syslog();
        FILE *sys = fopen("syslog", "w");
        if (!sys) die("syslog");
        fflush(NULL);
        double end = now() + TIMEOUT_SECS;
        pid_t p = fork();
        if (p < 0) die("fork");
        if (p == 0) child(s, tools, hook);
        int timeout = 0;
        while (waitpid(p, &st, WNOHANG) == 0) {
            struct pollfd f = { sock, POLLIN, 0 };
            poll(&f, 1, 20);
            while (drain_syslog(sock, sys)) { }
            if (now() > end) { kill(p, SIGKILL); waitpid(p, &st, 0); timeout = 1; break; }
        }
        while (drain_syslog(sock, sys)) { }
        fclose(sys);
        close(sock);
        unlink("devlog");
        if (!timeout && WIFEXITED(st) && WEXITSTATUS(st) == EXIT_LATE) {
            fprintf(stderr, "%s: machine slow, time window missed (try %d of %d)\n", s->name, try, TRIES);
            continue;
        }
        FILE *f = fopen("status", "w");
        if (!f) die("status");
        if (timeout) fprintf(f, "too slow or hung: no end after %d s\n", TIMEOUT_SECS);
        else if (WIFSIGNALED(st)) fprintf(f, "signal %d\n", WTERMSIG(st));
        else fprintf(f, "exit %d\n", WEXITSTATUS(st));
        fclose(f);
        return 0;
    }
    return EXIT_LATE;
}

int main(int argc, char **argv) {
    int late = 0, bad = 0, st;
    if (argc != 4) return EXIT_SETUP;   /* root folder, tools, hook */
    if (chdir(argv[1]) != 0) die(argv[1]);
    FILE *f = fopen("scenes", "w");
    if (!f) die("scenes");
    for (size_t i = 0; i < N_SCENES; i++) fprintf(f, "%s\n", scenes[i].name);
    fclose(f);
    for (size_t i = 0; i < N_SCENES; i++) {
        pid_t p = fork();
        if (p < 0) die("fork");
        if (p == 0) exit(run(&scenes[i], argv[1], argv[2], argv[3]));
    }
    while (wait(&st) > 0) {
        if (WIFEXITED(st) && WEXITSTATUS(st) == EXIT_LATE) late = 1;
        else if (!WIFEXITED(st) || WEXITSTATUS(st) != 0) bad = 1;
    }
    return bad ? EXIT_SETUP : late ? EXIT_LATE : 0;
}
