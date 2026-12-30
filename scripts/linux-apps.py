#!/usr/bin/env python3
"""The Store's list of Linux apps: system/linux-apps.tsv.

  linux-apps.py [--data DIR]

Joins three things:
- scripts/linux-apps-tested.tsv: the apps that were opened, one by one, in the
  shell's own window code (shell/src/wl.rs) on a phone-sized screen, and how
  they looked. Only these get in the Store;
- Alpine's app catalogue (AppStream): names, words, licences, pictures;
- Alpine's package index: which processors an app is built for, and how much
  has to be downloaded on a phone that has none of its libraries.

The catalogue and the index are downloaded into DIR (a temporary folder when
none is given) and used again from there. Nothing here runs on the phone: the
shell carries the finished list, and the helper installs only what is in it."""
import collections, gzip, io, os, re, sys, tarfile, tempfile, urllib.request
import xml.etree.ElementTree as ET

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TESTED = os.path.join(ROOT, "scripts", "linux-apps-tested.tsv")
BASE = os.path.join(ROOT, "scripts", "linux-apps-base.txt")
OUT = os.path.join(ROOT, "system", "linux-apps.tsv")
OWN = os.path.join(ROOT, "scripts", "linux-apps-own.tsv")
# games that take the whole screen, their bars out of the way
FULL = {"supertuxkart"}
REPOS = ("main", "community", "testing")
ARCHES = {"aarch64": "a", "armv7": "7", "x86": "8", "x86_64": "6"}
CATALOG = "https://appstream.alpinelinux.org/data/edge/%s/Components-x86_64.xml.gz"
INDEX = "https://dl-cdn.alpinelinux.org/alpine/edge/%s/%s/APKINDEX.tar.gz"
LANG = "{http://www.w3.org/XML/1998/namespace}lang"
# the languages Cheip OS speaks, as the catalogue writes them
LANGS = {"hu": ("hu",), "it": ("it",), "pt": ("pt", "pt-PT", "pt-BR"), "ru": ("ru",)}
COLUMNS = ["package", "app", "desktop", "component", "name", "category", "fit", "kind", "mb", "mem", "arches", "extra", "icon", "shots", "license", "summary"] \
    + ["summary_" + l for l in LANGS] + ["about", "repo"]

# Words of our own, for the apps whose catalogue text says too much or nothing
OURS = {
    "amberol": ("Amberol", "A small, beautiful music player", "Plays your music files with the album colors behind them. Drag a folder in, press play. Nothing else to set up."),
    "foliate": ("Foliate", "Read ebooks, EPUB and more", "Reads EPUB, Mobi, FB2 and comic books, with themes, bookmarks, notes and a dictionary."),
    "tuba": ("Tuba", "Mastodon and the Fediverse", "Follow people on Mastodon and the Fediverse: timelines, replies, notifications, made for phones."),
    "dialect": ("Dialect", "Translate text between languages", "Translates text with free translation services, with pronunciation and history."),
    "gnome-console": ("Console", "A terminal for the phone", "Run commands on Cheip OS, with tabs and a touch keyboard."),
    "gnome-chess": ("Chess", "Play chess against the phone", "Chess against the computer or a friend, at several levels."),
    "gnome-text-editor": ("Text Editor", "Write and edit text files", "A simple text editor with tabs, search, dark mode and autosave."),
    "loupe": ("Image Viewer", "Look at photos and pictures", "Opens photos and pictures fast, with zoom and rotate by touch."),
    "gnome-weather": ("Weather", "Forecast for your places", "Current conditions and the forecast by hour and by day for the places you add."),
    "gnome-sudoku": ("Sudoku", "The classic number puzzle", "Sudoku at four levels, with hints, notes and a printable mode."),
    "warp": ("Warp", "Send files to a computer or phone", "Sends files between devices with a short code, over the internet, encrypted end to end."),
    "flare": ("Flare", "Signal messages", "An unofficial Signal client: link it to your phone's Signal and chat from here."),
    "dino": ("Dino", "Chat over XMPP", "Modern XMPP chat with encryption, group chats and file sharing."),
    "komikku": ("Komikku", "Read manga and comics", "Reads manga, webtoons and comics from many online sources or from files, made for phones."),
    "solanum": ("Solanum", "Focus timer", "Work in short focused sessions with breaks in between, the Pomodoro way."),
    "gnome-mines": ("Mines", "Clear the field, mind the mines", "The puzzle of the hidden mines, in small, medium and large fields."),
}
# shown first, in this order
FIRST = ["tuba", "dialect", "gnome-console", "gnome-chess", "gnome-text-editor", "warp", "flare", "dino", "komikku", "solanum"]

