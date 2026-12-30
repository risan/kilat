"""Makes the fixtures next to this file.

Needs openpyxl and xlwt: PYTHONPATH=<folder with xlwt> python3 make.py
"""

import datetime
import struct
import zipfile
import zlib
from pathlib import Path

import xlwt
from openpyxl import Workbook
from openpyxl.chart import (
    AreaChart,
    BarChart,
    BarChart3D,
    DoughnutChart,
    LineChart,
    PieChart,
    Reference,
    ScatterChart,
    Series,
)
from openpyxl.styles import Alignment, Border, Font, PatternFill, Side
from openpyxl.styles.colors import Color

HERE = Path(__file__).parent


def write_zip(name, parts):
    """Without time stamps, so that the same input gives the same file."""
    with zipfile.ZipFile(HERE / name, "w") as archive:
        for path, content in parts.items():
            info = zipfile.ZipInfo(path)
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, content)


def styles_xlsx():
    book = Workbook()
    sheet = book.active
    sheet.title = "Styles"
    sheet["A1"] = "Bold red"
    sheet["A1"].font = Font(bold=True, italic=True, underline="single", strike=True, color="FFFF0000")
    sheet["B1"] = "Filled"
    sheet["B1"].fill = PatternFill("solid", fgColor=Color(theme=4, tint=0.5))
    sheet["C1"] = "Centre"
    sheet["C1"].alignment = Alignment(horizontal="center", wrap_text=True)
    thin = Side(style="thin")
    sheet["D1"].border = Border(left=thin, bottom=thin)
    sheet["E1"].font = Font(bold=True)
    sheet["F1"] = "Yellow"
    sheet["F1"].fill = PatternFill("solid", fgColor=Color(indexed=13))

    sheet["A2"] = 1234567.891
    sheet["A2"].number_format = "#,##0.00"
    sheet["B2"] = 0.256
    sheet["B2"].number_format = "0.0%"
    sheet["C2"] = datetime.datetime(2024, 2, 29, 13, 30)
    sheet["C2"].number_format = "yyyy-mm-dd h:mm AM/PM"
    sheet["D2"] = True
    sheet["E2"] = "#DIV/0!"
    sheet["F2"] = -42.5
    sheet["F2"].number_format = '#,##0.00 "€";[Red](#,##0.00) "€"'

    sheet["A5"] = "Merged"
    sheet.merge_cells("A5:C6")
    sheet.column_dimensions["A"].width = 20
    sheet.column_dimensions["B"].hidden = True
    sheet.freeze_panes = "B3"
    sheet.sheet_view.showGridLines = False

    hidden = book.create_sheet("Hidden")
    hidden.sheet_state = "hidden"
    hidden["A1"] = "secret"
    book.create_sheet("Far")["XFD1048576"] = "last"
    book.save(HERE / "styles.xlsx")


def charts_xlsx():
    """openpyxl writes no cached values, so the reader has to look at the cells."""
    book = Workbook()
    data = book.active
    data.title = "My 'data'"
    for row in [
        ["Month", "Sales", "Costs", "Share"],
        [datetime.date(2024, 1, 1), 10, 4, 0.1],
        [datetime.date(2024, 2, 1), 20, 8, 0.2],
        [datetime.date(2024, 3, 1), None, 12, 0.3],
        [datetime.date(2024, 4, 1), 40, 16, 0.4],
    ]:
        data.append(row)
    for row in range(2, 6):
        data.cell(row, 1).number_format = "mmm yyyy"
        data.cell(row, 2).number_format = "#,##0"
        data.cell(row, 4).number_format = "0%"

    sheet = book.create_sheet("Charts")
    sheet["A1"] = "Charts"
    values = Reference(data, min_col=2, max_col=3, min_row=1, max_row=5)
    months = Reference(data, min_col=1, min_row=2, max_row=5)

    column = BarChart()
    column.title = "Sales and costs"
    column.x_axis.title = "Month"
    column.y_axis.title = "Money"
    column.add_data(values, titles_from_data=True)
    column.set_categories(months)
    sheet.add_chart(column, "B2")

    bar = BarChart3D()
    bar.type = "bar"
    bar.grouping = "percentStacked"
    bar.x_axis.title = "Month"
    bar.y_axis.title = "Money"
    bar.add_data(values, titles_from_data=True)
    bar.legend.position = "b"
    sheet.add_chart(bar, "B20")

    pie = PieChart()
    pie.add_data(Reference(data, min_col=2, min_row=1, max_row=5), titles_from_data=True)
    pie.set_categories(months)
    sheet.add_chart(pie, "B40")

    ring = DoughnutChart()
    ring.add_data(Reference(data, min_col=3, min_row=1, max_row=5), titles_from_data=True)
    sheet.add_chart(ring, "B60")

    scatter = ScatterChart()
    scatter.series.append(
        Series(
            Reference(data, min_col=3, min_row=2, max_row=5),
            Reference(data, min_col=2, min_row=2, max_row=5),
            title="Points",
        )
    )
    scatter.legend = None
    sheet.add_chart(scatter, "B80")

    area = AreaChart()
    area.grouping = "stacked"
    area.add_data(values, titles_from_data=True)
    sheet.add_chart(area, "B100")

    combined = BarChart()
    combined.add_data(Reference(data, min_col=2, min_row=1, max_row=5), titles_from_data=True)
    line = LineChart()
    line.add_data(Reference(data, min_col=4, min_row=1, max_row=5), titles_from_data=True)
    line.y_axis.axId = 200
    line.y_axis.crosses = "max"
    combined += line
    sheet.add_chart(combined, "B120")
    book.save(HERE / "charts.xlsx")


