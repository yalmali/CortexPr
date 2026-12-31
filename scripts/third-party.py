#!/usr/bin/env python3
"""What a package of Cortex is made of, for the people who get it.

  scripts/third-party.py FOLDER PACKAGE... [-- OPTIONS OF CARGO]

writes into FOLDER:
  THIRD-PARTY.txt   every library inside the programs with its license text,
                    which most of these licenses ask for
  sbom.cdx.json     the same list for programs that look for known faults
                    (CycloneDX 1.6)
Reads only what cargo already fetched.
"""
import collections
import json
import os
import pathlib
import subprocess
import sys

NAMES = ("license", "licence", "copying", "notice", "unlicense", "copyright")


def cargo(*words):
    offline = ["--offline"] if os.environ.get("CARGO_OFFLINE") else []
    done = subprocess.run(["cargo", *words, "--locked", *offline], check=True, stdout=subprocess.PIPE)
    return done.stdout.decode()


def inside(packages, options):
    """Name and version of every library that is linked into the programs."""
    found = set()
    for package in packages:
        lines = cargo("tree", "-p", package, *options, "-e", "normal", "--prefix", "none", "-f", "{p}")
        for line in lines.splitlines():
            name, version = line.split()[:2]
            found.add((name, version.removeprefix("v")))
    return found


def texts(folder):
    found = []
    for file in sorted(folder.iterdir()):
        if file.is_file() and file.name.lower().startswith(NAMES) and file.suffix != ".rs":
            found.append(file.read_text("utf-8", "replace").strip())
    return found


def is_library(package):
    """Not a part of Cortex: from a registry, or a changed copy in `vendor`."""
    return bool(package["source"]) or "vendor" in pathlib.Path(package["manifest_path"]).parts


def main():
    words = sys.argv[1:]
    options = []
    if "--" in words:
        at = words.index("--")
        words, options = words[:at], words[at + 1 :]
    folder, packages = pathlib.Path(words[0]), words[1:]
    wanted = inside(packages, options)
    known = json.loads(cargo("metadata", "--format-version", "1"))["packages"]
    own = {p["name"] for p in known if not is_library(p)}
    libraries = [p for p in known if (p["name"], p["version"]) in wanted and is_library(p)]
    libraries.sort(key=lambda p: (p["name"], p["version"]))
    missing = wanted - {(p["name"], p["version"]) for p in known}
    if missing or not libraries:
        sys.exit(f"not known to cargo: {sorted(missing)}")

    shared = collections.OrderedDict()
    out = ["The programs of this package contain the libraries below.\n"]
    for p in libraries:
        if not (p["license"] or p["license_file"]):
            sys.exit(f"{p['name']} {p['version']} names no license")
        numbers = []
        for text in texts(pathlib.Path(p["manifest_path"]).parent):
            key = " ".join(text.split())
            numbers.append(shared.setdefault(key, (len(shared) + 1, text))[0])
        where = ", ".join(f"[{n}]" for n in numbers) or "no text in its package; MIT: see LICENSE, Apache-2.0: https://www.apache.org/licenses/LICENSE-2.0"
        about = p["repository"] or p["homepage"] or f"https://crates.io/crates/{p['name']}"
        out.append(f"{p['name']} {p['version']}: {p['license'] or 'own license'}; {where}\n  {about}")
        if not numbers and p["authors"]:
            out.append(f"  Copyright {', '.join(p['authors'])}")
    for number, text in shared.values():
        out.append(f"\n{'=' * 72}\n[{number}]\n\n{text}")
    (folder / "THIRD-PARTY.txt").write_text("\n".join(out) + "\n", "utf-8")

    parts = []
    for p in libraries:
        purl = f"pkg:cargo/{p['name']}@{p['version']}"
        part = {"type": "library", "bom-ref": purl, "name": p["name"], "version": p["version"], "purl": purl}
        if p["license"]:
            # The old way to write OR is no valid expression.
            part["licenses"] = [{"expression": p["license"].replace("/", " OR ")}]
        parts.append(part)
    version = next(p["version"] for p in known if p["name"] in own and p["name"] == packages[0])
    bom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {"component": {"type": "application", "name": packages[0], "version": version}},
        "components": parts,
    }
    (folder / "sbom.cdx.json").write_text(json.dumps(bom, indent=1) + "\n", "utf-8")


main()
