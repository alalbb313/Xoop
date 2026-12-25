"""Verify that the executable matches the architecture on its artifact."""

import struct
import sys


def verify(path, system, arch):
    with open(path, "rb") as binary:
        header = binary.read(64)
        if system == "windows":
            machine, magic = {
                "x86": (0x14C, 0x10B),
                "x86_64": (0x8664, 0x20B),
                "arm64": (0xAA64, 0x20B),
            }[arch]
            if header[:2] != b"MZ":
                raise ValueError("Missing DOS header")
            binary.seek(struct.unpack_from("<I", header, 60)[0])
            pe = binary.read(94)
            signature, cpu = struct.unpack_from("<4sH", pe)
            flags, kind = struct.unpack_from("<HH", pe, 22)
            subsystem, = struct.unpack_from("<H", pe, 92)
            if (signature, cpu, kind, flags & 0x2002, subsystem) != (
                b"PE\0\0", machine, magic, 2, 2
            ):
                raise ValueError(f"Expected a {arch} Windows GUI executable")
        elif system == "linux":
            elf_class, machine = {"x86": (1, 3), "x86_64": (2, 62), "arm64": (2, 183)}[arch]
            kind, cpu = struct.unpack_from("<HH", header, 16)
            if (header[:4] != b"\x7fELF" or header[4:6] != bytes([elf_class, 1])
                    or kind not in (2, 3) or cpu != machine):
                raise ValueError(f"Expected a {arch} Linux executable")
        else:
            raise ValueError(f"Unknown system {system}")
    print(f"Verified {path} for {system} {arch}")


if __name__ == "__main__":
    verify(*sys.argv[1:])
