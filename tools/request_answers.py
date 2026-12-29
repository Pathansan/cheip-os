#!/usr/bin/env python3
"""Answers the device requests (issues made with the device form), once each.

Reads the form, looks the chip up in CHIPS, checks whether the device already
has a folder in devices/, a pull request or an older request, then writes one
comment and sets one "port: ..." label. It never closes anything and never
answers an issue that already has a comment from a person or from here.
Run by .github/workflows/requests.yml.

  request_answers.py [--dry] [NUMBER...]     no number: every open request
"""
import glob
import json
import os
import re
import subprocess
import sys
import time

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
REPO = os.environ.get("GITHUB_REPOSITORY", "cheipstudio-cmyk/cheip-os")
MARK = "<!-- device-answer -->"
WEB = f"https://github.com/{REPO}"
DOC = WEB + "/blob/main/docs/"
POSSIBLE, WORK, NO = "port: possible", "port: needs work", "port: not supported"

# First match wins, so the exact chip numbers come before the families.
CHIPS = [
    # no usable Linux for phones, or not this decade's
    (r"tegra|atom z|kirin|hisilicon|unisoc|spreadtrum|\bums\d|\bsc\d{4}|\bpxa|marvell|broadcom|\bbcm", NO),
    (r"snapdragon s1\b|msm72|qsd8", NO),
    (r"mt67(39|68|69|85)|helio g(80|85|88|90)", WORK),
    (r"mediatek|helio|dimensity|\bmt\d{4}", NO),
    (r"exynos\W*(7 octa\W*)?7870", POSSIBLE),
    (r"exynos\W*(4210|4412)", POSSIBLE),
    (r"exynos", WORK),
    # Qualcomm with a kernel close to mainline
    (r"msm8916|msm89[13]9|\b(410|412|415|615|616)\b", POSSIBLE),
    (r"msm8[29]26|\b400\b", POSSIBLE),
    (r"msm89(17|37|40)|sdm4[23]9|\b(425|427|429|430|435|439)\b", POSSIBLE),
    (r"msm8953|sdm(450|632)|\b(450|625|626|632)\b", POSSIBLE),
    (r"apq8064|s4 pro|\b600\b", POSSIBLE),
    (r"msm8974|\b(800|801)\b", POSSIBLE),
    (r"msm899[68]|\b(820|821|835)\b", POSSIBLE),
    (r"sdm(630|636|660|670|710|845)|\b(630|636|660|670|710|845)\b", POSSIBLE),
    (r"sm7(125|150)|\b(720g|730g?|732g)\b", POSSIBLE),
    (r"sm8(150|250|350|450)|\b(855|865|870|888)\b", POSSIBLE),
    # Qualcomm with less of it
    (r"snapdragon|qualcomm|msm\d|sdm\d|\bsm\d{4}|apq\d", WORK),
]


def gh(path, *args):
    out = subprocess.run(["gh", "api", path, *args], capture_output=True, text=True)
    if out.returncode:
        raise SystemExit(f"{path}: {out.stderr.strip()}")
    return json.loads(out.stdout) if out.stdout.strip() else None


def pages(path):
    n, out = 1, []
    while True:
        got = gh(f"{path}{'&' if '?' in path else '?'}per_page=100&page={n}")
        out += got
        if len(got) < 100:
            return out
        n += 1


def field(body, name):
    m = re.search(r"###\s*" + re.escape(name) + r"\s*\n+(.*?)(?=\n###|\Z)", body or "", re.S)
    v = " ".join(m.group(1).split()) if m else ""
    return "" if v in ("_No response_", "i dont know", "I don't know") else v


def models(text):
    """Model numbers in a text, written one way: SM-T295 -> smt295, G610F -> g610f"""
    out = set()
    for t in re.findall(r"[A-Za-z0-9]+(?:-[A-Za-z0-9]+)?", text or ""):
        t = t.replace("-", "").lower()
        # letters and digits together; chip numbers and "note10" are not models
        if len(t) >= 5 and re.search(r"[a-z]", t) and re.search(r"\d", t) \
                and not re.match(r"(msm|sdm|sm\d|mt\d|apq|exynos|ums|note|redmi|galaxy|helio|lumia|\d+(gb|ghz|nm|mm))", t):
            out.add(t)
    return out


def chip(text):
    for rx, verdict in CHIPS:
        if re.search(rx, text, re.I):
            return verdict
    return None


def ports():
    """Every device folder: codename, name, status, model numbers"""
    out = []
    for f in sorted(glob.glob(os.path.join(ROOT, "devices", "*", "device.json"))):
        try:
            d = json.load(open(f))
        except (OSError, ValueError):
            continue
        folder = os.path.basename(os.path.dirname(f))
        out.append((folder, d.get("name") or folder, d.get("status"), models(d.get("name", ""))))
    return out


def words(text):
    return set(re.findall(r"[a-z0-9]+", (text or "").lower()))


