"""Builds the training set: CC0 panoramas from Poly Haven seen through a game-like camera, plus drawn HUD and geometry.

Every patch is stored at 4x the network input, so inputs can be made with or without anti-aliasing, like real games."""
import io, json, math, random, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F
from PIL import Image, ImageDraw, ImageFont

Image.MAX_IMAGE_PIXELS = None
OUT = Path(sys.argv[1])
TRAIN, TEST, PATCH = 96, 12, 512
FONTS = ["arial.ttf", "arialbd.ttf", "consola.ttf", "seguisb.ttf", "verdana.ttf", "impact.ttf", "georgia.ttf", "bahnschrift.ttf"]


def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "dataset-fetch/1.0"})
    with urllib.request.urlopen(request, timeout=180) as r:
        return r.read()


def view(pano, yaw, pitch, fov, w, h):
    """Perspective view, supersampled 2x."""
    W, H = w * 2, h * 2
    f = 0.5 * W / math.tan(math.radians(fov) / 2)
    y, x = torch.meshgrid(torch.arange(H) + 0.5 - H / 2, torch.arange(W) + 0.5 - W / 2, indexing="ij")
    d = F.normalize(torch.stack([x, y, torch.full_like(x, f)], -1), dim=-1)
    cp, sp = math.cos(pitch), math.sin(pitch)
    dy, dz = d[..., 1] * cp - d[..., 2] * sp, d[..., 1] * sp + d[..., 2] * cp
    lon = torch.atan2(d[..., 0], dz) + yaw
    lon = torch.remainder(lon + math.pi, 2 * math.pi) - math.pi
    grid = torch.stack([lon / math.pi, torch.asin(dy.clamp(-1, 1)) / (math.pi / 2)], -1)
    out = F.grid_sample(pano, grid[None], mode="bilinear", padding_mode="border", align_corners=False)
    return F.avg_pool2d(out, 2)


def panorama(slug):
    try:
        raw = get(json.loads(get(f"https://api.polyhaven.com/files/{slug}"))["tonemapped"]["url"])
        return slug, raw
    except Exception as e:
        return slug, e


def patches(raw, rng):
    image = Image.open(io.BytesIO(raw)).convert("RGB")
    if image.width > 16384:
        image = image.resize((16384, 8192), Image.BOX)
    pano = torch.from_numpy(np.array(image)).permute(2, 0, 1)[None].float()
    found = []
    for i in range(5):
        v = view(pano, rng.uniform(-math.pi, math.pi), rng.uniform(-0.35, 0.25), rng.uniform(55, 95), 2560, 1536)[0]
        v = (v + 0.5).clamp(0, 255).byte()
        for _ in range(12):
            y, x = rng.randrange(1536 - PATCH), rng.randrange(2560 - PATCH)
            p = v[:, y : y + PATCH, x : x + PATCH]
            found.append((float(p.float().std()), p.permute(1, 2, 0).numpy().copy()))
    # Flat sky teaches nothing, so keep the busiest half.
    found.sort(key=lambda t: -t[0])
    return [p for _, p in found[:30]]


def drawn(background, rng):
    size = PATCH * 2
    base = Image.fromarray(background).resize((size, size), Image.BICUBIC) if rng.random() < 0.6 else Image.new("RGB", (size, size), tuple(rng.randrange(256) for _ in range(3)))
    draw = ImageDraw.Draw(base)
    color = lambda: tuple(rng.choice([rng.randrange(256), 0, 255]) for _ in range(3))
    point = lambda: (rng.randrange(-50, size + 50), rng.randrange(-50, size + 50))
    for _ in range(rng.randrange(6, 22)):
        kind = rng.randrange(5)
        if kind == 0:
            draw.polygon([point() for _ in range(rng.choice([3, 4]))], fill=color())
        elif kind == 1:
            draw.line([point(), point()], fill=color(), width=rng.choice([4, 6, 8, 12, 24]))
        elif kind == 2:
            (x, y), r = point(), rng.randrange(10, 180)
            draw.ellipse([x - r, y - r, x + r, y + r], fill=color() if rng.random() < 0.6 else None, outline=color(), width=rng.choice([4, 8, 14]))
        else:
            font = ImageFont.truetype("C:/Windows/Fonts/" + rng.choice(FONTS), rng.choice([44, 56, 72, 96, 130, 200]))
            text = "".join(rng.choice("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789%/:.-+ ") for _ in range(rng.randrange(4, 26)))
            draw.text(point(), text, font=font, fill=color(), stroke_width=rng.choice([0, 0, 4]), stroke_fill=(0, 0, 0))
    return np.array(base.resize((PATCH, PATCH), Image.BOX))


def main():
    rng = random.Random(6)
    slugs = sorted(json.loads(get("https://api.polyhaven.com/assets?t=hdris")))
    rng.shuffle(slugs)
    sets = {"test": slugs[:TEST], "train": slugs[TEST : TEST + TRAIN]}
    OUT.mkdir(parents=True, exist_ok=True)
    for name, chosen in sets.items():
        data = []
        # Small chunks keep only a few panoramas in memory at once.
        for i in range(0, len(chosen), 6):
            with ThreadPoolExecutor(6) as pool:
                for slug, raw in pool.map(panorama, chosen[i : i + 6]):
                    if isinstance(raw, Exception):
                        print("skip", slug, raw, flush=True)
                        continue
                    data += patches(raw, rng)
            print(name, i + 6, len(data), flush=True)
        data += [drawn(rng.choice(data), rng) for _ in range(len(data) // 4)]
        np.save(OUT / f"{name}.npy", np.stack(data))
        (OUT / f"{name}.txt").write_text("\n".join(chosen))
        print(name, len(data), flush=True)


main()