def view_xlsx():
    """What is hard to draw: a merge next to long text, hidden columns, numbers without room."""
    book = Workbook()
    sheet = book.active
    sheet["A1"] = "long text that runs on"
    sheet["A1"].fill = PatternFill("solid", fgColor="FFFFFF00")
    sheet.merge_cells("B1:C1")
    sheet["E2"] = "hidden text that is longer than its column"
    sheet.column_dimensions["E"].hidden = True
    for row, number in [(3, 123456789012), (4, 987654321098)]:
        sheet.cell(row, 4, number).alignment = Alignment(horizontal="right")
        sheet.cell(row, 4).number_format = "0"
    sheet.column_dimensions["D"].width = 5
    # Excel writes one range for all columns to the end.
    sheet.column_dimensions.group("H", "XFD", hidden=True)
    book.save(HERE / "view.xlsx")


SHEET = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
RELATION = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE_RELATION = "http://schemas.openxmlformats.org/package/2006/relationships"
DRAWING = "http://schemas.openxmlformats.org/drawingml/2006/main"
CHART = "http://schemas.openxmlformats.org/drawingml/2006/chart"
PLACE = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
WORD = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"


def relations(*items):
    rows = "".join(
        f'<Relationship Id="{id}" Type="{RELATION}/{kind}" Target="{target}"'
        + (' TargetMode="External"' if external else "")
        + "/>"
        for id, kind, target, external in items
    )
    return f'<?xml version="1.0"?><Relationships xmlns="{PACKAGE_RELATION}">{rows}</Relationships>'


