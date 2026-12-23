/* compare.c -- two result folders. Print first difference: scene, case, offset, both values. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rec.h"

struct data { unsigned char *p; size_t n; int there; };

static struct data load(const char *dir, const char *scene, const char *name) {
    char path[1024];
    struct data d = { NULL, 0, 0 };
    snprintf(path, sizeof path, "%s/%s/%s", dir, scene, name);
    FILE *f = fopen(path, "rb");
    if (!f) return d;
    fseek(f, 0, SEEK_END);
    d.n = (size_t)ftell(f);
    rewind(f);
    d.p = malloc(d.n + 1);
    if (!d.p || fread(d.p, 1, d.n, f) != d.n) { perror(path); exit(2); }
    d.p[d.n] = 0;
    d.there = 1;
    fclose(f);
    return d;
}

static size_t first(const unsigned char *a, const unsigned char *b, size_t n) {
    size_t i = 0;
    while (i < n && a[i] == b[i]) i++;
    return i;
}

static void value(const char *who, const unsigned char *p, size_t n, size_t at, int numbers) {
    printf("  %s:", who);
    if (at >= n) { printf(" (ends at %zu)\n", n); return; }
    if (numbers && n % 8 == 0) { int64_t v; memcpy(&v, p + at / 8 * 8, 8); printf(" number %zu is %lld;", at / 8, (long long)v); }
    printf(" bytes");
    for (size_t i = at; i < n && i < at + 8; i++) printf(" %02x", p[i]);
    printf("\n");
}

static int next(const struct data *d, size_t *at, struct rec_head *h, const unsigned char **body) {
    if (*at + sizeof *h > d->n) return 0;
    memcpy(h, d->p + *at, sizeof *h);
    *body = d->p + *at + sizeof *h;
    if (*at + sizeof *h + h->len > d->n) return 0;
    *at += sizeof *h + h->len;
    return 1;
}

/* 0 same. Case name = last "case" record. */
static int cmp_rec(const char *scene, const struct data *a, const struct data *b) {
    char name[160] = "start";
    size_t ia = 0, ib = 0, in_case = 0;
    for (;;) {
        struct rec_head ha, hb;
        const unsigned char *pa, *pb;
        int ga = next(a, &ia, &ha, &pa), gb = next(b, &ib, &hb, &pb);
        if (!ga && !gb) return 0;
        if (ga != gb) {
            printf("DIFFERENT: %s: case \"%s\": %s stops here, record %zu; the other goes on with \"%s\"\n",
                   scene, name, ga ? "B" : "A", in_case, ga ? ha.tag : hb.tag);
            return 1;
        }
        size_t n = ha.len < hb.len ? ha.len : hb.len, at = first(pa, pb, n);
        if (strcmp(ha.tag, hb.tag) != 0) {
            printf("DIFFERENT: %s: case \"%s\", record %zu: A \"%s\", B \"%s\"\n", scene, name, in_case, ha.tag, hb.tag);
            return 1;
        }
        if (at < n || ha.len != hb.len) {
            printf("DIFFERENT: %s: case \"%s\", record %zu \"%s\", offset %zu\n", scene, name, in_case, ha.tag, at);
            /* these hold raw bytes, the rest are 64 bit numbers */
            int raw = strchr(ha.tag, '.') || !strcmp(ha.tag, "mirror") || !strcmp(ha.tag, "framebuf") || !strcmp(ha.tag, "midiflt")
                   || !strcmp(ha.tag, "content") || !strcmp(ha.tag, "name") || (!strcmp(ha.tag, "event") && at >= 16);
            value("A", pa, ha.len, at, !raw);
            value("B", pb, hb.len, at, !raw);
            return 1;
        }
        in_case++;
        if (strcmp(ha.tag, "case") == 0) { snprintf(name, sizeof name, "%.*s", (int)ha.len, pa); in_case = 0; }
    }
}

static int is_text(const char *f) { return strstr(f, "log") || strcmp(f, "list") == 0; }

