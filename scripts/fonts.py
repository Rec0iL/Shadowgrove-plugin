#!/usr/bin/env python3
"""Makes assets/fonts from the fonts the standalone app uses: one plain TTF each, Latin letters only.

    scripts/fonts.py ../Shadowgrove/app/node_modules

Needs fonttools and brotli. The fonts are under the SIL Open Font License; a changed font may not
carry a reserved name, so all of them get names of their own.
"""
import io, shutil, sys
from pathlib import Path
from fontTools.merge import Merger
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

FONTS = {
    "plain": ("@fontsource-variable/red-hat-display", "red-hat-display-{}-wght-normal", 800),
    "round": ("@fontsource-variable/fredoka", "fredoka-{}-wght-normal", 600),
    "script": ("@fontsource/pacifico", "pacifico-{}-400-normal", None),
    "serif": ("@fontsource/abril-fatface", "abril-fatface-{}-400-normal", None),
    "stencil": ("@fontsource/saira-stencil-one", "saira-stencil-one-{}-400-normal", None),
}
out = Path(__file__).resolve().parent.parent / "assets/fonts"
for name, (package, file, weight) in FONTS.items():
    home = Path(sys.argv[1]) / package
    halves = []
    for letters in ("latin", "latin-ext"):
        f = TTFont(home / "files" / (file.format(letters) + ".woff2"))
        if weight:
            f = instantiateVariableFont(f, {"wght": weight})
        f.flavor = None
        plain = io.BytesIO()
        f.save(plain)
        plain.seek(0)
        halves.append(plain)
    f = Merger().merge(halves)
    for r in list(f["name"].names):
        if r.nameID not in (0, 13, 14):
            f["name"].removeNames(nameID=r.nameID)
    family = f"Shadowgrove {name}"
    for i, text in {1: family, 2: "Regular", 3: family, 4: family, 6: f"Shadowgrove-{name}"}.items():
        f["name"].setName(text, i, 3, 1, 0x409)
    f["OS/2"].usWeightClass = 400
    f["OS/2"].fsSelection = 0x40
    f["head"].macStyle = 0
    f.save(out / f"{name}.ttf")
    shutil.copy(home / "LICENSE", out / f"{name}-OFL.txt")
    print(name, len(f.getBestCmap()), "letters,", (out / f"{name}.ttf").stat().st_size, "bytes")
