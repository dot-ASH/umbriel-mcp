from PIL import Image, ImageDraw, ImageFont
import sys
font_path = "/usr/share/fonts/noto/NotoSans-Regular.ttf"
def render(width, height, size, out):
    img = Image.new("RGB", (width, height), (24, 28, 34))
    d = ImageDraw.Draw(img)
    f = ImageFont.truetype(font_path, size)
    d.text((60, 60), "Umbriel OCR Probe", font=f, fill=(235, 235, 235))
    x = 60
    for label in ("Settings", "Save", "Cancel"):
        w = d.textlength(label, font=f)
        d.rounded_rectangle((x - 12, 150, x + w + 12, 150 + size + 24), radius=6, fill=(60, 70, 90))
        d.text((x, 162), label, font=f, fill=(250, 250, 250))
        x += int(w) + 70
    d.text((60, 270), "quick brown fox 12345", font=f, fill=(200, 210, 220))
    d.text((60, 340), "Open File", font=f, fill=(200, 210, 220))
    img.save(out)
def render_unsaved_changes_dialog(size, out):
    img = Image.new("RGB", (1200, 420), (36, 36, 40))
    d = ImageDraw.Draw(img)
    f = ImageFont.truetype(font_path, size)
    d.text((40, 30), "Save changes to \u201cQuarterly Report v2.3 \u2013 final.backup.docx\u201d before closing?", font=f, fill=(230, 230, 230))
    d.text((40, 80), "Launch options\u2026", font=f, fill=(200, 200, 210))
    d.text((40, 120), "Open Recent\u2026", font=f, fill=(200, 200, 210))
    x = 40
    for label in ("Don\u2019t Save", "Cancel", "Save"):
        w = d.textlength(label, font=f)
        d.rounded_rectangle((x - 12, 200, x + w + 12, 200 + size + 20), radius=5, fill=(64, 64, 72))
        d.text((x, 210), label, font=f, fill=(245, 245, 245))
        x += int(w) + 60
    d.text((40, 300), "Quarterly Report v2.3 \u2013 final.backup.docx", font=f, fill=(180, 190, 200))
    img.save(out)
def render_small_settings_labels(size, out):
    img = Image.new("RGB", (900, 300), (250, 250, 250))
    d = ImageDraw.Draw(img)
    f = ImageFont.truetype(font_path, size)
    y = 20
    for label in ("Keyboard shortcuts", "Show hidden files", "Sort folders before files", "Restore defaults", "Single-click to open items"):
        d.text((30, y), label, font=f, fill=(110, 110, 118))
        y += size + 14
    img.save(out)
out = sys.argv[1] if len(sys.argv) > 1 else "/tmp/ocrfix"
render(3840, 1080, 16, f"{out}/ocr-ui-wide.png")
render(1280, 420, 28, f"{out}/big28.png")
render_unsaved_changes_dialog(14, f"{out}/ocr-unsaved-changes-dialog.png")
render_small_settings_labels(9, f"{out}/ocr-small-settings-labels.png")
