"""Optional artwork conversion. Normal Cargo builds use the checked-in ICOs."""
from pathlib import Path
import struct
import fitz

root = Path(__file__).parent
# Reference 14-DIP lock and 15-DIP toolbar art at Windows 96/120/144/192/288/384 DPI.
# Include standard 16/32/48/256 Windows icon sizes for native nearest-image scaling.
sizes = sorted({14, 15, 16, 18, 19, 21, 23, 28, 30, 32, 42, 45, 48, 56, 60, 256})
colors = {"dark": "#e1e4e8", "light": "#252a31", "muted-dark": "#9aa3ae", "muted-light": "#586370"}
for source in sorted(root.glob("*.svg")):
    for tone, color in colors.items():
        ink = ("#d7b26a" if tone.endswith("dark") else "#9a6b16") if source.stem == "folder" else color
        svg = source.read_text().replace("currentColor", ink).encode()
        document = fitz.open(stream=svg, filetype="svg")
        images = [document[0].get_pixmap(matrix=fitz.Matrix(size / 16, size / 16), alpha=True).tobytes("png") for size in sizes]
        offset = 6 + len(images) * 16
        entries = []
        for size, image in zip(sizes, images):
            entries.append(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(image), offset))
            offset += len(image)
        target = root / f"{source.stem}-{tone}.ico"
        target.write_bytes(struct.pack("<HHH", 0, 1, len(images)) + b"".join(entries) + b"".join(images) + (root / "LICENSE").read_bytes())
print(f"Converted reference and Octicons SVGs with PyMuPDF {fitz.VersionBind}.")
