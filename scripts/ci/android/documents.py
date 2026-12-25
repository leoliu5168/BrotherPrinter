#!/usr/bin/env python3
"""Makes the documents that the test prints:  documents.py <empty folder>

Needs Chrome and the packages in requirements.txt. index.tsv lists file, name to show, type and pages.
"""
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from docx import Document
from docx.oxml.ns import qn
from docx.shared import Cm, Pt
from openpyxl import Workbook
from openpyxl.styles import Border, Font, Side
from PIL import Image, ImageDraw
from pptx import Presentation

ROOT = Path(__file__).resolve().parents[3]
OFFICE = "application/vnd.openxmlformats-officedocument."
TEXT = (
    "本季的目標是把等待的時間縮短一半，並且讓第一次使用的人不用看說明書也能完成工作。"
    "我們在三個分店各試了兩個星期，每天記錄開機、選檔、送出與取件的時間，"
    "再和原本的流程比較。Printing should just work, 100% of the time. "
)
STYLE = """
@page { size: A4; margin: 18mm } @page wide { size: A4 landscape; margin: 15mm }
body { font: 12pt/1.7 'Noto Sans CJK TC', sans-serif; margin: 0 } h1 { font-size: 26pt } section { break-after: page }
section:last-child { break-after: auto } section.wide { page: wide }
table { border-collapse: collapse; width: 100% } td, th { border: 1px solid #333; padding: 4px 8px; text-align: right }
.bar { height: 14px; background: linear-gradient(90deg, #111, #eee); margin: 3mm 0 } small { font-size: 6pt }
"""


def table(rows):
    cells = "".join(f"<tr><td>項目 {r}</td><td>{r * 137:,}</td><td>{r * 7 % 100}%</td></tr>" for r in range(1, rows))
    return f"<table><tr><th>名稱</th><th>金額</th><th>比例</th></tr>{cells}</table>"


def html(sections):
    return f'<!doctype html><html lang="zh-Hant"><meta charset="utf-8"><title>文件</title><style>{STYLE}</style>{"".join(sections)}'


def report():
    return html([
        f"<section><h1>季度報告</h1>{f'<p>{TEXT * 2}</p>' * 3}<div class=bar></div><small>{TEXT}</small></section>",
        f"<section class=wide><h1>各店金額（橫向）</h1>{table(14)}</section>",
        f"<section><h1>附錄</h1>{table(24)}</section>",
    ])


def long():
    return html([f"<section><h1>第 {n} 章</h1>{f'<p>{TEXT * 2}</p>' * 5}</section>" for n in range(1, 41)])


def pdf(text, target):
    chrome = os.environ.get("CHROME") or shutil.which("google-chrome") or shutil.which("chromium")
    if not chrome:
        sys.exit("no Chrome: set CHROME")
    with tempfile.TemporaryDirectory() as folder:
        page = Path(folder, "page.html")
        page.write_text(text, encoding="utf-8")
        subprocess.run(
            [chrome, "--headless", "--no-sandbox", "--disable-gpu", "--no-pdf-header-footer", f"--user-data-dir={folder}/chrome",
             f"--print-to-pdf={target}", page.as_uri()],
            check=True, stderr=subprocess.DEVNULL, timeout=120,
        )


