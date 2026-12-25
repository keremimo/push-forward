#!/usr/bin/env python3
"""Draws the two pictures of the Windows setup: a display and pads. Run: python3 installer/window/icons/setup.py"""
import os
import struct

HERE = os.path.dirname(os.path.abspath(__file__))
WHITE, GROUND, SCREEN, LIT, DONE, OFF = "ffffff", "cfcfcb", "000000", "ffd21f", "18a558", "b6b6b2"


def draw(name, width, height, ground, boxes):
    rows = [[ground] * width for _ in range(height)]
    for x, y, w, h, color in boxes:
        for row in rows[y : y + h]:
            row[x : x + w] = [color] * w
    pad = b"\0" * (-width * 3 % 4)
    body = b"".join(b"".join(bytes.fromhex(c)[::-1] for c in row) + pad for row in reversed(rows))
    head = struct.pack("<2sIHHI", b"BM", 54 + len(body), 0, 0, 54)
    head += struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, 0, len(body), 2835, 2835, 0, 0)
    with open(os.path.join(HERE, name), "wb") as f:
        f.write(head + body)


def pads(x, y, size, gap, columns, rows):
    lit = {(rows - 1, 1), (rows - 2, 2)}
    return [
        (x + c * (size + gap), y + r * (size + gap), size, size, LIT if (r, c) in lit else DONE if r % 2 else OFF)
        for r in range(rows)
        for c in range(columns)
    ]


draw("setup-head.bmp", 150, 57, WHITE, [(98, 8, 42, 14, SCREEN)] + pads(98, 25, 9, 2, 4, 2))
draw("setup-side.bmp", 164, 314, GROUND, [(16, 20, 132, 60, SCREEN)] + pads(16, 92, 30, 4, 4, 6))
