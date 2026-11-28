import struct
import subprocess
import tempfile
from pathlib import Path


def png_dimensions(path: str) -> tuple[int, int] | None:
    with open(path, "rb") as handle:
        header = handle.read(24)
    if len(header) < 24 or header[:8] != b"\x89PNG\r\n\x1a\n" or header[12:16] != b"IHDR":
        return None
    return struct.unpack(">II", header[16:24])


def png_rgb_rows(path: str) -> tuple[int, int, int, list[bytes]] | None:
    dimensions = png_dimensions(path)
    if dimensions is None:
        return None
    # ImageIO decodes PNG filters in native code. BMP supplies lossless BGR(A) rows.
    with tempfile.TemporaryDirectory() as tmp:
        bitmap = Path(tmp) / "pixels.bmp"
        result = subprocess.run(
            ["/usr/bin/sips", "-s", "format", "bmp", path, "--out", bitmap],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        if result.returncode:
            return None
        data = bitmap.read_bytes()

    if len(data) < 54 or data[:2] != b"BM":
        return None
    offset, = struct.unpack_from("<I", data, 10)
    width, signed_height, planes, bits, compression = struct.unpack_from("<iiHHI", data, 18)
    height = abs(signed_height)
    if (width, height) != dimensions or planes != 1 or bits not in (24, 32):
        return None
    if compression == 3:
        if struct.unpack_from("<III", data, 54) != (0xFF0000, 0xFF00, 0xFF):
            return None
    elif compression != 0:
        return None

    channels = bits // 8
    stride = (width * channels + 3) & ~3
    if offset + stride * height > len(data):
        return None
    rows = []
    for index in range(height):
        start = offset + (index if signed_height < 0 else height - 1 - index) * stride
        row = bytearray(data[start:start + width * channels])
        row[0::channels], row[2::channels] = row[2::channels], row[0::channels]
        rows.append(bytes(row))
    return width, height, channels, rows
