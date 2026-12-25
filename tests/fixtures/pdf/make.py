"""tests/pdf.rs の見本を作る。文字も字の形も画像も、ここで作った架空のものだけを使う。

使い方 (repo の直下で):
    uv run --no-project --with reportlab --with pikepdf --with fonttools --with pillow \
        tests/fixtures/pdf/make.py
"""

import io
from pathlib import Path

import pikepdf
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from pikepdf import Array, Dictionary, Name, Pdf, Stream
from PIL import Image
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen import canvas

OUT = Path(__file__).parent
W, H = 300, 400

# 字の形は 1 文字の枠を 4 つに分けた四角 1 つ。どの字がどの書体で描かれたかを、位置で見分ける
LEFT_TOP, RIGHT_TOP = (0, 380), (500, 380)
LEFT_BOTTOM, RIGHT_BOTTOM = (0, -120), (500, -120)
FONTS = {
    "sans": {"見": LEFT_TOP, "本": RIGHT_BOTTOM},
    "serif": {"見": LEFT_BOTTOM, "本": RIGHT_TOP},
}


def make_font(kind):
    def square(origin):
        pen = TTGlyphPen(None)
        if origin:
            x, y = origin
            pen.moveTo((x, y))
            pen.lineTo((x, y + 500))
            pen.lineTo((x + 500, y + 500))
            pen.lineTo((x + 500, y))
            pen.closePath()
        return pen.glyph()

    chars = FONTS[kind]
    names = [".notdef", *(f"uni{ord(c):04X}" for c in chars)]
    glyphs = dict(zip(names, [square(None), *map(square, chars.values())]))
    family = f"Thumbnail Test {kind}"
    builder = FontBuilder(1000, isTTF=True)
    builder.setupGlyphOrder(names)
    builder.setupCharacterMap({ord(c): n for c, n in zip(chars, names[1:])})
    builder.setupGlyf(glyphs)
    builder.setupHorizontalMetrics({n: (1000, glyphs[n].xMin if glyphs[n].numberOfContours else 0) for n in names})
    builder.setupHorizontalHeader(ascent=880, descent=-120)
    builder.setupNameTable({"familyName": family, "styleName": "Regular", "psName": family.replace(" ", "")})
    builder.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120)
    builder.setupPost()
    builder.updateHead(created=0, modified=0)
    builder.font.recalcTimestamp = False
    builder.save(OUT / f"{kind}.ttf")


def save(pdf, name, **kw):
    pdf.save(OUT / f"{name}.pdf", **({"static_id": True} | kw))


def new_page(pdf, content, size=(W, H), **resources):
    page = pdf.add_blank_page(page_size=size)
    page.obj.Resources = Dictionary(**resources)
    page.obj.Contents = Stream(pdf, content)
    return page


def jpeg(image):
    out = io.BytesIO()
    image.save(out, "JPEG", quality=85)
    return out.getvalue()


def image_object(pdf, data, w, h):
    stream = Stream(pdf, data)
    stream.Type, stream.Subtype = Name.XObject, Name.Image
    stream.Width, stream.Height = w, h
    stream.ColorSpace, stream.BitsPerComponent = Name.DeviceRGB, 8
    stream.Filter = Name.DCTDecode
    return pdf.make_indirect(stream)


def form_object(pdf, content):
    form = pdf.make_indirect(Stream(pdf, content))
    form.Type, form.Subtype, form.BBox = Name.XObject, Name.Form, Array([0, 0, W, H])
    return form


def photos():
    """画像を束ねた 2 ページ。1 ページ目は左が赤・右が青、2 ページ目は緑"""
    first = Image.new("RGB", (400, 300), (220, 30, 30))
    first.paste((30, 30, 220), (200, 0, 400, 300))
    pdf = Pdf.new()
    for image in (first, Image.new("RGB", (400, 300), (30, 160, 30))):
        x = image_object(pdf, jpeg(image), 400, 300)
        new_page(pdf, b"q 200 0 0 150 0 0 cm /Im0 Do Q", (200, 150), XObject=Dictionary(Im0=x))
    save(pdf, "photos")

    pdf = Pdf.new()  # 画像が Form の中にある
    form = form_object(pdf, b"q 200 0 0 150 0 0 cm /Im0 Do Q")
    form.Resources = Dictionary(XObject=Dictionary(Im0=image_object(pdf, jpeg(first), 400, 300)))
    new_page(pdf, b"/Fx Do", (200, 150), XObject=Dictionary(Fx=form))
    save(pdf, "photo_in_form")

    for name, data, size in [
        ("broken_image", b"\xff\xd8\xff" + b"broken" * 20, (400, 300)),
        ("huge_image", jpeg(first), (60000, 60000)),
    ]:
        pdf = Pdf.new()
        x = image_object(pdf, data, *size)
        new_page(pdf, b"q 200 0 0 150 0 0 cm /Im0 Do Q", (200, 150), XObject=Dictionary(Im0=x))
        save(pdf, name)


