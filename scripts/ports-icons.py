#!/usr/bin/env python3
"""Generate the Keyriven app icons for macOS (.icns) and Windows (.ico).

Pure standard-library script (no Pillow). Renders one 2048px master with
analytic signed-distance shapes, downsamples it, then packs PNG-based ICNS and
ICO containers. Deterministic: re-running yields byte-identical icons.
"""

from __future__ import annotations

import math
import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ICNS_PATH = ROOT / "apps/macos/Resources/AppIcon.icns"
ICO_PATH = ROOT / "apps/windows/src/Keyriven.App/Assets/Keyriven.ico"

MASTER = 2048
ICON_SIZES = (16, 32, 48, 64, 128, 256, 512, 1024)


def smoothstep(edge0: float, edge1: float, value: float) -> float:
    if edge0 == edge1:
        return 0.0 if value < edge0 else 1.0
    t = max(0.0, min(1.0, (value - edge0) / (edge1 - edge0)))
    return t * t * (3.0 - 2.0 * t)


def rounded_box_sdf(px: float, py: float, half: float, radius: float) -> float:
    qx = abs(px) - (half - radius)
    qy = abs(py) - (half - radius)
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    inside = min(max(qx, qy), 0.0)
    return outside + inside - radius


def capsule_sdf(px: float, py: float, ax: float, ay: float, bx: float, by: float, radius: float) -> float:
    pax, pay = px - ax, py - ay
    bax, bay = bx - ax, by - ay
    denom = bax * bax + bay * bay
    h = max(0.0, min(1.0, (pax * bax + pay * bay) / denom))
    return math.hypot(pax - bax * h, pay - bay * h) - radius


def sparkle_alpha(dx: float, dy: float, radius: float, thickness: float) -> float:
    ax, ay = abs(dx), abs(dy)
    if ax > radius or ay > radius:
        return 0.0
    arm_x = abs(dy) <= thickness * (1.0 - min(1.0, ax / radius))
    arm_y = abs(dx) <= thickness * (1.0 - min(1.0, ay / radius))
    return 1.0 if (arm_x or arm_y) else 0.0


def blend(base: tuple[float, float, float, float], top: tuple[float, float, float, float]) -> tuple[float, float, float, float]:
    sr, sg, sb, sa = top
    dr, dg, db, da = base
    out_a = sa + da * (1.0 - sa)
    if out_a <= 0.0:
        return (0.0, 0.0, 0.0, 0.0)
    out_r = (sr * sa + dr * da * (1.0 - sa)) / out_a
    out_g = (sg * sa + dg * da * (1.0 - sa)) / out_a
    out_b = (sb * sa + db * da * (1.0 - sa)) / out_a
    return (out_r, out_g, out_b, out_a)


def render_master(size: int = MASTER) -> list[list[tuple[int, int, int, int]]]:
    soft = 1.6 / size
    pixels: list[list[tuple[int, int, int, int]]] = []
    for y in range(size):
        row: list[tuple[int, int, int, int]] = []
        v = (y + 0.5) / size
        for x in range(size):
            u = (x + 0.5) / size

            # Background rounded square with a soft diagonal gradient.
            bg_alpha = 1.0 - smoothstep(-soft, soft, rounded_box_sdf(u - 0.5, v - 0.5, 0.455, 0.205))
            if bg_alpha <= 0.0:
                row.append((0, 0, 0, 0))
                continue
            t = max(0.0, min(1.0, 0.58 * u + 0.42 * v))
            r = 143.0 + (86.0 - 143.0) * t
            g = 125.0 + (68.0 - 125.0) * t
            b = 250.0 + (196.0 - 250.0) * t
            highlight = max(0.0, 1.0 - math.hypot(u - 0.28, v - 0.18) / 0.62) * 0.10
            r += (255.0 - r) * highlight
            g += (255.0 - g) * highlight
            b += (255.0 - b) * highlight
            color = (r, g, b, bg_alpha)

            # Lens fill, white ring and handle.
            lens_dx, lens_dy = u - 0.425, v - 0.425
            lens_dist = math.hypot(lens_dx, lens_dy)
            lens_fill = 1.0 - smoothstep(0.118 - soft, 0.118 + soft, lens_dist)
            color = blend(color, (255.0, 255.0, 255.0, 0.14 * lens_fill * bg_alpha))

            ring = smoothstep(0.122 - soft, 0.122 + soft, lens_dist) * (
                1.0 - smoothstep(0.200 - soft, 0.200 + soft, lens_dist)
            )
            if ring > 0.0:
                color = blend(color, (255.0, 255.0, 255.0, ring * bg_alpha))

            handle = 1.0 - smoothstep(0.050 - soft, 0.050 + soft,
                                       capsule_sdf(u, v, 0.592, 0.592, 0.765, 0.765, 0.0))
            if handle > 0.0:
                color = blend(color, (255.0, 255.0, 255.0, handle * bg_alpha))

            # Small four-point sparkle at the upper right.
            spark = sparkle_alpha(u - 0.735, v - 0.255, 0.095, 0.019)
            if spark > 0.0:
                color = blend(color, (255.0, 255.0, 255.0, spark * 0.95 * bg_alpha))

            row.append((
                max(0, min(255, int(round(color[0])))),
                max(0, min(255, int(round(color[1])))),
                max(0, min(255, int(round(color[2])))),
                max(0, min(255, int(round(color[3] * 255.0)))),
            ))
        pixels.append(row)
    return pixels


