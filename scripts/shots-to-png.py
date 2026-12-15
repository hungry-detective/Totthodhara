import os, re, sys
from PIL import Image
d = sys.argv[1]
for f in os.listdir(d):
    m = re.match(r'(.*)-(\d+)x(\d+)\.raw$', f)
    if m:
        w, h = int(m[2]), int(m[3])
        Image.frombytes('RGBA', (w, h), open(os.path.join(d, f), 'rb').read(), 'raw', 'BGRA').save(os.path.join(d, m[1] + '.png'))
        os.remove(os.path.join(d, f))
        print(m[1], w, h)
