#!/usr/bin/env python3
"""Generate the Keyriven app icons for macOS (.icns) and Windows (.ico).

Rasterizes the vector master `apps/desktop/data/keyriven.svg` at every icon
size, then packs PNG-based ICNS and ICO containers. The master is rendered
with librsvg + cairo through Python's standard-library `ctypes` bindings (no
third-party Python packages needed when librsvg and cairo are installed);
`cairosvg` and the `rsvg-convert` CLI are supported as fallbacks. Rendering
each size directly from the vector keeps the 16 px icon crisp and preserves
the transparent rounded tile corners. Re-running yields byte-identical icons
for the same SVG and librsvg/cairo versions.
"""

from __future__ import annotations

import ctypes
import ctypes.util
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SVG_PATH = ROOT / "apps/desktop/data/keyriven.svg"
ICNS_PATH = ROOT / "apps/macos/Resources/AppIcon.icns"
ICO_PATH = ROOT / "apps/windows/src/Keyriven.App/Assets/Keyriven.ico"

ICON_SIZES = (16, 32, 48, 64, 128, 256, 512, 1024)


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


class _RsvgRectangle(ctypes.Structure):
    _fields_ = [
        ("x", ctypes.c_double),
        ("y", ctypes.c_double),
        ("width", ctypes.c_double),
        ("height", ctypes.c_double),
    ]


class _GError(ctypes.Structure):
    _fields_ = [
        ("domain", ctypes.c_uint32),
        ("code", ctypes.c_int),
        ("message", ctypes.c_char_p),
    ]


class _LibrsvgCairo:
    """Minimal ctypes binding for librsvg's Cairo renderer."""

    def __init__(self) -> None:
        rsvg_name = ctypes.util.find_library("rsvg-2")
        cairo_name = ctypes.util.find_library("cairo")
        if not rsvg_name or not cairo_name:
            raise OSError("librsvg-2 and cairo shared libraries were not found")
        self.rsvg = ctypes.CDLL(rsvg_name)
        self.cairo = ctypes.CDLL(cairo_name)
        self.rsvg.rsvg_handle_new_from_file.argtypes = [ctypes.c_char_p, ctypes.POINTER(ctypes.c_void_p)]
        self.rsvg.rsvg_handle_new_from_file.restype = ctypes.c_void_p
        self.rsvg.rsvg_handle_render_document.argtypes = [
            ctypes.c_void_p,
            ctypes.c_void_p,
            ctypes.POINTER(_RsvgRectangle),
            ctypes.POINTER(ctypes.c_void_p),
        ]
        self.rsvg.rsvg_handle_render_document.restype = ctypes.c_int
        self.cairo.cairo_image_surface_create.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_int]
        self.cairo.cairo_image_surface_create.restype = ctypes.c_void_p
        self.cairo.cairo_create.argtypes = [ctypes.c_void_p]
        self.cairo.cairo_create.restype = ctypes.c_void_p
        self.cairo.cairo_surface_flush.argtypes = [ctypes.c_void_p]
        self.cairo.cairo_image_surface_get_data.argtypes = [ctypes.c_void_p]
        self.cairo.cairo_image_surface_get_data.restype = ctypes.c_void_p
        self.cairo.cairo_image_surface_get_stride.argtypes = [ctypes.c_void_p]
        self.cairo.cairo_image_surface_get_stride.restype = ctypes.c_int
        self.cairo.cairo_destroy.argtypes = [ctypes.c_void_p]
        self.cairo.cairo_surface_destroy.argtypes = [ctypes.c_void_p]

    @staticmethod
    def _error_message(error: ctypes.c_void_p) -> str:
        if not error.value:
            return "unknown error"
        return ctypes.cast(error, ctypes.POINTER(_GError)).contents.message.decode("utf-8", "replace")

    def render(self, svg_path: Path, size: int) -> list[list[tuple[int, int, int, int]]]:
        error = ctypes.c_void_p()
        handle = self.rsvg.rsvg_handle_new_from_file(str(svg_path).encode(), ctypes.byref(error))
        if not handle:
            raise RuntimeError(f"librsvg could not load {svg_path}: {self._error_message(error)}")
        surface = self.cairo.cairo_image_surface_create(0, size, size)  # CAIRO_FORMAT_ARGB32
        if not surface:
            raise RuntimeError("cairo could not allocate an image surface")
        context = self.cairo.cairo_create(surface)
        viewport = _RsvgRectangle(0.0, 0.0, float(size), float(size))
        try:
            ok = self.rsvg.rsvg_handle_render_document(handle, context, ctypes.byref(viewport), ctypes.byref(error))
            if not ok:
                raise RuntimeError(f"librsvg could not render {svg_path}: {self._error_message(error)}")
            self.cairo.cairo_surface_flush(surface)
            stride = self.cairo.cairo_image_surface_get_stride(surface)
            data = self.cairo.cairo_image_surface_get_data(surface)
            raw = ctypes.string_at(data, stride * size)
        finally:
            self.cairo.cairo_destroy(context)
            self.cairo.cairo_surface_destroy(surface)
            if handle:
                # rsvg_handle_new_from_file returns a GObject; release it directly.
                gobject_name = ctypes.util.find_library("gobject-2.0")
                if gobject_name:
                    gobject = ctypes.CDLL(gobject_name)
                    gobject.g_object_unref.argtypes = [ctypes.c_void_p]
                    gobject.g_object_unref(handle)
        rows: list[list[tuple[int, int, int, int]]] = []
        for y in range(size):
            offset = y * stride
            row: list[tuple[int, int, int, int]] = []
            for x in range(size):
                b, g, r, a = raw[offset + 4 * x : offset + 4 * x + 4]
                if a == 0:
                    row.append((0, 0, 0, 0))
                elif a == 255:
                    row.append((r, g, b, 255))
                else:
                    row.append((
                        min(255, int(round(r * 255.0 / a))),
                        min(255, int(round(g * 255.0 / a))),
                        min(255, int(round(b * 255.0 / a))),
                        a,
                    ))
            rows.append(row)
        return rows