def by_hand_xlsx():
    """What openpyxl does not write: prefixes, the 1904 dates, cached charts, cells without a name."""
    sheet = f"""<?xml version="1.0"?>
<x:worksheet xmlns:x="{SHEET}" xmlns:r="{RELATION}">
  <x:sheetFormatPr defaultColWidth="10.7109375" defaultRowHeight="18"/>
  <x:sheetData>
    <x:row>
      <x:c t="s"><x:v>0</x:v></x:c>
      <x:c t="s"><x:v>1</x:v></x:c>
      <x:c t="inlineStr"><x:is><x:r><x:t>in</x:t></x:r><x:r><x:t xml:space="preserve">line &amp; more</x:t></x:r></x:is></x:c>
      <x:c t="str"><x:f>CONCAT("a","b")</x:f><x:v>ab</x:v></x:c>
      <x:c t="e"><x:v>#N/A</x:v></x:c>
      <x:c t="b"><x:v>0</x:v></x:c>
    </x:row>
    <x:row>
      <x:c s="1"><x:v>0</x:v></x:c>
      <x:c s="1" t="d"><x:v>2024-02-29T00:00:00</x:v></x:c>
      <x:c t="s"><x:v>99</x:v></x:c>
      <x:c><x:v>1e999</x:v></x:c>
    </x:row>
    <x:row r="1"><x:c r="A1"><x:v>5</x:v></x:c></x:row>
  </x:sheetData>
  <x:drawing r:id="rId1"/>
</x:worksheet>"""
    strings = f"""<?xml version="1.0"?>
<sst xmlns="{SHEET}" count="2" uniqueCount="2">
  <si><r><t>Rich</t></r><r><rPr><b/></rPr><t xml:space="preserve"> text</t></r><rPh sb="0" eb="1"><t>no</t></rPh></si>
  <si><t>line_x000D_break_x005F_</t></si>
</sst>"""
    styles = f"""<?xml version="1.0"?>
<styleSheet xmlns="{SHEET}">
  <numFmts count="1"><numFmt numFmtId="164" formatCode="d/m/yyyy"/></numFmts>
  <cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="164"/></cellXfs>
</styleSheet>"""

    def series(index, name, color, values):
        points = "".join(f'<c:pt idx="{at}"><c:v>{value}</c:v></c:pt>' for at, value in values.items())
        return f"""<c:ser><c:idx val="{index}"/><c:order val="{9 - index}"/>
          <c:tx><c:strRef><c:f>Gone!$A$1</c:f><c:strCache><c:pt idx="0"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:spPr>{color}</c:spPr>
          <c:cat><c:numRef><c:f>Gone!$A$2:$A$4</c:f><c:numCache><c:formatCode>mmm</c:formatCode><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>45292</c:v></c:pt><c:pt idx="1"><c:v>45323</c:v></c:pt></c:numCache></c:numRef></c:cat>
          <c:val><c:numRef><c:f>Gone!$B$2:$B$4</c:f><c:numCache><c:formatCode>0.0</c:formatCode>
            <c:ptCount val="3"/>{points}</c:numCache></c:numRef></c:val></c:ser>"""

    accent = '<a:solidFill><a:schemeClr val="accent2"><a:lumMod val="50000"/></a:schemeClr></a:solidFill>'
    plain = '<a:solidFill><a:srgbClr val="00FF00"/></a:solidFill>'
    chart = f"""<?xml version="1.0"?>
<c:chartSpace xmlns:c="{CHART}" xmlns:a="{DRAWING}"><c:chart>
  <c:title><c:tx><c:rich><a:p><a:r><a:t>Two </a:t></a:r><a:r><a:t>runs</a:t></a:r></a:p></c:rich></c:tx></c:title>
  <c:plotArea>
    <c:barChart><c:barDir val="col"/><c:grouping val="stacked"/>
      {series(1, "Second", accent, {0: 1, 2: 3})}{series(2, "First", plain, {0: 4, 1: 5})}
      <c:axId val="1"/><c:axId val="2"/></c:barChart>
    <c:catAx><c:axId val="1"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:numFmt formatCode="General" sourceLinked="1"/></c:valAx>
  </c:plotArea>
  <c:legend><c:legendPos val="t"/></c:legend>
</c:chart></c:chartSpace>"""
    drawing = f"""<?xml version="1.0"?>
<xdr:wsDr xmlns:xdr="{PLACE}" xmlns:a="{DRAWING}" xmlns:c="{CHART}" xmlns:r="{RELATION}">
  <xdr:absoluteAnchor><xdr:pos x="95250" y="190500"/><xdr:ext cx="4762500" cy="2857500"/>
    <xdr:graphicFrame><a:graphic><a:graphicData><c:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame>
  </xdr:absoluteAnchor>
</xdr:wsDr>"""
    workbook = f"""<?xml version="1.0"?>
<workbook xmlns="{SHEET}" xmlns:r="{RELATION}"><workbookPr date1904="1"/>
<sheets><sheet name="A &amp; B" sheetId="1" r:id="rId1"/></sheets></workbook>"""
    write_zip(
        "by_hand.xlsx",
        {
            "_rels/.rels": relations(("rId1", "officeDocument", "/xl/workbook.xml", False)),
            "xl/workbook.xml": workbook,
            "xl/_rels/workbook.xml.rels": relations(
                ("rId1", "worksheet", "worksheets/sheet1.xml", False),
                ("rId2", "sharedStrings", "sharedStrings.xml", False),
                ("rId3", "styles", "styles.xml", False),
            ),
            "xl/worksheets/sheet1.xml": sheet,
            "xl/worksheets/_rels/sheet1.xml.rels": relations(("rId1", "drawing", "../drawings/d.xml", False)),
            "xl/drawings/d.xml": drawing,
            "xl/drawings/_rels/d.xml.rels": relations(("rId1", "chart", "../charts/c.xml", False)),
            "xl/charts/c.xml": chart,
            "xl/sharedStrings.xml": strings,
            "xl/styles.xml": styles,
        },
    )


