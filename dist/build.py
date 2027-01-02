#!/usr/bin/env python3
"""Builds the downloads for Linux, Windows and Mac into site/downloads. Works from Linux or Mac:
  pip install ziglang cargo-zigbuild
  rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin
Then run site/build.py, which puts names and sizes on the page."""
import gzip, hashlib, io, json, os, pathlib, re, subprocess, tarfile, zipfile

root = pathlib.Path(__file__).parent.parent
out = root / "site/downloads"
version = re.search(r'^version = "(.+)"', (root / "Cargo.toml").read_text(), re.M)[1]
TARGETS = {  # target: (name in the file, system, who it is for)
    "aarch64-apple-darwin": ("mac-apple-silicon", "Mac", "Apple silicon"),
    "x86_64-apple-darwin": ("mac-intel", "Mac", "Intel"),
    "x86_64-pc-windows-gnu": ("windows-x64", "Windows", "64-bit"),
    "x86_64-unknown-linux-musl": ("linux-x64", "Linux", "x86-64"),
    "aarch64-unknown-linux-musl": ("linux-arm64", "Linux", "ARM64"),
}
README = """hopdb {v}

Mac and Linux:   ./hopdb
Windows:         double-click hopdb.exe

This starts the database with sample data and opens the console in your browser.
Your file is hopdb/data.hop in your home folder. All commands: hopdb --help

Mac says the file can't be opened?       xattr -d com.apple.quarantine hopdb
Windows says it protected your PC?       More info, then Run anyway
Both appear because this build isn't signed.

hopdb is MIT licensed, see LICENSE.txt. LICENSES.txt lists the libraries inside it.
"""


def licenses():
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=root, check=True, capture_output=True).stdout)
    s = []
    for p in sorted(meta["packages"], key=lambda p: p["name"]):
        if p["source"]:
            s.append(f"{'=' * 70}\n{p['name']} {p['version']}, {p['license']}\n{p['repository'] or ''}\n")
            s += [f.read_text(errors="replace") for f in sorted(pathlib.Path(p["manifest_path"]).parent.glob("LICENSE*")) if f.is_file()]
    return "\n".join(s)


if __name__ == "__main__":
    subprocess.run(["cargo", "zigbuild", "--locked", "--profile", "dist", "--bin", "hopdb"] + [x for t in TARGETS for x in ("--target", t)], cwd=root, check=True,
                   env={**os.environ, "MACOSX_DEPLOYMENT_TARGET": "11.0"})
    out.mkdir(exist_ok=True)
    for f in out.iterdir():
        f.unlink()
    texts = {"README.txt": README.format(v=version), "LICENSE.txt": (root / "LICENSE").read_text(), "LICENSES.txt": licenses()}
    listing = []
    for target, (name, system, kind) in TARGETS.items():
        exe = "hopdb.exe" if system == "Windows" else "hopdb"
        folder = f"hopdb-{version}-{name}"
        files = {exe: (root / "target" / target / "dist" / exe).read_bytes(), **{k: v.encode() for k, v in texts.items()}}
        buf = io.BytesIO()
        if system == "Windows":
            path = out / (folder + ".zip")
            with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
                for n, b in files.items():
                    z.writestr(zipfile.ZipInfo(f"{folder}/{n}"), b, zipfile.ZIP_DEFLATED)
        else:
            path = out / (folder + ".tar.gz")
            with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0) as g, tarfile.open(fileobj=g, mode="w") as t:
                for n, b in files.items():
                    i = tarfile.TarInfo(f"{folder}/{n}")
                    i.size, i.mode = len(b), 0o755 if n == exe else 0o644
                    t.addfile(i, io.BytesIO(b))
        path.write_bytes(buf.getvalue())
        listing.append({"file": path.name, "system": system, "kind": kind, "size": path.stat().st_size, "sha256": hashlib.sha256(buf.getvalue()).hexdigest()})
        print(path.name, path.stat().st_size // 1000, "KB")
    (out / "SHA256SUMS").write_text("".join(f"{x['sha256']}  {x['file']}\n" for x in listing))
    (out / "files.json").write_text(json.dumps(listing, indent=1))
