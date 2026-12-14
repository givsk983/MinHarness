"""Check the signed APK against the files used to assemble it."""
import hashlib
from pathlib import Path
import struct
import zipfile

apk = Path("dist/MinHarness.apk")
binary = Path("target/aarch64-linux-android/release/minharness").read_bytes()
size = apk.stat().st_size
print(size, hashlib.sha256(apk.read_bytes()).hexdigest())
if size > 7864320:
    raise ValueError("APK exceeds 7.5 MiB")

if binary[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", binary, 18)[0] != 183:
    raise ValueError("Expected little-endian ELF64 AArch64")
start, = struct.unpack_from("<Q", binary, 32)
stride, count = struct.unpack_from("<HH", binary, 54)
loads = []
for index in range(count):
    kind, _, offset, addr, _, _, _, align = struct.unpack_from(
        "<II6Q", binary, start + stride * index)
    if kind == 1:
        loads.append(align)
        if align < 16384 or (addr - offset) % 16384:
            raise ValueError("Unaligned LOAD segment")
if not loads:
    raise ValueError("Missing LOAD segments")
print("LOAD alignment", loads)

with zipfile.ZipFile(apk) as archive, apk.open("rb") as stream:
    if archive.testzip() is not None:
        raise ValueError("ZIP CRC mismatch")
    for name, expected in [
        ("classes.dex", Path("android-app/build/dex/classes.dex").read_bytes()),
        ("lib/arm64-v8a/libminharness.so", binary),
    ]:
        if archive.namelist().count(name) != 1 or archive.read(name) != expected:
            raise ValueError(f"Missing, duplicate or mismatched {name}")
        info = archive.getinfo(name)
        stream.seek(info.header_offset + 26)
        offset = info.header_offset + 30 + sum(struct.unpack("<HH", stream.read(4)))
        print(name, offset, info.file_size)
        if name.endswith(".so") and (info.compress_type or offset % 16384):
            raise ValueError("Compressed or unaligned native executable")
