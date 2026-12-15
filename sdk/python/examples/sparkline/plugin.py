"""A small PNG chart with no network or third-party dependencies."""

import math
import struct
import zlib

from aionema_plugin import Context, Image, Plugin

plugin = Plugin()


def chart(values):
    width, height = 600, 184
    low, high = min(values), max(values)
    step = (width - 64) / (len(values) - 1)
    ys = [round(154 - 124 * (v - low) / (high - low)) if high > low else 92 for v in values]
    rows = [bytearray(b"\xf1\xf6\xf9" * width) for _ in range(height)]

    def pixel(x, y, color):
        rows[y][3*x:3*x+3] = color

    def dot(x, y, radius, color):
        for j in range(-radius, radius+1):
            for i in range(-radius, radius+1):
                if i*i + j*j <= radius*radius:
                    pixel(x+i, y+j, color)

    for x in range(32, width - 31):
        f = (x - 32) / step
        left = min(int(f), len(values)-2)
        y = round(ys[left] + (f-left)*(ys[left+1]-ys[left]))
        for j in range(y, 155):
            pixel(x, j, b"\xc6\xe9\xe5")
        for j in (30, 92, 154):
            if x % 8 < 4:
                pixel(x, j, b"\xaa\xc3\xce")
    for i, (start, end) in enumerate(zip(ys, ys[1:])):
        ticks = max(round(step), abs(end-start))
        for t in range(ticks+1):
            dot(round(32 + step*(i+t/ticks)), round(start+(end-start)*t/ticks), 2, b"\x18\x59\x68")
    for i, y in enumerate(ys):
        x = round(32+step*i)
        dot(x, y, 7, b"\xf1\xf6\xf9")
        dot(x, y, 5, b"\xdd\x69\x42" if i == len(ys)-1 else b"\x18\x59\x68")

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag+data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    data = zlib.compress(b"".join(b"\0" + row for row in rows))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", data) + chunk(b"IEND", b"")


@plugin.command("sparkline")
def sparkline(ctx: Context) -> Image | str:
    try:
        values = [float(v) for v in ctx.text.replace(",", " ").split()]
    except ValueError:
        values = []
    if not 2 <= len(values) <= 32 or not all(math.isfinite(v) and abs(v) <= 1e12 for v in values):
        return "/sparkline 4 7 6 12 10 16"
    return Image(chart(values), caption=f"{values[0]:g} → {values[-1]:g}")
