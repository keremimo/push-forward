/* fake_libusb.c -- stand in for libusb: record what real library would get. */
#define _GNU_SOURCE
#include "rec.h"

struct libusb_transfer {
    void *dev; uint8_t flags; unsigned char ep, type; unsigned int timeout;
    int status, length, actual; void *cb, *user; unsigned char *buf; int iso;
};

int            fake_quiet;   /* 1: count only. Two threads = no fixed order. */
unsigned long  fake_calls;
void          *fake_want;    /* buffer the driver sent: must be same pointer */

struct usb_args { int64_t dev, ep, len, timeout, null, same, extra[6]; };

static int answer(void) {
    static const int r[5] = { 0, 0, -7, 0, -4 };
    return r[(__atomic_add_fetch(&fake_calls, 1, __ATOMIC_SEQ_CST) - 1) % 5];
}

int libusb_bulk_transfer(void *dev, unsigned char ep, unsigned char *data, int len, int *actual, unsigned int timeout) {
    int r = answer();
    if (fake_quiet) return r;
    struct usb_args a = { (intptr_t)dev, ep, len, timeout, !data, data == fake_want, { !actual } };
    rec("bulk", &a, sizeof a);
    if (data && len > 0) rec("bulk.data", data, (size_t)len);
    if (actual) *actual = len - 1;
    return r;
}

int libusb_submit_transfer(struct libusb_transfer *t) {
    int r = answer();
    if (fake_quiet) return r;
    if (!t) { rec("submit.null", NULL, 0); return r; }
    struct usb_args a = { (intptr_t)t->dev, t->ep, t->length, t->timeout, !t->buf, t->buf == fake_want,
        { t->flags, t->type, t->status, t->actual, (intptr_t)t->cb ^ (intptr_t)t->user, t->iso } };
    rec("submit", &a, sizeof a);
    if (t->buf && t->length > 0) rec("submit.data", t->buf, (size_t)t->length);
    return r;
}
