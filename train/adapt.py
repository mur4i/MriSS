"""Can the upscaler teach itself one game using only the low-resolution frames that game shows?

It learns 270p -> 540p on early frames, where the answer is known, and is judged on 540p -> 1080p of later frames.
usage: adapt.py WEIGHTS.bin VIDEO.mp4 STEPS
       adapt.py WEIGHTS.bin LEARN.npy STEPS JUDGE.npy   (separate places)"""
import subprocess, sys, time

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

path, video, steps = sys.argv[1], sys.argv[2], int(sys.argv[3])
torch.manual_seed(6)


class Net(nn.Module):
    def __init__(self, blob):
        super().__init__()
        features, layers = np.frombuffer(blob[:8], np.uint32)
        sizes = [3] + [int(features)] * (int(layers) + 1) + [12]
        self.convs = nn.ModuleList(nn.Conv2d(a, b, 3, padding=1, padding_mode="replicate") for a, b in zip(sizes, sizes[1:]))
        data, at = np.frombuffer(blob[8:], np.float32), 0
        for conv in self.convs:
            o, i = conv.weight.shape[0] // 4, -(-conv.weight.shape[1] // 4)
            w = torch.from_numpy(data[at : at + o * 9 * i * 16].copy()).reshape(o, 9, i, 4, 4).permute(0, 4, 2, 3, 1)
            conv.weight.data = w.reshape(o * 4, i * 4, 3, 3)[:, : conv.weight.shape[1]].contiguous()
            at += o * 9 * i * 16
            conv.bias.data = torch.from_numpy(data[at : at + o * 4].copy())
            at += o * 4

    def forward(self, x):
        h = x
        for conv in self.convs[:-1]:
            h = F.relu(conv(h))
        return F.interpolate(x, scale_factor=2, mode="bilinear", align_corners=False) + F.pixel_shuffle(self.convs[-1](h), 2)


if video.endswith(".npy"):
    learn, judge = np.load(video), np.load(sys.argv[4])
    full, split = torch.from_numpy(np.concatenate([learn, judge])).permute(0, 3, 1, 2), len(learn) - 3
else:
    raw = subprocess.run(["ffmpeg", "-v", "error", "-i", video, "-vf", "fps=6", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True).stdout
    full = torch.from_numpy(np.frombuffer(raw, np.uint8).copy().reshape(-1, 1080, 1920, 3)).permute(0, 3, 1, 2)
    split = int(len(full) * 0.6)
quantize = lambda t: (t * 255).round() / 255
half = torch.cat([quantize(F.avg_pool2d(f[None].cuda().float() / 255, 2)) for f in full])
height, width = half.shape[2:]
side = min(192, height // 4 * 4)
net = Net(open(path, "rb").read()).cuda()


@torch.no_grad()
def score():
    rows = []
    for i in range(split + 3, len(full)):
        truth, x = full[i : i + 1].cuda().float() / 255, half[i : i + 1]
        rows.append([-10 * torch.log10(((y.clamp(0, 1) - truth) ** 2).mean()).item() for y in (F.interpolate(x, scale_factor=2, mode="bicubic", align_corners=False), net(x))])
    return np.mean(rows, 0)


cubic, generic = score()
print(f"{split} frames to learn from, {len(full) - split - 3} later frames to judge\nbicubic {cubic:.2f} dB, generic network {generic:.2f} dB", flush=True)
opt = torch.optim.Adam(net.parameters(), 3e-4)
schedule = torch.optim.lr_scheduler.CosineAnnealingLR(opt, steps)
start = time.time()
for step in range(1, steps + 1):
    i = torch.randint(split if not video.endswith(".npy") else split + 3, (16,)).tolist()
    ys, xs = (torch.randint((height - side) // 2 + 1, (16,)) * 2).tolist(), (torch.randint((width - side) // 2 + 1, (16,)) * 2).tolist()
    y = torch.stack([half[a, :, b : b + side, c : c + side] for a, b, c in zip(i, ys, xs)])
    p = net(quantize(F.avg_pool2d(y, 2)))
    loss = ((p - y) ** 2 + 1e-6).sqrt().mean()
    opt.zero_grad(set_to_none=True)
    loss.backward()
    opt.step()
    schedule.step()
    if step in (steps // 10, steps // 3, steps):
        print(f"after {time.time() - start:.0f}s of self-teaching: {score()[1]:.2f} dB", flush=True)
