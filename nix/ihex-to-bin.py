#!/usr/bin/env python3
"""Convert an Intel HEX file to the binary it encodes (data, segment and
linear address records), as the kernel's firmware/Makefile does."""
import sys

data = bytearray()
base = 0
with open(sys.argv[1]) as source:
    for line in source:
        line = line.strip()
        if not line.startswith(":"):
            continue
        record = bytes.fromhex(line[1:])
        if sum(record) & 0xFF:
            raise SystemExit(f"{sys.argv[1]}: bad record checksum")
        length, address, kind = record[0], int.from_bytes(record[1:3], "big"), record[3]
        payload = record[4 : 4 + length]
        if kind == 0:
            start = base + address
            if len(data) < start + length:
                data.extend(bytes(start + length - len(data)))
            data[start : start + length] = payload
        elif kind == 1:
            break
        elif kind == 2:
            base = int.from_bytes(payload, "big") << 4
        elif kind == 4:
            base = int.from_bytes(payload, "big") << 16
with open(sys.argv[2], "wb") as output:
    output.write(data)
