#!/usr/bin/env python3
"""Cheip Store catalog: a curated list of Android apps from F-Droid (newest
build that runs on a 32-bit ARM phone with Android 13), plus the phones sold
in the shop. Written to site/store/catalog.json by the site workflow.
Usage: store-catalog.py OUT.json
       store-catalog.py --from-site FOLDER    the catalog the site has now"""
import html, io, json, os, re, sys, urllib.request

# (package, category); names, summaries, icons and APKs come from F-Droid
APPS = [
    ("com.aurora.store", "Stores"),
    ("org.fdroid.fdroid", "Stores"),
    ("org.telegram.messenger", "Chat"),
    ("im.vector.app", "Chat"),
    ("org.thunderdog.challegram", "Chat"),
    ("com.fsck.k9", "Mail"),
    ("eu.faircode.email", "Mail"),
    ("org.schabi.newpipe", "Video"),
    ("com.github.libretube", "Video"),
    ("org.videolan.vlc", "Video"),
    ("de.danoeh.antennapod", "Music & podcasts"),
    ("org.fossify.musicplayer", "Music & podcasts"),
    ("app.organicmaps", "Maps"),
    ("org.breezyweather", "Weather"),
    ("org.wikipedia", "Reading"),
    ("org.koreader.launcher", "Reading"),
    ("com.keylesspalace.tusky", "Social"),
    ("org.fossify.gallery", "Photos"),
    ("com.beemdevelopment.aegis", "Security"),
    ("de.markusfisch.android.binaryeye", "Tools"),
    ("org.localsend.localsend_app", "Tools"),
    ("org.tasks", "Productivity"),
    ("com.nextcloud.client", "Productivity"),
    ("com.termux", "Developer"),
    ("io.github.muntashirakon.AppManager", "Developer"),
]
PHONES = [
    {"name": "Lumia 735", "price": "€99", "note": "Preorder offer, with a 32 GB card", "url": "https://cheipstudio-cmyk.github.io/cheip-os/#shop"},
    {"name": "Lumia 640", "price": "€89", "note": "With a 32 GB card", "url": "https://cheipstudio-cmyk.github.io/cheip-os/#shop"},
    {"name": "Lumia 650", "price": "€119", "note": "With a 32 GB card", "url": "https://cheipstudio-cmyk.github.io/cheip-os/#shop"},
    {"name": "Lumia 830", "price": "€129", "note": "With a 32 GB card", "url": "https://cheipstudio-cmyk.github.io/cheip-os/#shop"},
]
REPO = "https://f-droid.org/repo"
MAX_SDK = 33  # LineageOS 20 in Waydroid


def text(v, lang="en-US"):
    if isinstance(v, dict):
        return v.get(lang) or v.get("en-US") or next(iter(v.values()), "")
    return v or ""


SITE = "https://cheipstudio-cmyk.github.io/cheip-os/store/icons"
SHOTS = "https://cheipstudio-cmyk.github.io/cheip-os/store/shots"


def plain(desc, limit=900):
    """F-Droid descriptions are HTML: plain text, paragraphs kept"""
    t = re.sub(r"<\s*(br|/p|/li)\s*/?>", "\n", desc or "", flags=re.I)
    t = re.sub(r"<li[^>]*>", "• ", t, flags=re.I)
    t = html.unescape(re.sub(r"<[^>]+>", "", t))
    t = re.sub(r"\n{3,}", "\n\n", t).strip()
    return t if len(t) <= limit else t[:limit].rsplit(" ", 1)[0] + "…"