class FormulaWithResult(xlwt.BIFFRecords.FormulaRecord):
    """xlwt writes formulas without a result. The first one here gives a text, the second a number."""

    results = [
        (bytes([0, 0, 0, 0, 0, 0, 0xFF, 0xFF]), struct.pack("<HHHB", 0x207, 5, 2, 0) + b"ab"),
        (struct.pack("<d", 2.0), b""),
    ]

    def get(self):
        result, following = self.results.pop(0)
        record = super().get()
        return record[:10] + result + record[18:] + following


def book_xls():
    xlwt.BIFFRecords.FormulaRecord = FormulaWithResult
    book = xlwt.Workbook()
    book.set_colour_RGB(0x21, 1, 2, 3)
    sheet = book.add_sheet("Alles")
    style = xlwt.easyxf(
        "font: bold on, italic on, color red; align: horiz center, wrap on;"
        "pattern: pattern solid, fore_colour 0x21; borders: left thin, bottom thin",
        num_format_str="#,##0.00",
    )
    sheet.write(0, 0, 1234.5, style)
    sheet.write(0, 1, datetime.date(2024, 2, 29), xlwt.easyxf(num_format_str="yyyy-mm-dd"))
    sheet.write(0, 2, True)
    sheet.write(0, 3, xlwt.Formula('"a"&"b"'))
    sheet.write(0, 4, xlwt.Formula("1+1"))
    sheet.write(0, 5, 0.1)
    sheet.write(0, 6, -7)
    sheet.write(0, 7, 12.34)
    sheet.write(0, 8, 1e100)
    sheet.write(0, 9, None, style)
    sheet.row(0).set_cell_error(10, 0x07)
    sheet.write_merge(1, 2, 0, 1, "merged")
    sheet.col(0).width = 20 * 256
    sheet.col(1).hidden = True
    sheet.set_panes_frozen(True)
    sheet.set_horz_split_pos(1)
    sheet.set_vert_split_pos(2)
    sheet.show_grid = False
    # Long enough for CONTINUE records, with breaks inside narrow and wide strings.
    for row in range(150):
        letter = "é" if row % 3 else "Ω"
        sheet.write(row + 3, 0, f"{row}:" + letter * (97 + row % 7))
    other = book.add_sheet("Second")
    other.write(4, 3, "second sheet")
    other.visibility = 1
    other.write(6, 0, 111.25)
    other.write(6, 2, 222.25)
    book.save(str(HERE / "book.xls"))

    # Some programs write cells out of order: move the first of these two behind the second.
    path = HERE / "book.xls"
    number = struct.pack("<HHHH", 0x27E, 10, 6, 0)
    data = path.read_bytes()
    assert data.count(number) == 1
    path.write_bytes(data.replace(number, struct.pack("<HHHH", 0x27E, 10, 6, 5)))


def png():
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)
    pixels = zlib.compress(b"\0\xff\0\0")
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", pixels) + chunk(b"IEND", b"")