def text_embedded():
    """日本語の文字 (フォントの埋め込みあり) と図形"""
    pdfmetrics.registerFont(TTFont("Sans", str(OUT / "sans.ttf")))
    c = canvas.Canvas(str(OUT / "text_embedded.pdf"), pagesize=(W, H), invariant=1)
    c.setFillColorRGB(0.86, 0.12, 0.12)
    c.rect(0, H - 60, 60, 60, stroke=0, fill=1)  # 左上の赤
    c.setFillColorRGB(0, 0, 0)
    c.setFont("Sans", 100)
    c.drawString(50, 200, "見本")
    c.save()

    for degrees in (90, 180, 270):
        with Pdf.open(OUT / "text_embedded.pdf") as pdf:
            pdf.pages[0].obj.Rotate = degrees
            save(pdf, f"rotate_{degrees}")
    for name, kw in [("rc4", dict(R=3, aes=False, metadata=False)), ("aes256", dict(R=6))]:
        with Pdf.open(OUT / "text_embedded.pdf") as pdf:
            lock = pikepdf.Encryption(owner="owner", user="user", **kw)
            save(pdf, f"password_{name}", encryption=lock, static_id=False)


def text_not_embedded(name, encoding, codec):
    """日本語の文字 (フォントの埋め込みなし)。上がゴシック、下が明朝"""

    def font(base, flags):
        descriptor = Dictionary(
            Type=Name.FontDescriptor, FontName=Name("/" + base), Flags=flags, ItalicAngle=0,
            FontBBox=Array([0, -120, 1000, 880]), Ascent=880, Descent=-120, CapHeight=700, StemV=80,
        )
        info = Dictionary(
            Registry=pikepdf.String("Adobe"), Ordering=pikepdf.String("Japan1"), Supplement=2
        )
        descendant = Dictionary(
            Type=Name.Font, Subtype=Name.CIDFontType2, BaseFont=Name("/" + base),
            CIDSystemInfo=info, FontDescriptor=pdf.make_indirect(descriptor), DW=1000,
        )
        return Dictionary(
            Type=Name.Font, Subtype=Name.Type0, BaseFont=Name("/" + base),
            Encoding=Name("/" + encoding), DescendantFonts=Array([pdf.make_indirect(descendant)]),
        )

    pdf = Pdf.new()
    text = "見本".encode(codec).hex()
    content = f"BT /F0 100 Tf 50 250 Td <{text}> Tj ET BT /F1 100 Tf 50 100 Td <{text}> Tj ET"
    fonts = Dictionary(F0=font("MS-Gothic", 4), F1=font("MS-Mincho", 6))
    new_page(pdf, content.encode(), Font=fonts)
    save(pdf, name)


def odd():
    pdf = Pdf.new()  # 自分を参照する Form
    form = form_object(pdf, b"0 0 1 rg 10 10 50 50 re f /Fx Do /Fx Do")
    form.Resources = Dictionary(XObject=Dictionary(Fx=form))
    new_page(pdf, b"/Fx Do", XObject=Dictionary(Fx=form))
    save(pdf, "self_form")

    for name, box in [("huge", [0, 0, 10**7, 10**7]), ("thin", [0, 0, 10**6, 1])]:
        pdf = Pdf.new()
        new_page(pdf, b"1 0 0 rg 0 0 50 50 re f").obj.MediaBox = Array(box)
        save(pdf, f"mediabox_{name}")

    pdf = Pdf.new()  # 1 ページ目の中身が読めない
    page = new_page(pdf, b"not a jpeg")
    page.obj.Contents.Filter = Name.DCTDecode
    save(pdf, "broken_contents")


for kind in FONTS:
    make_font(kind)
photos()
text_embedded()
text_not_embedded("text_utf16", "UniJIS-UTF16-H", "utf-16-be")
text_not_embedded("text_sjis", "90ms-RKSJ-H", "cp932")
odd()