static int cmp_file(const char *scene, const char *f, const struct data *a, const struct data *b) {
    if (a->there != b->there) { printf("DIFFERENT: %s: file %s only in %s\n", scene, f, a->there ? "A" : "B"); return 1; }
    size_t n = a->n < b->n ? a->n : b->n, at = first(a->p, b->p, n);
    if (at == n && a->n == b->n) return 0;
    printf("DIFFERENT: %s: file %s, offset %zu\n", scene, f, at);
    if (is_text(f)) {
        size_t s = at;
        while (s && a->p[s - 1] != '\n') s--;
        printf("  A: %.*s\n", (int)strcspn((char *)a->p + s, "\n"), a->p + s);
        printf("  B: %.*s\n", (int)strcspn((char *)b->p + s, "\n"), b->p + s);
    } else { value("A", a->p, a->n, at, 0); value("B", b->p, b->n, at, 0); }
    return 1;
}

static int last_case(const char *who, const char *scene, const struct data *d, const struct data *st) {
    char name[160] = "start";
    size_t at = 0;
    struct rec_head h;
    const unsigned char *p;
    int end = 0;
    while (next(d, &at, &h, &p)) {
        if (strcmp(h.tag, "case") == 0) snprintf(name, sizeof name, "%.*s", (int)h.len, p);
        end = strcmp(h.tag, "end") == 0;
    }
    if (end && st->there && strcmp((char *)st->p, "exit 0\n") == 0) return 0;
    printf("DIFFERENT: %s: case \"%s\": %s did not finish: %s", scene, name, who, st->there ? (char *)st->p : "no status\n");
    return 1;
}

static int scene_bad(const char *da, const char *db, const char *s) {
    struct data ra = load(da, s, "rec"), rb = load(db, s, "rec"), sa = load(da, s, "status"), sb = load(db, s, "status");
    /* order: crash or hang (also when both do), then records, then files */
    int fa = strcmp(sa.there ? (char *)sa.p : "", "exit 0\n"), fb = strcmp(sb.there ? (char *)sb.p : "", "exit 0\n");
    if (fa || fb) {
        last_case("A", s, &ra, &sa);
        last_case("B", s, &rb, &sb);
        return 1;
    }
    if (cmp_rec(s, &ra, &rb) || last_case("A", s, &ra, &sa) || last_case("B", s, &rb, &sb)) return 1;
    struct data la = load(da, s, "list"), lb = load(db, s, "list");
    if (!la.there) { printf("DIFFERENT: %s: no file list\n", s); return 1; }
    /* content first: it say more than another size. Then the list: names, modes, owners. */
    struct data whole = load(da, s, "list");
    for (char *l = strtok((char *)la.p, "\n"); l; l = strtok(NULL, "\n")) {
        char *f = strchr(l, ' ');   /* "f mode uid size name" */
        if (l[0] != 'f' || !f || !(f = strrchr(l, ' '))) continue;
        struct data a = load(da, s, f + 1), b = load(db, s, f + 1);
        int bad = cmp_file(s, f + 1, &a, &b);
        free(a.p); free(b.p);
        if (bad) return 1;
    }
    free(ra.p); free(rb.p);
    return cmp_file(s, "list", &whole, &lb);
}

int main(int argc, char **argv) {
    char s[64], also[2048] = "";
    int n = 0, bad = 0;
    if (argc != 4) return 2;   /* A, B, "same" when both are one file */
    struct data l = load(argv[1], ".", "scenes");
    if (!l.there) { puts("no result"); return 2; }
    for (char *p = (char *)l.p; sscanf(p, "%63s", s) == 1; p += strcspn(p, "\n") + 1) {
        n++;
        if (bad) {   /* only first one in full, then names */
            fflush(stdout);
            FILE *keep = freopen("/dev/null", "w", stdout);
            if (keep && scene_bad(argv[1], argv[2], s)) { strcat(also, " "); strcat(also, s); bad++; }
        } else bad = scene_bad(argv[1], argv[2], s);
        if (!*(p + strcspn(p, "\n"))) break;
    }
    if (also[0]) fprintf(stderr, "Also different:%s\n", also);
    if (!bad && !strcmp(argv[3], "same")) printf("PASS: %d scenes. SAME FILE: this only checks the test itself\n", n);
    else if (!bad) printf("PASS: %d scenes, both hooks behave the same\n", n);
    return bad ? 1 : 0;
}