def sample_docx():
    styles = f"""<?xml version="1.0"?>
<w:styles xmlns:w="{WORD}">
  <w:docDefaults>
    <w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault>
    <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
    <w:pPr><w:spacing w:before="240" w:after="0"/><w:outlineLvl w:val="0"/></w:pPr>
    <w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:color w:val="2F5496"/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Sub"><w:name w:val="Sub"/><w:basedOn w:val="Heading1"/>
    <w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Loop"><w:name w:val="Loop"/><w:basedOn w:val="Loop"/></w:style>
  <w:style w:type="paragraph" w:styleId="List"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/>
    <w:pPr><w:contextualSpacing/></w:pPr></w:style>
  <w:style w:type="character" w:styleId="Code"><w:name w:val="Code"/>
    <w:rPr><w:rFonts w:ascii="Courier New"/><w:color w:val="FF0000"/></w:rPr></w:style>
  <w:style w:type="table" w:styleId="Grid"><w:name w:val="Table Grid"/>
    <w:pPr><w:spacing w:after="0"/></w:pPr>
    <w:tblPr><w:tblBorders><w:top w:val="single"/></w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:fill="4472C4"/></w:tcPr></w:tblStylePr>
    <w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:fill="DDDDDD"/></w:tcPr></w:tblStylePr></w:style>
</w:styles>"""
    levels = "".join(
        f'<w:lvl w:ilvl="{level}"><w:start w:val="1"/><w:numFmt w:val="{kind}"/><w:lvlText w:val="{text}"/>'
        f'<w:pPr><w:ind w:left="{720 * (level + 1)}" w:hanging="360"/></w:pPr></w:lvl>'
        for level, (kind, text) in enumerate(
            [("decimal", "%1."), ("lowerLetter", "%1.%2)"), ("upperRoman", "%3")]
        )
    )
    numbering = f"""<?xml version="1.0"?>
<w:numbering xmlns:w="{WORD}">
  <w:abstractNum w:abstractNumId="0">{levels}</w:abstractNum>
  <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF0B7;"/>
    <w:rPr><w:rFonts w:ascii="Symbol"/></w:rPr></w:lvl></w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
  <w:num w:numId="3"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
</w:numbering>"""
    theme = f"""<?xml version="1.0"?><a:theme xmlns:a="{DRAWING}"><a:themeElements><a:fontScheme>
<a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Cambria"/></a:minorFont>
</a:fontScheme></a:themeElements></a:theme>"""

    def item(number, level, text):
        numbers = f'<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{number}"/></w:numPr>'
        return f'<w:p><w:pPr><w:pStyle w:val="List"/>{numbers}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>'

    def cell(text, settings=""):
        return f"<w:tc><w:tcPr>{settings}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"

    picture = """<wp:extent cx="1270000" cy="635000"/><a:graphic><a:graphicData><pic:pic>
      <pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>"""
    body = f"""
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head</w:t></w:r><w:r><w:t>ing</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Sub"/><w:jc w:val="center"/></w:pPr><w:r><w:t>Sub</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Loop"/><w:ind w:left="720" w:hanging="360"/><w:shd w:fill="EEEEEE"/></w:pPr>
  <w:r><w:t xml:space="preserve">Plain </w:t></w:r>
  <w:r><w:rPr><w:rStyle w:val="Code"/><w:b/><w:vertAlign w:val="superscript"/><w:highlight w:val="yellow"/></w:rPr><w:t>code</w:t></w:r>
  <w:r><w:tab/><w:br/><w:t>a &amp; b</w:t></w:r>
  <w:del><w:r><w:delText>gone</w:delText></w:r></w:del>
  <w:ins><w:r><w:t>added</w:t></w:r></w:ins>
  <w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r>
  <w:r><w:rPr><w:caps/></w:rPr><w:t>caps</w:t></w:r></w:p>
<w:p><w:hyperlink r:id="rId4"><w:r><w:t>site</w:t></w:r></w:hyperlink>
  <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> HYPERLINK "https://b.example/" \\l "x" </w:instrText></w:r>
  <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>field</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
  <w:fldSimple w:instr="PAGE"><w:r><w:t>7</w:t></w:r></w:fldSimple></w:p>
{item(1, 0, "one")}{item(1, 1, "one a")}{item(1, 1, "one b")}{item(1, 0, "two")}{item(1, 1, "two a")}
{item(1, 2, "two a I")}{item(2, 0, "bullet")}{item(3, 0, "restarted")}{item(3, 0, "next")}
<w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblLook w:firstRow="1" w:noHBand="0"/></w:tblPr>
  <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/><w:gridCol w:w="1000"/></w:tblGrid>
  <w:tr>{cell("wide", '<w:gridSpan w:val="2"/>')}{cell("tall", '<w:vMerge w:val="restart"/>')}</w:tr>
  <w:tr>{cell("a")}{cell("b", '<w:shd w:fill="112233"/>')}{cell("", "<w:vMerge/>")}</w:tr></w:tbl>
<w:p><w:r><w:drawing><wp:inline>{picture}</wp:inline></w:drawing></w:r></w:p>
<w:p><w:r><w:t>before</w:t></w:r><w:r><w:br w:type="page"/></w:r><w:r><w:t>after</w:t></w:r></w:p>
<w:p><w:r><mc:AlternateContent>
  <mc:Choice Requires="wps"><w:drawing><wp:anchor><wps:txbx><w:txbxContent><w:p><w:r><w:t>boxed</w:t></w:r></w:p></w:txbxContent></wps:txbx></wp:anchor></w:drawing></mc:Choice>
  <mc:Fallback><w:pict><w:txbxContent><w:p><w:r><w:t>boxed</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback>
</mc:AlternateContent></w:r></w:p>
<w:sdt><w:sdtContent><w:p><w:r><w:t>controlled</w:t></w:r></w:p></w:sdtContent></w:sdt>
<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:left="1440" w:right="1440"/></w:sectPr>"""
    office = "http://schemas.openxmlformats.org"
    document = f"""<?xml version="1.0"?>
<w:document xmlns:w="{WORD}" xmlns:r="{RELATION}" xmlns:a="{DRAWING}" xmlns:wp="{office}/drawingml/2006/wordprocessingDrawing"
  xmlns:pic="{office}/drawingml/2006/picture" xmlns:mc="{office}/markup-compatibility/2006" xmlns:wps="urn:wps">
<w:body>{body}</w:body></w:document>"""
    write_zip(
        "sample.docx",
        {
            "_rels/.rels": relations(("rId1", "officeDocument", "word/document.xml", False)),
            "word/document.xml": document,
            "word/_rels/document.xml.rels": relations(
                ("rId1", "styles", "styles.xml", False),
                ("rId2", "numbering", "numbering.xml", False),
                ("rId3", "theme", "theme/theme1.xml", False),
                ("rId4", "hyperlink", "https://a.example/", True),
                ("rId5", "image", "media/image1.png", False),
            ),
            "word/styles.xml": styles,
            "word/numbering.xml": numbering,
            "word/theme/theme1.xml": theme,
            "word/media/image1.png": png(),
        },
    )


