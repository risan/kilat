"""Makes the small fonts of the homepage from art/fonts. Needs fonttools 4 and brotli."""

from pathlib import Path

from fontTools.subset import Options, Subsetter, parse_unicodes
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ART = Path(__file__).parent
SITE = ART.parent / "site" / "public" / "fonts"


def make(source, weights, target, letters=None, family=None):
    font = instantiateVariableFont(TTFont(ART / "fonts" / source), {"wght": weights})

    if letters:
        subsetter = Subsetter(Options(layout_features=["*"], name_IDs=["*"]))
        subsetter.populate(unicodes=parse_unicodes(letters))
        subsetter.subset(font)

    if family:
        file_name = family.replace(" ", "")

        for record in list(font["name"].names):
            if record.nameID in (1, 3, 4, 16):
                record.string = family
            elif record.nameID in (6, 25):
                record.string = file_name

    font.flavor = "woff2"
    font.save(SITE / target)


make("bricolage.woff2", (700, 750), "bricolage-700-750.woff2")
make("onest.woff2", (400, 700), "onest-400-700.woff2")
# The licence keeps the name "Cascadia Code" for the full font.
make("cascadia.woff2", 400, "kilat-code-400.woff2", "20-7E,A0,2013,2014,2018-201D,2026", "Kilat Code")