def downsample(pixels: list[list[tuple[int, int, int, int]]], target: int) -> list[list[tuple[int, int, int, int]]]:
    source = len(pixels)
    if target == source:
        return pixels
    result: list[list[tuple[int, int, int, int]]] = []
    ratio = source / target
    for ty in range(target):
        y0 = int(round(ty * ratio))
        y1 = max(y0 + 1, int(round((ty + 1) * ratio)))
        row: list[tuple[int, int, int, int]] = []
        for tx in range(target):
            x0 = int(round(tx * ratio))
            x1 = max(x0 + 1, int(round((tx + 1) * ratio)))
            alpha_sum = 0.0
            red_sum = green_sum = blue_sum = 0.0
            count = 0
            for sy in range(y0, min(y1, source)):
                source_row = pixels[sy]
                for sx in range(x0, min(x1, source)):
                    r, g, b, a = source_row[sx]
                    af = a / 255.0
                    alpha_sum += af
                    red_sum += r * af
                    green_sum += g * af
                    blue_sum += b * af
                    count += 1
            if count == 0 or alpha_sum <= 0.0:
                row.append((0, 0, 0, 0))
                continue
            row.append((
                max(0, min(255, int(round(red_sum / alpha_sum)))),
                max(0, min(255, int(round(green_sum / alpha_sum)))),
                max(0, min(255, int(round(blue_sum / alpha_sum)))),
                max(0, min(255, int(round(alpha_sum / count * 255.0)))),
            ))
        result.append(row)
    return result


def encode_png(pixels: list[list[tuple[int, int, int, int]]]) -> bytes:
    height = len(pixels)
    width = len(pixels[0])
    raw = bytearray()
    for row in pixels:
        raw.append(0)  # filter: None
        for r, g, b, a in row:
            raw.extend((r, g, b, a))

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def build_icns(pngs: dict[int, bytes]) -> bytes:
    # PNG-backed ICNS chunks understood by modern macOS.
    mapping = (
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
        (b"ic11", 32),
        (b"ic12", 64),
        (b"ic13", 256),
        (b"ic14", 512),
    )
    body = bytearray()
    for tag, size in mapping:
        data = pngs[size]
        body.extend(tag + struct.pack(">I", len(data) + 8) + data)
    return b"icns" + struct.pack(">I", len(body) + 8) + bytes(body)


def build_ico(pngs: dict[int, bytes]) -> bytes:
    sizes = (16, 32, 48, 64, 128, 256)
    header = struct.pack("<HHH", 0, 1, len(sizes))
    entries = bytearray()
    offset = 6 + 16 * len(sizes)
    payload = bytearray()
    for size in sizes:
        data = pngs[size]
        dimension = 0 if size == 256 else size
        entries.extend(struct.pack("<BBBBHHII", dimension, dimension, 0, 0, 1, 32, len(data), offset))
        payload.extend(data)
        offset += len(data)
    return header + bytes(entries) + bytes(payload)


def main() -> int:
    print(f"rendering {MASTER}px master...", flush=True)
    master = render_master(MASTER)
    pngs: dict[int, bytes] = {}
    for size in ICON_SIZES:
        pixels = downsample(master, size)
        pngs[size] = encode_png(pixels)
        print(f"  rendered {size}px ({len(pngs[size])} bytes)")

    ICNS_PATH.parent.mkdir(parents=True, exist_ok=True)
    ICO_PATH.parent.mkdir(parents=True, exist_ok=True)
    ICNS_PATH.write_bytes(build_icns(pngs))
    ICO_PATH.write_bytes(build_ico(pngs))
    print(f"wrote {ICNS_PATH.relative_to(ROOT)} ({ICNS_PATH.stat().st_size} bytes)")
    print(f"wrote {ICO_PATH.relative_to(ROOT)} ({ICO_PATH.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
