from PIL import Image, ImageDraw
import math

def make(size):
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    cx = (size - 1) / 2.0
    cy = (size - 1) / 2.0
    r = size / 2.0 - 1
    # Dark disc
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(14, 18, 32, 255))
    # Orange 270-degree ring, gap at bottom (centered at 90 deg in PIL coords)
    ring_width = max(2, int(round(size * 0.11)))
    bbox = [cx - r, cy - r, cx + r, cy + r]
    d.arc(bbox, start=135, end=45, fill=(249, 115, 22, 255), width=ring_width)
    # Green needle at -45 degrees (up-right in screen coords)
    ang = math.radians(-45)
    tip_len = r * 0.78
    tip = (cx + math.cos(ang) * tip_len, cy + math.sin(ang) * tip_len)
    needle_width = max(2, int(round(size * 0.02)))
    d.line([ (cx, cy), tip ], fill=(46, 204, 113, 255), width=needle_width)
    # White hub
    hub_r = max(2, size * 0.09)
    d.ellipse([cx - hub_r, cy - hub_r, cx + hub_r, cy + hub_r], fill=(255, 255, 255, 255))
    return img

img = make(256)
sizes = [(256, 256), (64, 64), (48, 48), (32, 32), (24, 24), (16, 16)]
img.save("icon.ico", sizes=sizes)
print("wrote icon.ico")
