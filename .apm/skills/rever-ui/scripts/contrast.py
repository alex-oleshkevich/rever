import math
import re
import sys

CODE = ["text", "kw", "str", "num", "type", "fn", "cmt", "mac"]
CHROME_TEXT = ["text", "muted", "faint", "accent", "add", "del", "mod"]
BORDERS = ["line-strong", "accent"]


def tokens(src, theme):
    body = re.search(r'\[data-theme="%s"\]\s*\{(.*?)\n\}' % theme, src, re.S).group(1)
    return {k: parse(v) for k, v in re.findall(r"--([\w-]+):\s*([^;]+);", body) if parse(v)}


def gamma(c):
    c = max(0.0, min(1.0, c))
    return 12.92 * c if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def parse(v):
    m = re.match(r"oklch\(([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*/\s*([\d.]+))?\)", v.strip())
    if not m:
        return None
    L, C, H = map(float, m.groups()[:3])
    a, b = C * math.cos(math.radians(H)), C * math.sin(math.radians(H))
    l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
    mm = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s = (L - 0.0894841775 * a - 1.2914855480 * b) ** 3
    rgb = (
        4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * mm + 1.7076147010 * s,
    )
    return tuple(gamma(x) for x in rgb) + (float(m.group(4) or 1),)


def over(fg, bg):
    a = fg[3]
    return tuple(fg[i] * a + bg[i] * (1 - a) for i in range(3)) + (1.0,)


def lum(c):
    f = lambda x: x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4
    return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])


def ratio(a, b):
    la, lb = lum(a), lum(b)
    return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)


def surfaces(t):
    ed = t["editor"]
    chrome = {k: t[k] for k in ("bg", "panel", "chrome", "editor", "raised", "hover", "active", "block")}
    chrome["accent-soft"] = over(t["accent"][:3] + (0.16,), ed)
    chrome["sel/panel"] = over(t["sel"], t["panel"])
    chrome["draft-bg/block"] = over(t["draft-bg"], t["block"])
    lines = {k + "/editor": over(t[k], ed) for k in ("add-bg", "del-bg", "draft-bg", "sel", "cur")}
    code = {"sel/sel/editor": over(t["sel"], lines["sel/editor"])}
    signs = {}
    for k in ("add", "del"):
        line = lines[k + "-bg/editor"]
        cur = lines["cur/%s-bg/editor" % k] = over(t["cur"], line)
        signs[k + "-sign"] = {k + "-bg": line, "cur/" + k + "-bg": cur, "sel": lines["sel/editor"]}
        for name, under in ((k + "-bg", line), ("cur/%s-bg" % k, cur)):
            code["%s-word/%s" % (k, name)] = over(t[k + "-word"], under)
            code["sel/" + name] = over(t["sel"], under)
    fields = {k: t[k] for k in ("bg", "panel", "chrome", "editor", "raised", "hover", "block")}
    fields["draft-bg/block"] = chrome["draft-bg/block"]
    return {
        4.5: [(CODE, {"editor": ed, **lines, **code}), (CHROME_TEXT, {**chrome, **lines}), *(([sign], surf) for sign, surf in signs.items())],
        3.0: [(BORDERS, fields)],
    }


def main(path):
    src = open(path).read()
    fails = 0
    for theme in ("dark", "light"):
        t = tokens(src, theme)
        for need, groups in surfaces(t).items():
            for names, surf in groups:
                for name in names:
                    worst = min(surf, key=lambda k: ratio(t[name], surf[k]))
                    r = ratio(t[name], surf[worst])
                    fails += r < need
                    print(f"{theme:5} {name:11} {r:5.2f} on {worst:22} need {need} {'FAIL' if r < need else 'ok'}")
        r = ratio(t["on-accent"], t["accent"])
        fails += r < 4.5
        print(f"{theme:5} on-accent   {r:5.2f} on {'accent':22} need 4.5 {'FAIL' if r < 4.5 else 'ok'}")
    print("fails:", fails)
    return 1 if fails else 0


sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else "mockups/index.html"))
