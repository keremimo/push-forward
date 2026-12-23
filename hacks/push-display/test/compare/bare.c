/* bare.c -- Push3 without libusb and libasound: hook must find libusb itself. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include "fake.h"
#include "rec.h"

#define CASE(s) rec("case", s, sizeof s - 1)

int main(void) {
    int (*bulk)(void *, unsigned char, void *, int, int *, unsigned) =
        (int (*)(void *, unsigned char, void *, int, int *, unsigned))dlsym(RTLD_DEFAULT, "libusb_bulk_transfer");
    int (*submit)(void *) = (int (*)(void *))dlsym(RTLD_DEFAULT, "libusb_submit_transfer");
    int (*input)(void *, void **) = (int (*)(void *, void **))dlsym(RTLD_DEFAULT, "snd_seq_event_input");
    if (!bulk || !submit || !input) return EXIT_SETUP;
    unsigned char d[16] = { 0xFF, 0xCC, 0xAA, 0x88 };
    int act = 5;
    void *ev = NULL;
    CASE("no libusb anywhere");
    rec_int("ret", bulk((void *)1, 1, d, 16, &act, 7));
    rec_int("ret", submit(NULL));
    rec_int("ret", input((void *)1, &ev));
    rec_int("actual", act);
    /* container: /opt/push3/lib is a link to our folder "files" */
    if (symlink("/t/libfakeusb.so", "files/libusb-1.0.so") != 0) return EXIT_SETUP;
    CASE("libusb of /opt/push3");
    rec_int("ret", bulk((void *)1, 1, d, 16, &act, 7));
    rec_int("ret", submit(NULL));
    rec_int("ret", bulk((void *)1, 3, d, 3, &act, 7));
    rec_int("ret", input((void *)1, &ev));
    rec("end", NULL, 0);
    return 0;
}