# The catalogue's categories, by the first group that fits
GROUPS = [
    ("Games", "Game LogicGame StrategyGame ArcadeGame BoardGame ActionGame KidsGame CardGame RolePlaying SportsGame Emulator"),
    ("Social", "InstantMessaging Chat IRCClient Telephony VideoConference"),
    ("Tools", "Calculator Clock"),
    ("Developer", "Development IDE Debugger RevisionControl Database WebDevelopment Profiling GUIDesigner"),
    ("Books & news", "News Feed Dictionary Literature"),
    ("Education", "Education Science Math Languages Astronomy Geography Geoscience Chemistry Physics NumericalAnalysis Electronics"),
    ("Music & video", "AudioVideo Audio Video Player Music TV Recorder Midi Mixer Sequencer AudioVideoEditing"),
    ("Photos & graphics", "Graphics Photography 2DGraphics RasterGraphics VectorGraphics 3DGraphics ImageProcessing Scanning"),
    ("Office", "Office Calendar ContactManagement Finance WordProcessor Spreadsheet Presentation ProjectManagement Publishing"),
    ("Internet", "Network WebBrowser Email FileTransfer P2P RemoteAccess"),
    ("System", "System TerminalEmulator Monitor Filesystem FileManager Settings Security"),
    ("Tools", "Utility TextEditor Archiving Compression FileTools TextTools"),
]


def fetch(url, data):
    f = os.path.join(data, re.sub(r"[^A-Za-z0-9.]+", "-", url.split("//", 1)[1]))
    if not os.path.exists(f):
        req = urllib.request.Request(url, headers={"User-Agent": "linux-apps-list"})
        raw = urllib.request.urlopen(req, timeout=120).read()
        with open(f + ".part", "wb") as o:
            o.write(raw)
        os.replace(f + ".part", f)
    return open(f, "rb").read()


def index(repo, arch, data):
    raw = tarfile.open(fileobj=io.BytesIO(fetch(INDEX % (repo, arch), data)), mode="r:gz").extractfile("APKINDEX").read().decode()
    out = {}
    for block in raw.split("\n\n"):
        d = dict((l[0], l[2:]) for l in block.split("\n") if len(l) > 2 and l[1] == ":")
        if "P" in d:
            out[d["P"]] = d
    return out


class World:
    """The packages of one processor, and what each one brings along"""

    def __init__(self, arch, data):
        self.pkgs, self.gives = {}, collections.defaultdict(list)
        for repo in REPOS:
            for n, d in index(repo, arch, data).items():
                if n in self.pkgs:
                    continue
                self.pkgs[n] = d
                self.gives[n].append(n)
                for p in (d.get("p") or "").split():
                    self.gives[re.split("[<>=~]", p)[0]].append(n)

    def closure(self, names, base=frozenset()):
        out, todo = set(), list(names)
        while todo:
            x = todo.pop()
            if x in out or x in base or x not in self.pkgs:
                continue
            out.add(x)
            for d in (self.pkgs[x].get("D") or "").split():
                if d.startswith("!"):
                    continue
                c = self.gives.get(re.split("[<>=~]", d)[0])
                if c and not any(y in out or y in base for y in c):
                    todo.append(sorted(c, key=lambda y: (-int(self.pkgs[y].get("k") or 0), len(y)))[0])
        return out

    def size(self, names):
        return sum(int(self.pkgs[n].get("S") or 0) for n in names)


def clean(t):
    return re.sub(r"\s+", " ", t or "").strip()


def about(node, limit=600):
    """The description as short plain paragraphs, lists as lines with a dot"""
    out = []
    for e in node if node is not None else []:
        if e.tag == "p":
            out.append(clean("".join(e.itertext())))
        elif e.tag in ("ul", "ol"):
            out += ["• " + clean("".join(li.itertext())) for li in e]
    text, n = [], 0
    for p in (p for p in out if p and p != "•"):
        if n + len(p) > limit:
            if not text:
                cut = p[:limit]
                stop = max(cut.rfind(". "), cut.rfind("! "))
                text.append(cut[: stop + 1] if stop > 80 else cut.rsplit(" ", 1)[0] + "…")
            break
        text.append(p)
        n += len(p)
    # a heading left with nothing under it
    while len(text) > 1 and (text[-1].endswith(":") or (len(text[-1]) < 24 and not text[-1].startswith("•") and not text[-1].endswith("."))):
        text.pop()
    return "\\n".join(text)


def picture(shot):
    """One screenshot's file: sharp enough for the phone, small enough to load"""
    src, thumbs = None, []
    for i in shot.iter("image"):
        w, name = int(i.get("width") or 0), (i.text or "").rsplit("/", 1)[-1]
        if i.get(LANG) or not re.fullmatch(r"image-\d+_[A-Za-z0-9@x]+\.png", name):
            continue
        if i.get("type") == "source":
            src = (w, int(i.get("height") or 0), name)
        else:
            thumbs.append((w, name))
    good = [t for t in sorted(thumbs) if 600 <= t[0] <= 800]
    if good:
        return good[-1][1]
    if src and src[0] <= 900 and src[1] <= 1500:
        return src[2]
    return max(thumbs)[1] if thumbs else (src[2] if src else "")


