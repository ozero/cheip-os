#!/usr/bin/env python3
"""Make a fresh pmbootstrap clone read an APKINDEX with a doubled list.

On 23/12 Alpine edge published ocaml-compiler-libs with two "p:" (provides)
lines in one block. pmbootstrap refused the whole index and every image and
OTA build stopped, for a package Cheip OS does not even use. The two lists
are joined instead; any other doubled key is still an error. Nothing to do
(and no failure) once pmbootstrap changes that code itself.

Usage: patch_pmbootstrap.py <pmbootstrap folder>
"""
import pathlib
import sys

OLD = '                raise RuntimeError(f"Key {key} specified twice in block: {ret}")\n'
NEW = (
    '                if line[0] in "pD":\n'
    '                    ret[key] = f"{ret[key]} {line[2:]}".strip()\n'
    '                    continue\n'
) + OLD

f = pathlib.Path(sys.argv[1]) / "pmb/core/apk_package.py"
s = f.read_text() if f.exists() else ""
if NEW in s:
    print("pmbootstrap: already patched")
elif s.count(OLD) == 1:
    f.write_text(s.replace(OLD, NEW))
    print("pmbootstrap: doubled provides/depends lists are joined")
else:
    print("::warning::pmbootstrap changed its APKINDEX reader, tools/patch_pmbootstrap.py did nothing")
