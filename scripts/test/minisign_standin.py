#!/usr/bin/env python3
"""Stand-in for minisign in sign_test.sh, where the real one is not installed. Only what the test and sign-release.sh
use, and only keys without a password:

    minisign -G -E -W -p PUB -s KEY
    minisign -E -S -m FILE -x SIGNATURE     key: $MINISIGN_CONFIG_DIR/minisign.key
    minisign -S -s KEY -m FILE -x SIGNATURE

Ed25519 as in RFC 8032. Slow, and others can measure its time: for tests only."""
import getopt
import os
import sys
from base64 import b64decode, b64encode
from hashlib import blake2b, sha512

P = 2**255 - 19
Q = 2**252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, P - 2, P) % P


def add(a, b):
    """Points as X, Y, Z, T with x = X/Z, y = Y/Z, xy = T/Z."""
    A, B = (a[1] - a[0]) * (b[1] - b[0]) % P, (a[1] + a[0]) * (b[1] + b[0]) % P
    C, E = 2 * a[3] * b[3] * D % P, 2 * a[2] * b[2] % P
    e, f, g, h = B - A, E - C, E + C, B + A
    return e * f % P, g * h % P, f * g % P, e * h % P


def times(n, a):
    out = (0, 1, 1, 0)
    while n:
        if n & 1:
            out = add(out, a)
        a, n = add(a, a), n >> 1
    return out


Y = 4 * pow(5, P - 2, P) % P
X = 15112221349535400772501151409588531511454012693041857206046113283949847762202
BASE = X, Y, 1, X * Y % P


def packed(a):
    z = pow(a[2], P - 2, P)
    return (a[1] * z % P | (a[0] * z % P & 1) << 255).to_bytes(32, "little")


def number(*b):
    return int.from_bytes(sha512(b"".join(b)).digest(), "little") % Q


def split(seed):
    h = sha512(seed).digest()
    return int.from_bytes(h[:32], "little") & (1 << 254) - 8 | 1 << 254, h[32:]


def public(seed):
    return packed(times(split(seed)[0], BASE))


def sign(secret, text):
    """secret: seed and public key, 64 bytes."""
    a, prefix = split(secret[:32])
    r = number(prefix, text)
    R = packed(times(r, BASE))
    return R + ((r + number(R, secret[32:], text) * a) % Q).to_bytes(32, "little")


def write(path, *lines):
    with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
        f.write("".join(line + "\n" for line in lines))


def text(*b):
    return b64encode(b"".join(b)).decode()


def main():
    o = dict(getopt.getopt(sys.argv[1:], "GSEWp:s:m:x:")[0])
    if "-G" in o and "-E" in o:
        seed, id_ = os.urandom(32), os.urandom(8)
        pub = public(seed)
        # kind, no password, kind of checksum, salt and limits of the password
        secret = b"Ed" + b"\0\0" + b"B2" + bytes(32 + 8 + 8) + id_ + seed + pub
        write(o["-s"], "untrusted comment: x", text(secret, blake2b(b"Ed" + id_ + seed + pub, digest_size=32).digest()))
        write(o["-p"], "untrusted comment: x", text(b"Ed", id_, pub))
        return
    if "-S" not in o:
        sys.exit("stand-in: not known")
    if "-E" in o and "-s" in o:
        sys.exit("-E can only be used with -G, or with -S, -R and -C without -s")  # as the real one
    if "-E" not in o and "-s" not in o:
        sys.exit("stand-in: no SLH-DSA")
    with open(o.get("-s") or os.environ["MINISIGN_CONFIG_DIR"] + "/minisign.key") as f:
        key = b64decode(f.read().split("\n")[1])
    if len(key) != 158 or key[:4] != b"Ed\0\0":
        sys.exit("stand-in: not a key without a password")
    id_, secret = key[54:62], key[62:126]
    with open(o["-m"], "rb") as f:
        s = sign(secret, blake2b(f.read()).digest())
    comment = "timestamp:0"
    write(o["-x"], "untrusted comment: x", text(b"ED", id_, s), "trusted comment: " + comment, text(sign(secret, s + comment.encode())))


main()