def photo(target):
    """As a phone takes it: the pixels lie on their side and a mark in the file says so."""
    upright = Image.new("RGB", (3024, 4032))
    draw = ImageDraw.Draw(upright)
    for y in range(0, 4032, 8):
        draw.rectangle([0, y, 3024, y + 8], fill=(40 + y // 32, 90 + y // 40, 200 - y // 34))
    draw.ellipse([2100, 300, 2700, 900], fill=(255, 230, 120))
    draw.polygon([(0, 4032), (1200, 1900), (2300, 4032)], fill=(50, 70, 50))
    draw.rectangle([200, 200, 900, 420], fill="white")
    exif = Image.Exif()
    exif[0x0112] = 6
    upright.transpose(Image.Transpose.ROTATE_90).save(target, quality=88, exif=exif)


def letter(target, picture):
    doc = Document()
    style = doc.styles["Normal"]
    style.font.name, style.font.size = "Calibri", Pt(12)
    style.element.rPr.rFonts.set(qn("w:eastAsia"), "新細明體")
    section = doc.sections[0]
    section.page_width, section.page_height = Cm(21), Cm(29.7)
    doc.add_heading("會議紀錄", 0)
    for _ in range(3):
        doc.add_paragraph(TEXT * 2)
    doc.add_picture(str(picture), width=Cm(6))
    grid = doc.add_table(rows=1, cols=3, style="Table Grid")
    grid.rows[0].cells[0].text, grid.rows[0].cells[1].text, grid.rows[0].cells[2].text = "事項", "負責人", "期限"
    for n in range(1, 9):
        cells = grid.add_row().cells
        cells[0].text, cells[1].text, cells[2].text = f"第 {n} 項工作", "王小明", f"12/{n + 10}"
    doc.add_page_break()
    doc.add_heading("第二頁", 1)
    doc.add_paragraph(TEXT * 3, style="List Bullet")
    doc.save(target)


def sheet(target):
    book = Workbook()
    page = book.active
    page.title = "支出"
    page.append(["日期", "項目", "金額", "備註"])
    for n in range(1, 41):
        page.append([f"2026/12/{n % 30 + 1}", f"項目 {n}", n * 137.5, "已付款" if n % 3 else ""])
    line = Side(style="thin")
    for row in page["A1:D41"]:
        for cell in row:
            cell.border = Border(line, line, line, line)
    for cell in page[1]:
        cell.font = Font(bold=True)
    page.column_dimensions["B"].width = 24
    book.save(target)


def slides(target):
    show = Presentation()
    for n in range(1, 4):
        slide = show.slides.add_slide(show.slide_layouts[1])
        slide.shapes.title.text = f"簡報第 {n} 頁"
        slide.placeholders[1].text = "先說結論\n再說原因\n" + TEXT
    show.save(target)


def main():
    out = Path(sys.argv[1]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    pdf(report(), out / "report.pdf")
    pdf(long(), out / "long.pdf")
    (out / "page.html").write_text(report(), encoding="utf-8")
    photo(out / "photo.jpg")
    with Image.open(out / "photo.jpg") as big:
        small = out / "small.png"
        big.resize((600, 450)).save(small)
    letter(out / "letter.docx", small)
    small.unlink()
    sheet(out / "sheet.xlsx")
    slides(out / "slides.pptx")
    (out / "note.txt").write_text("購物清單\n\n" + "\n".join(f"{n}. 牛奶、雞蛋、吐司" for n in range(1, 30)), encoding="utf-8")
    shutil.copy(ROOT / "crates/bp-print/tests/data/locked-aes256.pdf", out / "locked.pdf")
    index = [
        ("report.pdf", "季度報告 (最終版).pdf", "application/pdf", 3),
        ("long.pdf", "使用手冊.pdf", "application/pdf", 40),
        ("locked.pdf", "薪資單.pdf", "application/pdf", 1),
        ("letter.docx", "會議紀錄 12月.docx", OFFICE + "wordprocessingml.document", 2),
        ("sheet.xlsx", "支出.xlsx", OFFICE + "spreadsheetml.sheet", 0),
        ("slides.pptx", "簡報.pptx", OFFICE + "presentationml.presentation", 3),
        ("photo.jpg", "IMG_20261224.jpg", "image/jpeg", 1),
        ("note.txt", "購物清單.txt", "text/plain", 1),
        ("page.html", "網頁", "text/html", 0),
    ]
    text = "".join("\t".join(map(str, entry)) + "\n" for entry in index)
    (out / "index.tsv").write_text(text, encoding="utf-8")


main()
