"""disk.py DEVICE SIZE: a disk with a memory that a power cut empties, on /dev/nbdN.

What is written lies in that memory until a flush, or goes through it (FUA). Commands on stdin, one line,
answered with one: "cut FILE" writes what a cut right now would leave, "count" says how many flushes came,
"end" ends it. Answers "ready" first.
"""
import fcntl
import os
import socket
import struct
import sys
import threading

device, size = sys.argv[1], int(sys.argv[2])
safe, memory, flushes, lock = bytearray(size), {}, 0, threading.Lock()
BLOCK = 4096


def need(s, n):
    data = b""
    while len(data) < n:
        more = s.recv(n - len(data))
        if not more:
            sys.exit()
        data += more
    return data


def flush():
    for at, data in memory.items():
        safe[at:at + BLOCK] = data
    memory.clear()


def serve(s):
    global flushes
    while True:
        magic, flags, what, handle, at, n = struct.unpack(">IHH8sQI", need(s, 28))
        out = b""
        if what == 1:
            data = need(s, n)
        elif what == 2:
            return s.shutdown(socket.SHUT_RDWR)  # else the kernel waits for more
        with lock:
            blocks = range(at, at + n, BLOCK)
            if what == 0:
                out = b"".join(bytes(memory.get(b) or safe[b:b + BLOCK]) for b in blocks)
            elif what == 1:
                for b in blocks:
                    piece = data[b - at:b - at + BLOCK]
                    if flags & 1:  # FUA: only this one is safe
                        memory.pop(b, None)
                        safe[b:b + BLOCK] = piece
                    else:
                        memory[b] = piece
            elif what == 3:
                flushes += 1
                flush()
        s.sendall(struct.pack(">II8s", 0x67446698, 0, handle) + out)


ours, kernels = socket.socketpair()
disk = os.open(device, os.O_RDWR)
for what, value in (0xAB01, BLOCK), (0xAB07, size // BLOCK), (0xAB0A, 1 | 4 | 8), (0xAB00, kernels.fileno()):
    fcntl.ioctl(disk, what, value)
threading.Thread(target=serve, args=(ours,), daemon=True).start()
if os.fork() == 0:  # this ioctl comes back at the end of the disk, and holds Python
    ours.close()
    fcntl.ioctl(disk, 0xAB03)
    os._exit(0)
print("ready", flush=True)
for line in sys.stdin:
    what, _, name = line.strip().partition(" ")
    if what == "end":
        break
    with lock:
        said = flushes
        if what == "cut":
            with open(name, "wb") as f:
                f.write(safe)
    print(said, flush=True)
fcntl.ioctl(disk, 0xAB08)
os.wait()
print("over", flush=True)