def compound_file(name, streams):
    """A minimal OLE2 file: 512-byte sectors, one FAT sector, no small streams."""
    end, free, fat_mark = 0xFFFFFFFE, 0xFFFFFFFF, 0xFFFFFFFD
    fat, sectors, entries = [fat_mark], [], []
    entry_sectors = (len(streams) + 1 + 3) // 4
    fat += [index + 2 for index in range(entry_sectors - 1)] + [end]
    for data in streams.values():
        # Below 4096 bytes a stream would belong in the small ones.
        data = data.ljust(4096, b"\0")
        count = (len(data) + 511) // 512
        entries.append((len(fat), len(data)))
        fat += [len(fat) + index + 1 for index in range(count - 1)] + [end]
        sectors.append(data.ljust(count * 512, b"\0"))

    def entry(title, kind, start, size, right=free, child=free):
        units = (title + "\0").encode("utf-16-le")
        return (
            units.ljust(64, b"\0")
            + struct.pack("<HBBIII", len(units), kind, 1, free, right, child)
            + bytes(36)
            + struct.pack("<IQ", start, size)
        )

    directory = entry("Root Entry", 5, end, 0, child=1)
    for index, (title, (start, size)) in enumerate(zip(streams, entries)):
        right = index + 2 if index + 1 < len(entries) else free
        directory += entry(title, 2, start, size, right=right)
    header = bytes.fromhex("D0CF11E0A1B11AE1") + bytes(16)
    header += struct.pack("<HHHHH", 0x3E, 3, 0xFFFE, 9, 6) + bytes(6)
    header += struct.pack("<IIIIIIIII", 0, 1, 1, 0, 4096, end, 0, end, 0) + struct.pack("<I", 0)
    header = header.ljust(512, b"\xff")
    fat_sector = struct.pack(f"<{len(fat)}I", *fat).ljust(512, b"\xff")
    data = header + fat_sector + directory.ljust(entry_sectors * 512, b"\0") + b"".join(sectors)
    (HERE / name).write_bytes(data)


def old_doc():
    narrow = "Caf\u00e9 \u201cquoted\u201d\rA\x07B\x07\x07".encode("cp1252")
    wide = "Tab\there \u03a9\x0b\x13 HYPERLINK x \x14link\x15\x01\x0cNext\r".encode("utf-16-le")
    lengths = [len(narrow), len(wide) // 2]
    fib = bytearray(0x200)
    struct.pack_into("<HH", fib, 0, 0xA5EC, 0xC1)
    struct.pack_into("<H", fib, 0x0A, 0x0200)
    struct.pack_into("<I", fib, 0x4C, sum(lengths))
    pieces = struct.pack("<III", 0, lengths[0], sum(lengths))
    pieces += struct.pack("<HIH", 0, 0x200 * 2 | 0x40000000, 0)
    pieces += struct.pack("<HIH", 0, 0x200 + len(narrow), 0)
    table = b"\x01\x02\x00\xaa\xbb" + b"\x02" + struct.pack("<I", len(pieces)) + pieces
    struct.pack_into("<II", fib, 0x1A2, 0, len(table))
    compound_file("old.doc", {"WordDocument": bytes(fib) + narrow + wide, "1Table": table})


if __name__ == "__main__":
    styles_xlsx()
    charts_xlsx()
    by_hand_xlsx()
    view_xlsx()
    book_xls()
    sample_docx()
    old_doc()
