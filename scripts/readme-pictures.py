# Lays the app's own drawings (made by its picture_ tests, with made-up
# content) out on a backdrop for the README. Usage: compose.py <shots> <out>
import os, sys
from PIL import Image, ImageDraw, ImageFilter, ImageFont

shots, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)

def load(name):
    p = os.path.join(shots, name + '.png')
    return Image.open(p).convert('RGBA') if os.path.exists(p) else None

def backdrop(w, h, a=(24, 32, 58), b=(58, 30, 72)):
    """A soft diagonal gradient with two glows, like a wallpaper."""
    bg = Image.new('RGB', (w, h))
    px = bg.load()
    for y in range(h):
        for x in range(0, w):
            t = (x / w * 0.6 + y / h * 0.4)
            px[x, y] = tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))
    glow = Image.new('RGBA', (w, h), (0, 0, 0, 0))
    g = ImageDraw.Draw(glow)
    g.ellipse((int(w * 0.05), int(-h * 0.3), int(w * 0.55), int(h * 0.6)), fill=(70, 140, 255, 70))
    g.ellipse((int(w * 0.55), int(h * 0.3), int(w * 1.1), int(h * 1.3)), fill=(255, 90, 170, 55))
    glow = glow.filter(ImageFilter.GaussianBlur(min(w, h) // 5))
    bg = bg.convert('RGBA')
    bg.alpha_composite(glow)
    return bg

def rounded(img, r):
    m = Image.new('L', img.size, 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, img.size[0] - 1, img.size[1] - 1), r, fill=255)
    a = img.getchannel('A')
    from PIL import ImageChops
    img.putalpha(ImageChops.multiply(a, m))
    return img

def place(bg, img, x, y, shadow=True):
    if shadow:
        s = Image.new('RGBA', (img.size[0] + 80, img.size[1] + 80), (0, 0, 0, 0))
        sm = Image.new('RGBA', img.size, (0, 0, 0, 150))
        sm.putalpha(img.getchannel('A').point(lambda v: v * 150 // 255))
        s.alpha_composite(sm, (40, 52))
        s = s.filter(ImageFilter.GaussianBlur(18))
        bg.alpha_composite(s, (x - 40, y - 40))
    bg.alpha_composite(img, (x, y))

def font(size, bold=False):
    for f in (['segoeuib.ttf'] if bold else []) + ['segoeui.ttf']:
        try:
            return ImageFont.truetype(f, size)
        except OSError:
            pass
    return ImageFont.load_default()

def label(bg, text, x, y, size=30, bold=True, fill=(255, 255, 255, 235), anchor='la'):
    ImageDraw.Draw(bg).text((x, y), text, font=font(size, bold), fill=fill, anchor=anchor)

def scaled(img, f):
    return img.resize((int(img.size[0] * f), int(img.size[1] * f)), Image.LANCZOS)

def save(img, name):
    img.convert('RGB').save(os.path.join(out, name + '.png'), optimize=True)
    print('wrote', name)

def card(img, pad, a=None, b=None, r=28):
    w, h = img.size[0] + 2 * pad, img.size[1] + 2 * pad
    bg = backdrop(w, h, *(x for x in (a, b) if x)) if a else backdrop(w, h)
    place(bg, img, pad, pad)
    return bg

# --- every drawing on its own backdrop
singles = {
    'tab-music': 'island-music', 'tab-calendar': 'island-calendar', 'tab-screentime': 'island-screentime',
    'tab-controls': 'island-controls', 'tab-widgets': 'island-widgets', 'tab-notes': 'island-notes',
    'tab-todo': 'island-todo', 'tab-taskmgr': 'island-tasks', 'tab-tools': 'island-tools',
    'tab-notifications': 'island-notifications', 'tab-clipboard': 'island-clipboard', 'tab-search': 'island-search',
    'tab-shelf': 'island-shelf', 'tab-ai': 'island-apps', 'tab-wallpapers': 'island-wallpapers',
}
def island(img, r=44):
    """A tab is drawn without the island's dark glass: put it under."""
    back = Image.new('RGBA', img.size, (0, 0, 0, 0))
    ImageDraw.Draw(back).rounded_rectangle((0, 0, img.size[0] - 1, img.size[1] - 1), r, fill=(13, 13, 17, 244))
    back.alpha_composite(img)
    return back

tabs = {}
for src, dst in singles.items():
    im = load(src)
    if im:
        tabs[dst] = island(im)

# --- the island: a grid of its tabs
order = ['island-music', 'island-calendar', 'island-controls', 'island-screentime', 'island-widgets', 'island-notifications',
         'island-todo', 'island-notes', 'island-tasks', 'island-tools', 'island-shelf', 'island-clipboard']
grid = [tabs[n] for n in order if n in tabs]
if grid:
    cols = 2
    cw = max(i.size[0] for i in grid)
    ch = max(i.size[1] for i in grid)
    gap, pad = 48, 70
    rows = (len(grid) + cols - 1) // cols
    W, H = cols * cw + (cols - 1) * gap + 2 * pad, rows * ch + (rows - 1) * gap + 2 * pad
    bg = backdrop(W, H)
    for k, im in enumerate(grid):
        x = pad + (k % cols) * (cw + gap) + (cw - im.size[0]) // 2
        y = pad + (k // cols) * (ch + gap)
        place(bg, im, x, y)
    save(bg, 'island-tabs')

for name in ['island-music', 'island-controls', 'island-screentime', 'island-calendar', 'island-clipboard', 'island-search']:
    if name in tabs:
        save(card(tabs[name], 60), name)

# --- Clip Bar, smart shelf, drop shelf, clipboard window
bar, smart, drop, board, banner, closed = load('shelf_bar'), load('smart_shelf'), load('drop_shelf'), load('clipboard_window'), load('banner-long-1'), load('closed')
for n, im in [('clip-bar', bar), ('smart-shelf', smart), ('drop-shelf', drop), ('clipboard-window', board), ('notification', banner)]:
    if im:
        save(card(im, 60), n)

# --- the hero: the island open on music, below it the clipboard window,
# the smart shelf and the drop shelf, and the Clip Bar at the bottom
if bar and tabs.get('island-music'):
    music = tabs['island-music']
    b = scaled(board, 0.62) if board else None
    W, gap = 2360, 70
    row_h = max(x.size[1] for x in (b, smart, drop) if x)
    H = 60 + music.size[1] + gap + row_h + gap + bar.size[1] + 50
    bg = backdrop(W, H, (18, 26, 52), (64, 28, 78))
    place(bg, music, (W - music.size[0]) // 2, 60)
    y = 60 + music.size[1] + gap
    row = [x for x in (b, smart, drop) if x]
    total = sum(x.size[0] for x in row) + 110 * (len(row) - 1)
    x = (W - total) // 2
    for im in row:
        place(bg, im, x, y + (row_h - im.size[1]) // 2)
        x += im.size[0] + 110
    place(bg, bar, (W - bar.size[0]) // 2, H - bar.size[1] - 50)
    save(bg, 'hero')

# --- Settings, light on a backdrop
for n in ['settings-general', 'settings-island', 'settings-clipbar', 'settings-mouse', 'settings-data']:
    im = load(n)
    if im:
        save(card(rounded(im, 24), 60), n)
