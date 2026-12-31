#!/usr/bin/env python3
"""Let programs that are built on a new Linux also run on older ones.

usage: scripts/older-glibc.py FOLDER [VERSION, by default 2.34]

A program takes the newest form of each function that the C library offers
where it is linked, and then does not start where that form is missing. This
writes stand-ins for libc and libm into FOLDER that offer only what was there
in VERSION. They are used for linking and are never a part of the program; the
C library keeps every form of a function for good, so nothing else changes. A
function that did not exist in VERSION ends the build with its name.

Prints what the build needs in its environment. Needs a C compiler and readelf.
2.34 is the oldest: what starts a program comes from this system.
"""

import pathlib
import re
import subprocess
import sys

# Found before the file of the system, which it then reads, so that a source
# can still say first what it wants (_GNU_SOURCE).
FEATURES = """/* Without the forms of strtol and scanf that came with C23. */
#include_next <features.h>
#undef __GLIBC_USE_C2X_STRTOL
#define __GLIBC_USE_C2X_STRTOL 0
#undef __GLIBC_USE_C23_STRTOL
#define __GLIBC_USE_C23_STRTOL 0
"""


def said(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def number(version):
    return tuple(int(part) for part in version.split("."))


def symbols(library, newest):
    """Name, version, kind and size of what the library offered in `newest`."""
    forms = {}
    for line in said("readelf", "--dyn-syms", "--wide", library).splitlines():
        parts = line.split()
        if len(parts) < 8 or parts[6] == "UND" or parts[3] not in ("FUNC", "IFUNC", "OBJECT"):
            continue
        found = re.fullmatch(r"(\w+)(@@?)GLIBC_([\d.]+)", parts[7])
        if found:
            name, sign, version = found.groups()
            size = int(parts[2], 0)
            forms.setdefault(name, []).append((number(version), sign, version, parts[3], size))
    for name, all_forms in sorted(forms.items()):
        # One without `@@` is only kept for programs that have it already.
        usual = [form for form in all_forms if form[1] == "@@"]
        older = [form for form in all_forms if form[0] <= newest]
        if usual and older:
            _, _, version, kind, size = max(usual if usual[0][0] <= newest else older)
            yield name, version, kind, size


def stand_in(library, newest, folder):
    lines, versions = [], set()
    for at, (name, version, kind, size) in enumerate(symbols(library, newest)):
        versions.add(version)
        is_data = kind == "OBJECT"
        lines += [
            ".bss" if is_data else ".text",
            ".balign 32",
            f".globl own_{at}",
            f".type own_{at}, {'@object' if is_data else '@function'}",
            f".size own_{at}, {size}",
            f"own_{at}: .skip {max(size, 1) if is_data else 1}",
            f".symver own_{at}, {name}@@GLIBC_{version}",
        ]
    soname = pathlib.Path(library).name
    source, script, made = (folder / f"{soname}{end}" for end in (".s", ".map", ""))
    source.write_text("\n".join(lines) + '\n.section .note.GNU-stack,"",%progbits\n')
    ordered = sorted(versions, key=number)
    script.write_text(
        "".join(f"GLIBC_{v} {{ }};\n" for v in ordered[:-1])
        + f"GLIBC_{ordered[-1]} {{ local: own_*; }};\n"
    )
    said("cc", "-shared", "-nostdlib", f"-Wl,-soname,{soname}",
         f"-Wl,--version-script={script}", "-o", str(made), str(source))
    source.unlink()
    script.unlink()
    return made


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    folder = pathlib.Path(sys.argv[1]).resolve()
    newest = number(sys.argv[2] if len(sys.argv) == 3 else "2.34")
    if newest < (2, 34):
        sys.exit("2.34 is the oldest version that this can do")
    folder.mkdir(parents=True, exist_ok=True)
    for name in ("libc", "libm"):
        real = pathlib.Path(said("cc", f"-print-file-name={name}.so.6").strip()).resolve()
        made = stand_in(str(real), newest, folder)
        # What the linker reads is a text that names the library.
        usual = pathlib.Path(said("cc", f"-print-file-name={name}.so").strip())
        head = usual.read_bytes()
        if head.startswith(b"\x7fELF"):
            text = f'INPUT ( "{made}" )\n'
        else:
            text = re.sub(rf"\S*/{name}\.so\.6", lambda _: f'"{made}"', head.decode())
            assert str(made) in text, f"{usual} is not understood"
        (folder / f"{name}.so").write_text(text)
    headers = folder / "include"
    headers.mkdir(exist_ok=True)
    (headers / "features.h").write_text(FEATURES)
    print(f"export CFLAGS='-I{headers}'")
    print(f"export RUSTFLAGS='-L native={folder} -C link-arg=-Wl,--allow-shlib-undefined'")


if __name__ == "__main__":
    main()
