# Draws the app icon: a white rounded square with a blue outline and a
# happy robot face (^ ^ eyes, a smile, pink blush). Writes res/totthodhara.ico
# (every size Windows asks for, each drawn on its own: small ones get bolder
# lines and no blush) and assets/app.png. The package logos in
# package/content stay: a new package means a new certificate (CLAUDE.md).
#
#   python scripts/make-icon.py
import os
from PIL import Image, ImageDraw

WHITE, BLUE, NAVY, BLUSH = (255, 255, 255, 255), (30, 111, 232, 255), (27, 37, 89, 255), (255, 180, 192, 255)

def quad(p0, p1, p2, n=400):
    return [((1-t)**2*p0[0]+2*(1-t)*t*p1[0]+t*t*p2[0], (1-t)**2*p0[1]+2*(1-t)*t*p1[1]+t*t*p2[1]) for t in (i/n for i in range(n+1))]

def stroke(d, pts, w, col):
    for x, y in pts:
        d.ellipse((x-w/2, y-w/2, x+w/2, y+w/2), fill=col)

def icon(size):
    S = 8
    N = size * S
    im = Image.new('RGBA', (N, N), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    u = N / 128.0  # design is 128 units
    small = size <= 24
    mid = size <= 48
    out = (9 if small else 7 if mid else 5) * u
    m = 4 * u + out / 2
    d.rounded_rectangle((m, m, N-m, N-m), radius=34*u, fill=WHITE, outline=BLUE, width=int(out))
    eye_w = (13 if small else 10 if mid else 8) * u
    # eyes: ^ ^ arcs around y 58
    for cx in (-21, 21):
        stroke(d, quad(((64+cx-11)*u, 64*u), ((64+cx)*u, 44*u), ((64+cx+11)*u, 64*u)), eye_w, NAVY)
    if not small:
        d.ellipse(((64-37-9)*u, 79*u, (64-37+9)*u, 89*u), fill=BLUSH)
        d.ellipse(((64+37-9)*u, 79*u, (64+37+9)*u, 89*u), fill=BLUSH)
        stroke(d, quad((52*u, 82*u), (64*u, 96*u), (76*u, 82*u)), (7 if mid else 6)*u, NAVY)
    else:
        stroke(d, quad((54*u, 84*u), (64*u, 96*u), (74*u, 84*u)), 11*u, NAVY)
    return im.resize((size, size), Image.LANCZOS)

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]

if __name__ == "__main__":
    imgs = [icon(s) for s in SIZES]
    imgs[-1].save(os.path.join(ROOT, "res", "totthodhara.ico"), sizes=[(s, s) for s in SIZES], append_images=imgs[:-1])
    imgs[-1].save(os.path.join(ROOT, "assets", "app.png"))