def _render_with_cairosvg(svg_path: Path, size: int) -> bytes:
    import cairosvg  # type: ignore

    return cairosvg.svg2png(url=str(svg_path), output_width=size, output_height=size)


def _render_with_cli(svg_path: Path, size: int) -> bytes:
    rsvg_convert = shutil.which("rsvg-convert")
    if not rsvg_convert:
        raise OSError("rsvg-convert was not found")
    with tempfile.NamedTemporaryFile(suffix=".png") as tmp:
        subprocess.run(
            [rsvg_convert, "--width", str(size), "--height", str(size), "--output", tmp.name, str(svg_path)],
            check=True,
        )
        return Path(tmp.name).read_bytes()


def render_pngs(svg_path: Path, sizes: tuple[int, ...] = ICON_SIZES) -> dict[int, bytes]:
    try:
        backend = _LibrsvgCairo()
    except OSError:
        backend = None
    if backend is not None:
        return {size: encode_png(backend.render(svg_path, size)) for size in sizes}
    try:
        return {size: _render_with_cairosvg(svg_path, size) for size in sizes}
    except (ImportError, OSError):
        pass
    try:
        return {size: _render_with_cli(svg_path, size) for size in sizes}
    except (OSError, subprocess.CalledProcessError) as exc:
        raise SystemExit(
            "error: rendering keyriven.svg needs librsvg + cairo (Python ctypes), "
            "the cairosvg module, or the rsvg-convert CLI"
        ) from exc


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
    if not SVG_PATH.is_file():
        print(f"error: missing vector source {SVG_PATH}", file=sys.stderr)
        return 1
    print(f"rendering icon sizes from {SVG_PATH.relative_to(ROOT)}...", flush=True)
    pngs = render_pngs(SVG_PATH)
    for size in ICON_SIZES:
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
