"""Draws Rewind's icon: a round record button (white ring, dark gap, red dot).

Writes assets/icon.ico (16-256 px) and assets/icon-256.png. Only needs Python itself.
    python tools/make_icon.py
"""
import math, struct, zlib, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent / "assets"
RED, DARK, WHITE = (255, 77, 94), (20, 21, 27), (240, 240, 245)


def draw(n):
    px = bytearray()
    cov = lambda d: max(0.0, min(1.0, 0.5 - d))  # d: distance outside a circle's edge, in pixels
    for y in range(n):
        for x in range(n):
            d, r = math.hypot(x + 0.5 - n / 2, y + 0.5 - n / 2), n / 2
            col = WHITE
            for inner, edge in ((DARK, 0.62), (RED, 0.42)):
                k = cov(d - r * edge)
                col = [c + (i - c) * k for c, i in zip(col, inner)]
            px += bytes(int(c + 0.5) for c in col) + bytes([int(cov(d - r + 0.5) * 255 + 0.5)])
    return bytes(px)


def png(n, rgba):
    raw = b"".join(b"\0" + rgba[y * n * 4:(y + 1) * n * 4] for y in range(n))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def dib(n, rgba):
    head = struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    rows = b"".join(b"".join(bytes([rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]) for i in range(y * n * 4, (y + 1) * n * 4, 4)) for y in range(n - 1, -1, -1))
    return head + rows + b"\0" * (((n + 31) // 32) * 4 * n)


sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
images = [(n, png(n, draw(n)) if n == 256 else dib(n, draw(n))) for n in sizes]
out, off = struct.pack("<HHH", 0, 1, len(images)), 6 + 16 * len(images)
for n, d in images:
    out += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(d), off)
    off += len(d)
(ROOT / "icon.ico").write_bytes(out + b"".join(d for _, d in images))
(ROOT / "icon-256.png").write_bytes(images[-1][1])
# A sheet of every size, for checking by eye.
if __import__("sys").argv[1:]:
    W, H = sum(sizes) + 12 * (len(sizes) + 1), 280
    sheet = bytearray((bytes([28, 29, 32, 255]) * W) * (H // 2) + (bytes([238, 239, 242, 255]) * W) * (H - H // 2))
    x0 = 12
    for n in sizes:
        im = draw(n)
        for y0 in ([12] if n == 256 else [8, H // 2 + 6]):
            for y in range(n):
                for x in range(n):
                    r, g, b, a = im[(y * n + x) * 4:(y * n + x) * 4 + 4]
                    i = ((y0 + y) * W + x0 + x) * 4
                    if (y0 + y) < H:
                        for k, c in enumerate((r, g, b)):
                            sheet[i + k] = (c * a + sheet[i + k] * (255 - a)) // 255
        x0 += n + 12
    raw = b"".join(b"\0" + bytes(sheet[y * W * 4:(y + 1) * W * 4]) for y in range(H))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    pathlib.Path(__import__("sys").argv[1]).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