def catalogue(data):
    """desktop file id (with its package) -> what the catalogue knows"""
    out = {}
    for repo in REPOS:
        for c in ET.fromstring(gzip.decompress(fetch(CATALOG % repo, data))):
            pkg = c.findtext("pkgname")
            for l in c.iter("launchable"):
                if l.get("type") == "desktop-id" and pkg:
                    out.setdefault((pkg, (l.text or "").removesuffix(".desktop")), c)
    return out


def in_lang(c, tag, langs=None):
    for want in langs or (None,):
        for e in c.findall(tag):
            if e.get(LANG) == want and (e.text or len(e)):
                return e
    return None


def group(cats):
    for name, words in GROUPS:
        if set(words.split()) & set(cats):
            return name
    return "Tools"


def tested():
    """The hand-kept list: one app a line, # for remarks"""
    rows = [l.rstrip("\n").split("\t") for l in open(TESTED, encoding="utf-8") if l.strip() and not l.startswith("#")]
    head = rows.pop(0)
    return [dict(zip(head, r + [""] * (len(head) - len(r)))) for r in rows]


def main():
    data = sys.argv[sys.argv.index("--data") + 1] if "--data" in sys.argv else tempfile.mkdtemp(prefix="linux-apps-")
    os.makedirs(data, exist_ok=True)
    cat = catalogue(data)
    worlds = {a: World(a, data) for a in ARCHES}
    phone = worlds["aarch64"]
    base = {l.strip() for l in open(BASE, encoding="utf-8") if l.strip() and not l.startswith("#")}
    rows, missing = [], []
    for t in tested():
        pkg, _, app = t["app"].partition("+")
        c = cat.get((pkg, t["desktop"]))
        arches = "".join(l for a, l in ARCHES.items() if all(p in worlds[a].pkgs for p in [pkg] + t["extra"].split()))
        if c is None or not arches:
            missing.append(t["app"])
            continue
        icon = next((i.text.rsplit("/", 1)[-1] for i in c.iter("icon") if i.get("type") == "remote" and i.get("width") == "128" and i.get("scale") in (None, "1")), "")
        name, line = clean(in_lang(c, "name").text), in_lang(c, "summary")
        line = clean(line.text) if line is not None else ""
        words = about(in_lang(c, "description"))
        ours = OURS.get(t["app"])
        r = dict.fromkeys(COLUMNS, "")
        if ours:
            name, line, words = ours
        else:
            for l, codes in LANGS.items():
                e = in_lang(c, "summary", codes)
                s = clean(e.text) if e is not None else ""
                r["summary_" + l] = s if s != line else ""
        line = line.rstrip(".") or name
        cats = [e.text for e in c.iter("category")]
        need = phone if "a" in arches else worlds[next(a for a, l in ARCHES.items() if l in arches)]
        r.update(
            package=pkg, app=app, desktop=t["desktop"], component=c.findtext("id"), name=t["name"] or name, category=t["category"] or group(cats),
            fit=t["fit"], kind="terminal" if "TerminalEmulator" in cats else "full" if pkg in FULL else "", mb=str(max(1, round(need.size(need.closure([pkg] + t["extra"].split(), base)) / 1e6))), mem=t["mem"], arches=arches, extra=t["extra"],
            icon=icon, shots=" ".join([p for p in map(picture, c.iter("screenshot")) if p][:4]), license=clean(c.findtext("project_license")), summary=line, about=words or line + ".",
        )
        rows.append(r)
    first = {p: i for i, p in enumerate(FIRST)}
    rows.sort(key=lambda r: (first.get(r["package"], len(first)), r["fit"] != "2", r["name"].lower(), r["app"]))
    own = [l.rstrip("\n").split("\t") for l in open(OWN, encoding="utf-8") if l.strip() and not l.startswith("#")]
    rows += [dict(dict.fromkeys(COLUMNS, ""), **dict(zip(own[0], r))) for r in own[1:]]
    with open(OUT, "w", encoding="utf-8") as o:
        o.write("\t".join(COLUMNS) + "\n")
        for r in rows:
            o.write("\t".join(r[k].replace("\t", " ").replace("\n", " ") for k in COLUMNS) + "\n")
    print(len(rows), "apps in", os.path.relpath(OUT, ROOT), "-", sum(r["fit"] == "2" for r in rows), "made for phones")
    print(dict(collections.Counter(r["category"] for r in rows)))
    if missing:
        print("not in Alpine's catalogue any more:", " ".join(missing))


if __name__ == "__main__":
    main()