def small_shots(pkg, names, out):
    """Up to 3 phone screenshots, 300 px wide JPEG on the site"""
    urls = []
    try:
        from PIL import Image
    except Exception:
        return urls
    d = os.path.join(os.path.dirname(out), "shots")
    os.makedirs(d, exist_ok=True)
    for i, n in enumerate(names[:3]):
        try:
            raw = urllib.request.urlopen(f"{REPO}/{pkg}/en-US/phoneScreenshots/{n}", timeout=60).read()
            im = Image.open(io.BytesIO(raw)).convert("RGB")
            im.thumbnail((300, 640), Image.LANCZOS)
            f = f"{pkg}-{i}.jpg"
            im.save(os.path.join(d, f), quality=82, optimize=True)
            urls.append(f"{SHOTS}/{f}")
        except Exception as e:
            print("shot", pkg, n, e, file=sys.stderr)
    return urls


def small_icon(pkg, url, out):
    """F-Droid icons are 640 px and not always PNG (the phone showed 'Invalid
    PNG signature'): a 128 px PNG on the site, small and always readable"""
    try:
        from PIL import Image
        raw = urllib.request.urlopen(url, timeout=60).read()
        im = Image.open(io.BytesIO(raw)).convert("RGBA")
        im.thumbnail((128, 128), Image.LANCZOS)
        d = os.path.join(os.path.dirname(out), "icons")
        os.makedirs(d, exist_ok=True)
        im.save(os.path.join(d, pkg + ".png"), optimize=True)
        return f"{SITE}/{pkg}.png"
    except Exception as e:
        print("icon", pkg, e, file=sys.stderr)
        return ""


def from_site(folder):
    """The catalog, icons and screenshots that are on the site now"""
    base = SITE.rsplit("/", 1)[0]
    raw = urllib.request.urlopen(base + "/catalog.json", timeout=60).read()
    for a in json.loads(raw)["apps"]:
        for u in [a.get("icon")] + a.get("shots", []):
            # only our own files, by a plain name
            m = re.fullmatch(re.escape(base) + r"/((?:icons|shots)/[\w.-]+)", u or "")
            if m:
                os.makedirs(os.path.join(folder, os.path.dirname(m.group(1))), exist_ok=True)
                data = urllib.request.urlopen(u, timeout=60).read()
                open(os.path.join(folder, m.group(1)), "wb").write(data)
    # last: a folder with a catalog in it is complete
    open(os.path.join(folder, "catalog.json"), "wb").write(raw)


def main(out):
    idx = json.load(urllib.request.urlopen(REPO + "/index-v1.json", timeout=120))
    apps = {a["packageName"]: a for a in idx["apps"]}
    pkgs = idx["packages"]
    items = []
    for pkg, cat in APPS:
        a = apps.get(pkg)
        if not a:
            print("missing", pkg, file=sys.stderr)
            continue
        ok = []
        for v in pkgs.get(pkg, []):
            nc = v.get("nativecode") or []
            if nc and "armeabi-v7a" not in nc:
                continue
            if int(v.get("minSdkVersion", "1")) > MAX_SDK:
                continue
            ok.append(v)
        if not ok:
            print("no 32-bit build", pkg, file=sys.stderr)
            continue
        v = max(ok, key=lambda v: v["versionCode"])
        loc = a.get("localized", {}).get("en-US", {})
        icon = a.get("icon") or ""
        items.append({
            "id": pkg,
            "name": loc.get("name") or a.get("name") or pkg,
            "summary": loc.get("summary") or a.get("summary") or "",
            "category": cat,
            "version": v.get("versionName", ""),
            "code": v["versionCode"],
            "size": v.get("size", 0),
            "apk": f"{REPO}/{v['apkName']}",
            "sha256": v.get("hash", ""),
            "icon": small_icon(pkg, f"{REPO}/icons-640/{icon}", out) if icon else "",
            "description": plain(loc.get("description") or a.get("description") or ""),
            "author": a.get("authorName") or "",
            "license": a.get("license") or "",
            "updated": v.get("added", 0),
            "shots": small_shots(pkg, loc.get("phoneScreenshots") or [], out),
        })
    json.dump({"apps": items, "phones": PHONES}, open(out, "w"), indent=1)
    print(len(items), "apps")


if __name__ == "__main__":
    from_site(sys.argv[2]) if sys.argv[1] == "--from-site" else main(sys.argv[1])