def answer(issue, have, prs, older):
    """(comment, label), None where there is nothing to say or to set"""
    body = issue["body"] or ""
    name = field(body, "Device")[:80]
    model, soc = field(body, "Model number and codename"), field(body, "Chip (SoC)")
    lock, kind = field(body, "Can the bootloader be unlocked?"), field(body, "What is this")
    # what they wrote themselves goes back without links, mentions or markup
    name = re.sub(r"[^\w .,()+'/-]", "", name)
    ids, said = models(name + " " + model), words(model + " " + name)
    porting = kind.startswith("I'm porting")

    # exact model number, or the codename as one word: no guessing from the
    # name (an SM-T295 is not the SM-T290 there is a port for)
    here = next((p for p in have if ids & p[3] or p[0].split("-", 1)[-1] in said), None)
    if here and porting:
        return None, None  # the porter knows
    if here:
        return (f"Good news: there is already a port of this one, **{here[1]}**, in [`devices/{here[0]}/`]({WEB}/tree/main/devices/{here[0]}).\n\n"
                "What works and how to install it is in that folder, and it joins the "
                "[web installer](https://cheipstudio-cmyk.github.io/cheip-os/install.html) once its steps are tested. "
                "If you try it, tell us here how it goes: a test on a second phone helps a lot."), None
    pr = next((p for p in prs if p["codes"] & said), None)
    if pr:
        return (f"Someone is working on it: #{pr['number']}. Follow it there; if you have the phone, offer to test, it is the help a port needs most."), None

    v = chip(soc) or chip(model)
    if porting and v != NO:
        return ("Great, thanks for taking it on! Open a pull request early, also as a draft: it shows up as in progress on the site, and others with the same device can find you.\n\n"
                f"Everything for a device goes in its own folder, `devices/<codename>/`: [how a port becomes official]({DOC}OFFICIAL-PORTS.md), [porting guide]({DOC}PORTING.md). "
                "Its own fixes can then reach phones over the air with a `cheip-device-<codename>` package. Write here if you get stuck."), "port: in progress"

    p = [f"Thanks for asking{' about the ' + name if name else ''}!"]
    if lock == "No":
        p.append("You wrote that its bootloader can't be unlocked. Without that nothing else can be started on it, so Cheip OS can't be installed. "
                 f"It is worth a second look, some makers and models do allow it: [how to unlock a bootloader]({DOC}guides/UNLOCK-BOOTLOADER.md).")
    if v == POSSIBLE:
        p.append(("If it can be unlocked after all, the chip is a good one" if lock == "No" else "Going by the chip, a port is realistic")
                 + ": there is a recent Linux kernel for it. That is not a promise, screen and touch are different on every model.")
    elif v == WORK:
        p.append("Going by the chip, it is possible but hard: Linux supports it only in part, so a port starts with kernel work before Cheip OS itself.")
    elif v == NO:
        p.append("Going by the chip, it is not realistic for now: there is no recent Linux kernel that runs a phone with it, and writing one takes very long. If that changes, so does this answer.")
    else:
        p.append("It is not clear from what is written here which chip it has, and everything depends on that. Could you add it, with the exact model number? Both are in Settings, About phone.")
    if v in (POSSIBLE, WORK) and lock != "No":
        p.append("Ports are made by people who have the device in their hands. "
                 f"You can do it without having written code before: [port it with Claude]({DOC}PORT-WITH-CLAUDE.md), step by step, or the [technical guide]({DOC}PORTING.md). "
                 "If you would rather test, leave this open: whoever starts the port will find you here."
                 + ("" if lock.startswith("Yes") else f"\n\nFirst thing to find out: [can its bootloader be unlocked]({DOC}guides/UNLOCK-BOOTLOADER.md)?"))
    dup = next((o for o in older if o["number"] < issue["number"] and ids & o["ids"]), None)
    if dup:
        p.append(f"The same model was also asked for in #{dup['number']}: a 👍 there counts as a vote.")
    # a locked bootloader is not a port that "can be done"
    return "\n\n".join(p), None if lock == "No" and v != NO else v


def main():
    dry = "--dry" in sys.argv
    only = {int(a) for a in sys.argv[1:] if a.isdigit()}
    issues = [i for i in pages(f"repos/{REPO}/issues?state=open&labels=device&sort=created&direction=asc") if "pull_request" not in i]
    prs = [p for p in pages(f"repos/{REPO}/pulls?state=open") if any(l["name"] == "device" for l in p["labels"])]
    # the device a pull request is for: the folder it changes
    for p in prs:
        files = [f["filename"] for f in pages(f"repos/{REPO}/pulls/{p['number']}/files")]
        p["codes"] = {f.split("/")[1].split("-", 1)[-1] for f in files if f.startswith("devices/") and f.count("/") > 1}
    have = ports()
    older = [{"number": i["number"], "ids": models(field(i["body"], "Device") + " " + field(i["body"], "Model number and codename"))} for i in issues]
    for i in issues:
        if only and i["number"] not in only:
            continue
        # only the form: a request written freely is for a person to read
        if "### Chip (SoC)" not in (i["body"] or ""):
            continue
        if i["comments"]:
            continue
        text, label = answer(i, have, prs, older)
        if not text:
            continue
        labels = {l["name"] for l in i["labels"]}
        if any(l.startswith("port:") for l in labels):
            label = None
        print(f"#{i['number']} [{label}] {i['title'][:60]}")
        if dry:
            print("    " + text.replace("\n", "\n    ") + "\n")
            continue
        gh(f"repos/{REPO}/issues/{i['number']}/comments", "-f", f"body={MARK}\n{text}")
        if label:
            gh(f"repos/{REPO}/issues/{i['number']}/labels", "-f", f"labels[]={label}")
        time.sleep(4)


if __name__ == "__main__":
    main()
