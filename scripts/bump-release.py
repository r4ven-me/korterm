#!/usr/bin/env python3
"""Update tracked release metadata without changing dependency resolution."""

import re
import sys
import tomllib
from datetime import datetime, timezone
from pathlib import Path


def replace_once(pattern, replacement, text, label):
    updated, count = re.subn(pattern, replacement, text, flags=re.MULTILINE)
    if count != 1:
        raise ValueError(f"expected one {label}, found {count}")
    return updated


def bump(root, old, new):
    if not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"
                        r"(?:-(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
                        r"(?:\.(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*)?", new):
        raise ValueError(f"not a Cargo-compatible version: {new}")
    date = datetime.now(timezone.utc).date().isoformat()
    manifest = root / "Cargo.toml"
    lockfile = root / "Cargo.lock"
    changelog = root / "CHANGELOG.md"
    appstream = root / "data/me.r4ven.KorTerm.metainfo.xml"
    manpage = root / "data/korterm.1"
    cargo = manifest.read_text(encoding="utf-8")
    config = tomllib.loads(cargo)
    manifests = [manifest, *(root / member / "Cargo.toml" for member in config["workspace"]["members"])]
    names = {tomllib.loads(path.read_text(encoding="utf-8"))["package"]["name"] for path in manifests}
    lock = lockfile.read_text(encoding="utf-8").split("\n[[package]]\n")
    found = set()
    for i, block in enumerate(lock[1:], 1):
        package = tomllib.loads(block)
        name = package["name"]
        if name in names and "source" not in package:
            if package["version"] != old or name in found:
                raise ValueError(f"unexpected Cargo.lock entry for {name}")
            lock[i] = replace_once(r'^version = "[^"\n]+"$', f'version = "{new}"', block, name)
            found.add(name)
    if found != names:
        raise ValueError(f"missing workspace entries in Cargo.lock: {sorted(names - found)}")

    notes = changelog.read_text(encoding="utf-8")
    metadata = appstream.read_text(encoding="utf-8")
    if re.search(rf"^## {re.escape(new)}(?:\s|$)", notes, re.MULTILINE) or f'version="{new}"' in metadata:
        raise ValueError(f"release notes or AppStream metadata already contain {new}")
    updates = {
        manifest: replace_once(rf'(^\[workspace\.package\]\n[^\[]*?^version = "){re.escape(old)}("$)',
                               lambda m: m[1] + new + m[2], cargo, "workspace version"),
        lockfile: "\n[[package]]\n".join(lock),
        changelog: replace_once(r"^## Unreleased$", f"## Unreleased\n\n## {new}", notes, "Unreleased heading"),
        appstream: replace_once(r"^  <releases>$", f'  <releases>\n    <release version="{new}" date="{date}" />',
                                metadata, "AppStream releases element"),
        manpage: replace_once(rf'^\.TH KORTERM 1 "[^"\n]+" "KorTerm {re.escape(old)}"',
                               f'.TH KORTERM 1 "{date}" "KorTerm {new}"',
                               manpage.read_text(encoding="utf-8"), "man page version"),
    }
    for path, content in updates.items():
        path.write_text(content, encoding="utf-8")


if __name__ == "__main__":
    try:
        bump(Path(sys.argv[1]), *sys.argv[2:])
    except (OSError, ValueError, KeyError) as error:
        sys.exit(f"[release] ERROR: {error}")
