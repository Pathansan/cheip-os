#!/usr/bin/env python3
"""A device's own package: cheip-device-<codename>.

The settings and fixes only one device needs go in a package named
cheip-device-<codename>, written by its maintainer as an APKBUILD somewhere in
devices/<codename>/. The release builds it in a job without the signing key,
then checks and signs the result here. A device package can never be taken for
another package: its name is fixed by the folder it comes from.

  device_packages.py list                 codename, arch, APKBUILD folder (one per line)
  device_packages.py check                the same rules as text, for the device check
  device_packages.py unsign IN.apk OUT CODENAME
                                          drop the build job's signature, after
                                          checking the package is what it says:
                                          writes OUT.control and OUT.data, which
                                          tools/sign_ota.sh signs and joins
"""
import glob
import io
import json
import os
import re
import sys
import tarfile
import zlib

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
ARCHES = ("armv7", "aarch64")


def var(text, name):
    m = re.search(r'^%s=(?:"([^"]*)"|\'([^\']*)\'|(\S*))' % name, text, re.M)
    return (m.group(1) or m.group(2) or m.group(3) or "").strip() if m else ""


def devices():
    """(codename, arch, APKBUILD folder or None, problems)"""
    out = []
    for folder in sorted(glob.glob(os.path.join(ROOT, "devices", "*", ""))):
        code = os.path.basename(folder.rstrip("/"))
        try:
            info = json.load(open(os.path.join(folder, "device.json")))
        except (OSError, ValueError):
            continue
        want, found, bad = "cheip-device-" + code, None, []
        for f in sorted(glob.glob(os.path.join(folder, "**", "APKBUILD"), recursive=True)):
            text = open(f, errors="replace").read()
            name = var(text, "pkgname")
            if name == want:
                if found:
                    bad.append("two APKBUILDs are named " + want)
                found = os.path.dirname(f)
                if var(text, "provides") or var(text, "replaces"):
                    bad.append(want + ": no provides= or replaces=, a device package stands for itself only")
                if re.search(r"^subpackages=", text, re.M) and var(text, "subpackages"):
                    bad.append(want + ": no subpackages")
            elif name.startswith("cheip-") :
                bad.append(f"{os.path.relpath(f, ROOT)}: a package starting with cheip- must be named {want}")
        out.append((code, info.get("arch"), found, bad))
    return out


def stream(data):
    """The first gzip stream of an .apk as a list of tar entries, and the rest.
    A stream is a tar cut short (no end of archive), so zeros are added"""
    d = zlib.decompressobj(31)
    raw = d.decompress(data) + d.flush()
    if not d.eof:
        raise ValueError("cut gzip stream")
    t = tarfile.open(fileobj=io.BytesIO(raw + b"\0" * 1024), mode="r:")
    return [(m, t.extractfile(m).read() if m.isfile() else b"") for m in t.getmembers()], d.unused_data


def unsign(src, out, code):
    """An .apk is gzip streams one after the other: signature, control, data.
    Keep the last two, after reading the name from the control one. A package
    whose build had no key has no signature: it is checked the same, and ours
    is put on it afterwards anyway"""
    rest = open(src, "rb").read()
    try:
        entries, after = stream(rest)
        if entries and all(m.name.startswith(".SIGN.") for m, _ in entries):
            rest = after
            entries, after = stream(rest)
    except (ValueError, zlib.error, tarfile.TarError) as e:
        raise SystemExit(f"{src}: not a package this can read ({e}, starts with {rest[:4]!r})")
    names = [m.name for m, _ in entries]
    if names[:1] != [".PKGINFO"] or names.count(".PKGINFO") != 1:
        raise SystemExit(f"{src}: no .PKGINFO where it should be, found {names[:4]}")
    if any(n.startswith(".SIGN.") for n in names):
        raise SystemExit(f"{src}: a signature among the control files")
    info = entries[0][1].decode("utf-8", "replace")
    fields = [l.split(" = ", 1) for l in info.splitlines() if " = " in l]
    get = lambda k: [v for kk, v in fields if kk == k]
    want = "cheip-device-" + code
    if get("pkgname") != [want]:
        raise SystemExit(f"{src}: pkgname is {get('pkgname')}, not {want}")
    # abuild writes "cmd:name=version" by itself for each command the package
    # brings: only those, with the package's own version. A trigger can do no
    # more than the install scripts, which are read in the review as well
    ver = (get("pkgver") or [""])[0]
    extra = [p for v in get("provides") for p in v.split() if not re.fullmatch(r"cmd:[\w.+-]+=" + re.escape(ver), p)]
    if extra:
        raise SystemExit(f"{src}: provides {extra} is not allowed in a device package")
    for k in ("replaces", "install_if"):
        if get(k):
            raise SystemExit(f"{src}: {k} is not allowed in a device package")
    if get("origin") not in ([], [want]):
        raise SystemExit(f"{src}: origin is {get('origin')}")
    cut = len(rest) - len(after)
    if not after:
        raise SystemExit(f"{src}: no data part")
    open(out + ".control", "wb").write(rest[:cut])
    open(out + ".data", "wb").write(after)
    print(f"{want} {get('pkgver')[0]} ({get('arch')[0]}): checked, ready for our signature")


def main():
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "list":
        for code, arch, folder, bad in devices():
            if folder and not bad and arch in ARCHES:
                print(code, arch, os.path.relpath(folder, ROOT))
    elif cmd == "check":
        fail = False
        for code, arch, folder, bad in devices():
            for b in bad:
                print(f"devices/{code}: {b}")
                fail = True
        sys.exit(1 if fail else 0)
    elif cmd == "unsign" and len(sys.argv) == 5:
        unsign(sys.argv[2], sys.argv[3], sys.argv[4])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
