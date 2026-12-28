"""Distills a heavy realism network into one light enough for weak GPUs.

The student sees a 640x360 image and predicts, per region, an affine recolor that is applied to the full image.
usage: realism.py TEACHER.pth FRAMES.npy PHOTOS.npy OUT_DIR FEATURES LAYERS CELL STEPS [BINS]
BINS > 1 lets the recolor also depend on brightness (a bilateral grid, as in HDRNet)."""
import sys, time
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
from PIL import Image

teacher_path, frames_path, photos_path, out = sys.argv[1], sys.argv[2], sys.argv[3], Path(sys.argv[4])
features, layers, cell, steps = map(int, sys.argv[5:9])
bins = int(sys.argv[9]) if len(sys.argv) > 9 else 1
torch.manual_seed(6)


class Residual(nn.Module):
    def __init__(self, c):
        super().__init__()
        self.block = nn.Sequential(nn.Conv2d(c, c, 3, 1, 1), nn.InstanceNorm2d(c), nn.ReLU(True), nn.Conv2d(c, c, 3, 1, 1), nn.InstanceNorm2d(c))

    def forward(self, x):
        return x + self.block(x)


class Teacher(nn.Module):
    """HyPER-GAN generator (MIT, github.com/stefanos50/HyPER-GAN)."""

    def __init__(self, b=64):
        super().__init__()
        down = lambda i, o: nn.Sequential(nn.Conv2d(i, o, 4, 2, 1), nn.InstanceNorm2d(o), nn.ReLU(True))
        up = lambda i, o: nn.Sequential(nn.ConvTranspose2d(i, o, 4, 2, 1), nn.InstanceNorm2d(o), nn.ReLU(True))
        self.enc1 = nn.Sequential(nn.Conv2d(3, b, 4, 2, 1), nn.ReLU(True))
        self.enc2, self.enc3 = down(b, b * 2), down(b * 2, b * 4)
        self.middle = nn.Sequential(*[Residual(b * 4) for _ in range(4)])
        self.dec3, self.dec2 = up(b * 4, b * 2), up(b * 4, b)
        self.dec1 = nn.Sequential(nn.ConvTranspose2d(b * 2, 3, 4, 2, 1), nn.Tanh())

    def forward(self, x):
        a = self.enc1(x * 2 - 1)
        b = self.enc2(a)
        y = self.dec3(self.middle(self.enc3(b)))
        y = self.dec2(torch.cat([y, b], 1))
        return (self.dec1(torch.cat([y, a], 1)) + 1) / 2


class Student(nn.Module):
    def __init__(self):
        super().__init__()
        self.first = nn.Conv2d(3 * cell * cell, features, 1)
        # Growing dilation lets a tiny network see enough of the scene to tell road from sky.
        self.body = nn.ModuleList(nn.Conv2d(features, features, 3, padding=d, dilation=d, padding_mode="replicate") for d in [1, 2, 4, 8, 1, 2, 4, 1][:layers])
        self.scene = nn.Linear(features, features)
        self.last = nn.Conv2d(features, 12 * bins, 1)
        nn.init.zeros_(self.last.weight)
        nn.init.zeros_(self.last.bias)

    def grid(self, x):
        h = F.relu(self.first(F.pixel_unshuffle(x, cell)))
        for i, conv in enumerate(self.body):
            h = h + F.relu(conv(h))
            if i == layers // 2:
                h = h + self.scene(h.mean((2, 3)))[:, :, None, None]
        return self.last(h)

    def forward(self, x, full=None):
        full = x if full is None else full
        if bins == 1:
            g = F.interpolate(self.grid(x), full.shape[2:], mode="bilinear", align_corners=False).unflatten(1, (3, 4))
        else:
            n, _, h, w = full.shape
            luma = (full * full.new_tensor([0.299, 0.587, 0.114])[:, None, None]).sum(1) * 2 - 1
            ys, xs = (torch.arange(h, device=full.device) * 2 + 1) / h - 1, (torch.arange(w, device=full.device) * 2 + 1) / w - 1
            at = torch.stack([xs.expand(n, h, w), ys[:, None].expand(n, h, w), luma], 3)[:, None]
            g = F.grid_sample(self.grid(x).unflatten(1, (12, bins)), at, padding_mode="border", align_corners=False)[:, :, 0].unflatten(1, (3, 4))
        return full + (g[:, :, :3] * full[:, None]).sum(2) + g[:, :, 3]


def psnr(a, b):
    return -10 * torch.log10(((a.clamp(0, 1) - b) ** 2).mean()).item()


load = lambda a: torch.from_numpy(np.ascontiguousarray(a)).permute(0, 3, 1, 2)
teacher = Teacher().cuda().half().eval()
teacher.load_state_dict(torch.load(teacher_path, map_location="cpu", weights_only=True))
frames = load(np.load(frames_path))
photos = F.avg_pool2d(load(np.load(photos_path, mmap_mode="r")[:2880:2]).float(), 2).byte()


@torch.no_grad()
def teach(x):
    return torch.cat([(teacher(b.cuda().half() / 255).float() * 255).round().byte() for b in x.split(4)])


held = 60
sets = [(frames[:-held - 30].cuda(), teach(frames[:-held - 30])), (photos.cuda(), teach(photos))]
test = (frames[-held:].cuda().float() / 255, teach(frames[-held:]).float() / 255)
net = Student().cuda()
opt = torch.optim.Adam(net.parameters(), 2e-3)
schedule = torch.optim.lr_scheduler.OneCycleLR(opt, 2e-3, total_steps=steps, pct_start=0.05)
print(sum(p.numel() for p in net.parameters()), "weights; untouched image scores", round(psnr(*test), 2), flush=True)
start = time.time()
for step in range(1, steps + 1):
    x, y = sets[step % 2]
    i = torch.randint(len(x), (4 if step % 2 == 0 else 10,), device="cuda")
    x, y = x[i].float() / 255, y[i].float() / 255
    if torch.rand(()) < 0.5:
        x, y = x.flip(3), y.flip(3)
    p = net(x)
    loss = (p - y).abs().mean() + 0.5 * (F.avg_pool2d(p, 8) - F.avg_pool2d(y, 8)).abs().mean()
    opt.zero_grad(set_to_none=True)
    loss.backward()
    opt.step()
    schedule.step()
    if step % (steps // 4) == 0:
        with torch.no_grad():
            print(f"{step} {time.time() - start:.0f}s held-out {np.mean([psnr(net(a[None]), b[None]) for a, b in zip(*test)]):.2f} dB", flush=True)
name = f"f{features}_l{layers}_c{cell}" + (f"_b{bins}" if bins > 1 else "")
torch.save(net.state_dict(), out / f"{name}.pth")
with torch.no_grad():
    rows = [(test[0][i : i + 1], test[1][i : i + 1]) for i in (5, 15, 25, 35, 45)]
    sheet = torch.cat([torch.cat([a, net(a).clamp(0, 1), b], 3)[0] for a, b in rows], 1)
    a = rows[0][0]
    Image.fromarray((sheet * 255).byte().permute(1, 2, 0).cpu().numpy()).save(out / f"{name}.png")
    x = a
    for _ in range(20): net.grid(x)
    torch.cuda.synchronize(); t = time.time()
    for _ in range(100): net.grid(x)
    torch.cuda.synchronize(); print(f"grid {(time.time() - t) * 10:.2f} ms (GPU shared)")
