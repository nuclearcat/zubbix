#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
# Author: Denys Fedoryshchenko <denys.f@collabora.com>

"""Install a narrow allowlist of build products, directly or in a local .deb."""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

APP = "org.zubbix.Zubbix"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
BINARY = TARGET / "release/zubbix"
PACKAGE = tomllib.loads(Path("Cargo.toml").read_text())["package"]
VERSION = PACKAGE["version"]
SCREENSHOTS = [Path("docs/screenshots") / name for name in (
    "overview-light.png", "overview-dark.png", "compact-light.png", "compact-dark.png",
    "tray-light.png", "tray-dark.png", "setup.png", "preferences.png", "problem-filter.png", "REUSE.toml",
)]


def desktop_exec(executable):
    # Desktop files apply string escapes before interpreting Exec field codes.
    quoted = re.sub(r'(["`$\\])', r'\\\1', executable).replace("%", "%%")
    return '"' + quoted.replace("\\", "\\\\") + '"'


def install(prefix, destdir="", remove=False):
    prefix = Path(prefix)
    if not prefix.is_absolute() or any(ord(c) < 32 for c in str(prefix)):
        raise SystemExit("Use an absolute installation prefix without control characters.")
    root = Path(destdir) / prefix.relative_to("/") if destdir else prefix
    exe = str(prefix / "bin/zubbix")
    desktop = Path(f"data/{APP}.desktop").read_text()
    desktop = desktop.replace("Exec=zubbix", "Exec=" + desktop_exec(exe))
    service = f"[D-BUS Service]\nName={APP}\nExec={shlex.quote(exe)} --gapplication-service\n"
    files = {
        "bin/zubbix": BINARY,
        f"share/applications/{APP}.desktop": desktop.encode(),
        f"share/dbus-1/services/{APP}.service": service.encode(),
        f"share/icons/hicolor/scalable/apps/{APP}.svg": Path(f"data/{APP}.svg"),
        "share/man/man1/zubbix.1.gz": gzip.compress(Path("data/zubbix.1").read_bytes(), mtime=0),
    }
    for name, source in files.items():
        path = root / name
        if remove:
            path.unlink(missing_ok=True)
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        # Publish by rename. Updating a currently running executable is safe.
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
            if isinstance(source, bytes):
                out.write(source)
            else:
                with source.open("rb") as src:
                    shutil.copyfileobj(src, out)
            os.fchmod(out.fileno(), 0o755 if name.startswith("bin/") else 0o644)
        os.replace(out.name, path)


def output(*cmd, cwd=None):
    return subprocess.check_output(cmd, cwd=cwd, text=True).strip()


def checksum(path):
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    path.with_name(path.name + ".sha256").write_text(f"{digest}  {path.name}\n")


def source():
    """Make a reproducible source archive without including local settings or build files."""
    root = f"zubbix-{VERSION}"
    paths = [Path(name) for name in [
        ".gitignore", "Cargo.toml", "Cargo.lock", "build.rs", "Makefile", "README.md", "LICENSE",
        ".github/workflows/debs.yml", "scripts/package.py", "data/copyright",
        "data/changelog", "data/zubbix.1",
        f"data/{APP}.desktop", f"data/{APP}.svg", "data/style.css", "data/tray.xml",
        "data/resources.xml",
    ]]
    paths.extend(Path("src").rglob("*.rs"))
    paths.extend(Path("data").glob("*.ui"))
    paths.extend(SCREENSHOTS)
    buf = io.BytesIO()
    with tarfile.open(mode="w", fileobj=buf) as archive:
        for path in sorted(paths):
            if path.is_symlink() or not path.is_file():
                raise SystemExit(f"Expected a regular file at {path}")
            info = tarfile.TarInfo(f"{root}/{path}")
            info.size = path.stat().st_size
            with path.open("rb") as stream:
                archive.addfile(info, stream)
    target = Path("dist") / f"{root}-source.tar.gz"
    target.parent.mkdir(exist_ok=True)
    target.write_bytes(gzip.compress(buf.getvalue(), mtime=0))
    checksum(target)
    print(target)


