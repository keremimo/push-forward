// LD_PRELOAD for the plugin's process: a second after Wine's X11 driver is there, 100 drawing calls
// that fail with BadMatch, on a connection of our own. What CHOWTapeModel does by itself.
#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define USE(name) __typeof__(&name) p##name = (__typeof__(&name))dlsym(x, #name)

static void *run(void *unused) {
    void *x;
    // Driver there: its handler too, in front of the older one
    while (!dlopen("winex11.so", RTLD_NOW | RTLD_NOLOAD)) {
        FILE *maps = fopen("/proc/self/maps", "r");
        char line[512];
        int found = 0;
        while (maps && fgets(line, sizeof(line), maps)) found |= strstr(line, "winex11.so") != NULL;
        if (maps) fclose(maps);
        if (found) break;
        usleep(20000);
    }
    sleep(1);
    if (!(x = dlopen("libX11.so.6", RTLD_NOW))) return unused;
    USE(XOpenDisplay);
    USE(XCreatePixmap);
    USE(XCreateGC);
    USE(XCopyArea);
    USE(XSync);
    USE(XSetErrorHandler);
    // Wine's handler must be the first one, it knows errors that it wants to see
    XErrorHandler first = pXSetErrorHandler(NULL);
    Dl_info of = {0};
    pXSetErrorHandler(first);
    dladdr((void *)first, &of);
    fprintf(stderr, "xerror: first handler in %s\n", of.dli_fname ? of.dli_fname : "?");
    Display *d = pXOpenDisplay(NULL);
    if (!d) return unused;
    Window root = DefaultRootWindow(d);
    Pixmap thin = pXCreatePixmap(d, root, 8, 8, 1);
    GC gc = pXCreateGC(d, root, 0, NULL);
    fprintf(stderr, "xerror: now\n");
    for (int i = 0; i < 100; i++) pXCopyArea(d, thin, root, gc, 0, 0, 8, 8, 0, 0);
    pXSync(d, False);
    fprintf(stderr, "xerror: still here\n");
    return unused;
}

__attribute__((constructor)) static void start(void) {
    FILE *cmd = fopen("/proc/self/cmdline", "r");
    int found = 0;
    // Only the plugin's process
    if (cmd) {
        char all[4096];
        size_t n = fread(all, 1, sizeof(all), cmd);
        found = memmem(all, n, "yabridge-host", 13) != NULL;
        fclose(cmd);
    }
    pthread_t t;
    if (found) pthread_create(&t, NULL, run, NULL);
}
