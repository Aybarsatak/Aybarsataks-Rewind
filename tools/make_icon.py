"""Draws Rewind's icon (a record dot with a rewind arrow on a vermilion tile).

Writes assets/icon.ico (16-256 px) and assets/icon-256.png. Only needs Python itself.
    python tools/make_icon.py
"""
import math, struct, zlib, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent / "assets"
TILE_TOP, TILE_BOTTOM, INK = (255, 96, 56), (236, 58, 30), (255, 255, 255)


def tri(px, py, pts):
    """Signed distance to a convex polygon (negative inside)."""
    inside, best = True, 1e9
    for i in range(len(pts)):
        (ax, ay), (bx, by) = pts[i], pts[(i + 1) % len(pts)]
        ex, ey, wx, wy = bx - ax, by - ay, px - ax, py - ay
        t = max(0, min(1, (wx * ex + wy * ey) / (ex * ex + ey * ey)))
        best = min(best, math.hypot(wx - ex * t, wy - ey * t))
        if ex * wy - ey * wx > 0:
            inside = False
    return -best if inside else best


def rbox(px, py, half, r):
    qx, qy = abs(px - 0.5) - half + r, abs(py - 0.5) - half + r
    return math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r


def draw(n):
    small = n <= 24
    margin = 0.0 if n <= 32 else 0.03
    arrow = [(0.13, 0.5), (0.47, 0.80), (0.47, 0.20)] if small else [(0.165, 0.5), (0.465, 0.755), (0.465, 0.245)]
    cx, cr = (0.70, 0.175) if small else (0.68, 0.155)
    px = bytearray()
    aa = 1.0 / n
    cov = lambda d: max(0.0, min(1.0, 0.5 - d / aa))
    for y in range(n):
        for x in range(n):
            u, v = (x + 0.5) / n, (y + 0.5) / n
            a = cov(rbox(u, v, 0.5 - margin, 0.10))
            ink = max(cov(tri(u, v, arrow)), cov(math.hypot(u - cx, v - 0.5) - cr))
            col = [t + (b - t) * v for t, b in zip(TILE_TOP, TILE_BOTTOM)]
            col = [c + (i - c) * ink for c, i in zip(col, INK)]
            px += bytes(int(c + 0.5) for c in col) + bytes([int(a * 255 + 0.5)])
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