def dependencies(stage, arch):
    # dpkg-shlibdeps only sees C symbols, so also enforce GtkBuilder requirements.
    deps = output("dpkg-shlibdeps", "-O", "debian/zubbix/usr/bin/zubbix", cwd=stage)
    deps = deps.removeprefix("shlibs:Depends=")
    result = ["ca-certificates"]
    for dependency in deps.split(", "):
        name, _, constraint = dependency.partition(" ")
        floor = {"libadwaita-1-0": "1.2", "libgtk-4-1": "4.8", "libglib2.0-0": "2.70",
                 "libglib2.0-0t64": "2.70"}.get(name)
        if floor:
            match = re.fullmatch(r"\(>= ([^)]+)\)", constraint)
            if not match or subprocess.call(["dpkg", "--compare-versions", match[1], "lt", floor]) == 0:
                constraint = f"(>= {floor})"
            dependency = f"{name} {constraint}"
            if name == "libglib2.0-0t64" and arch in {"amd64", "arm64"}:
                # On 64-bit Linux the pre- and post-time64 ABIs are identical.
                dependency += f" | libglib2.0-0 {constraint}"
        result.append(dependency)
    return ", ".join(result)


def notices():
    """Collect the license files for the locked native dependency graph."""
    host = re.search(r"^host: (.+)$", output("rustc", "-vV"), re.M)[1]
    metadata = json.loads(output("cargo", "metadata", "--offline", "--locked",
                                 "--format-version", "1", "--filter-platform", host))
    dependencies = {item["id"]: item["deps"] for item in metadata["resolve"]["nodes"]}
    packages = {item["id"]: item for item in metadata["packages"]}
    root = metadata["resolve"]["root"]
    pending, visited = [root], set()
    while pending:
        current = pending.pop()
        if current in visited:
            continue
        visited.add(current)
        for entry in dependencies[current]:
            if any(kind["kind"] is None for kind in entry["dep_kinds"]):
                pending.append(entry["pkg"])

    grouped = {}
    for identifier in sorted(visited - {root}):
        package = packages[identifier]
        folder = Path(package["manifest_path"]).parent
        item = f"{package['name']} {package['version']}  ({package['license']})"
        for path in sorted(folder.iterdir()):
            if (path.name.lower().startswith(("license", "licence", "copying", "notice", "copyright"))
                    and path.is_file() and not path.is_symlink()):
                text = path.read_text(encoding="utf-8").strip()
                grouped.setdefault(text, []).append(item)
    return "\n\n".join("\n".join(items) + "\n\n" + text for text, items in grouped.items())


def deb():
    os.umask(0o022)
    arch = output("dpkg", "--print-architecture")
    dist = Path("dist")
    dist.mkdir(exist_ok=True)
    target = dist / f"zubbix_{VERSION}_{arch}.deb"
    with tempfile.TemporaryDirectory(dir=dist) as tmp:
        stage = Path(tmp)
        root = stage / "debian/zubbix"
        install("/usr", root)
        subprocess.run(["desktop-file-validate", root / f"usr/share/applications/{APP}.desktop"], check=True)
        (stage / "debian/control").write_text("Source: zubbix\n\nPackage: zubbix\nArchitecture: any\n")
        control = root / "DEBIAN"
        control.mkdir()
        docs = root / "usr/share/doc/zubbix"
        docs.mkdir(parents=True)
        shutil.copyfile("README.md", docs / "README.md")
        # Keep the README's relative image links usable offline.
        (docs / "data").mkdir()
        (docs / f"data/{APP}.svg").symlink_to(f"../../../icons/hicolor/scalable/apps/{APP}.svg")
        for asset in SCREENSHOTS:
            (docs / asset.parent).mkdir(parents=True, exist_ok=True)
            shutil.copyfile(asset, docs / asset)
        shutil.copyfile("data/copyright", docs / "copyright")
        (docs / "changelog.gz").write_bytes(gzip.compress(Path("data/changelog").read_bytes(), mtime=0))
        (docs / "NOTICES.gz").write_bytes(gzip.compress(notices().encode(), mtime=0))
        size = sum((f.stat().st_size + 1023) // 1024 for f in root.rglob("*"))
        (control / "control").write_text(f"""Package: zubbix
Version: {VERSION}
Architecture: {arch}
Section: net
Priority: optional
Maintainer: {PACKAGE["authors"][0]}
Homepage: {PACKAGE["repository"]}
Installed-Size: {size}
Depends: {dependencies(stage, arch)}
Recommends: default-dbus-session-bus | dbus-session-bus, gnome-keyring | keepassxc
Suggests: gnome-shell-extension-appindicator
Description: Desktop monitor for Zabbix problems
 A background GTK 4 client with a status indicator, desktop notifications,
 filtering and links to Zabbix events in the default browser.
""")
        subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", root, target], check=True)
    checksum(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["install", "uninstall", "deb", "source"])
    parser.add_argument("--prefix", default="/usr")
    parser.add_argument("--destdir", default="")
    args = parser.parse_args()
    if args.command == "deb":
        deb()
    elif args.command == "source":
        source()
    else:
        install(args.prefix, args.destdir, args.command == "uninstall")
