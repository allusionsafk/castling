"""Draws the Castling icon: a tile of each colour, sitting on the other's side."""
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).parent
S = 1024
MIST, GREEN, AMBER, INK = "#EEF2EE", "#174839", "#F5B83D", "#0E1C17"


def draw() -> Image.Image:
    board = Image.new("RGBA", (S, S))
    d = ImageDraw.Draw(board)
    d.rectangle((0, 0, S // 2, S), fill=MIST)
    d.rectangle((S // 2, 0, S, S), fill=GREEN)
    # Each piece has crossed the middle and kept going.
    d.rounded_rectangle((400, 190, 860, 450), 70, fill=AMBER)
    d.rounded_rectangle((164, 574, 624, 834), 70, fill=INK)
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle((32, 32, S - 32, S - 32), 210, fill=255)
    out = Image.new("RGBA", (S, S))
    out.paste(board, mask=mask)
    return out


icon = draw()
icon.resize((256, 256), Image.LANCZOS).save(HERE / "icon.png", optimize=True)
icon.save(HERE / "icon.ico", sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
