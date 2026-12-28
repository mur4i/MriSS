"""Trains the 2x upscaler and exports its weights for shaders/neural.hlsl.

usage: train.py DATA_DIR OUT.bin FEATURES LAYERS STEPS"""
import sys, time
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

data_dir, out, features, layers, steps = Path(sys.argv[1]), Path(sys.argv[2]), *map(int, sys.argv[3:6])
torch.manual_seed(6)
dev = "cuda"


class Net(nn.Module):
    def __init__(self):
        super().__init__()
        sizes = [3] + [features] * (layers + 1) + [12]
        self.convs = nn.ModuleList(nn.Conv2d(a, b, 3, padding=1, padding_mode="replicate") for a, b in zip(sizes, sizes[1:]))
        nn.init.zeros_(self.convs[-1].weight)
        nn.init.zeros_(self.convs[-1].bias)

    def forward(self, x):
        h = x
        for conv in self.convs[:-1]:
            h = F.relu(conv(h))
        return F.interpolate(x, scale_factor=2, mode="bilinear", align_corners=False) + F.pixel_shuffle(self.convs[-1](h), 2)


def degrade(master, kind):
    """Input from the 4x master: 0 full anti-aliasing, 1 none, 2 soft like TAA."""
    if kind == 0:
        x = F.avg_pool2d(master, 4)
    elif kind == 1:
        x = F.avg_pool2d(master[:, :, 1:-1, 1:-1], 2, stride=4)
    else:
        k = torch.tensor([1.0, 2.5, 1.0], device=master.device)
        k = (k[:, None] * k[None] / k.sum() ** 2).expand(3, 1, 3, 3)
        x = F.conv2d(F.pad(F.avg_pool2d(master, 4), (1, 1, 1, 1), mode="replicate"), k, groups=3)
    return (x * 255).round() / 255


def psnr(a, b):
    return -10 * torch.log10(((a.clamp(0, 1) - b) ** 2).mean((1, 2, 3)).clamp_min(1e-10)).mean().item()


@torch.no_grad()
def evaluate(net, test):
    rows = []
    for kind in range(3):
        ours, cubic = [], []
        for i in range(0, len(test), 16):
            m = test[i : i + 16].to(dev).permute(0, 3, 1, 2).float() / 255
            hr, lr = F.avg_pool2d(m, 2), degrade(m, kind)
            ours.append(psnr(net(lr), hr))
            cubic.append(psnr(F.interpolate(lr, scale_factor=2, mode="bicubic", align_corners=False), hr))
        rows.append(f"{np.mean(cubic):.2f}->{np.mean(ours):.2f}")
    return "  ".join(f"{n} {r}" for n, r in zip(["aa", "no-aa", "soft"], rows))


train = torch.from_numpy(np.load(data_dir / "train.npy"))
test = torch.from_numpy(np.load(data_dir / "test.npy"))
train = train.to(dev)
net = Net().to(dev)
ema = {k: v.clone() for k, v in net.state_dict().items()}
opt = torch.optim.Adam(net.parameters(), 2e-3)
schedule = torch.optim.lr_scheduler.OneCycleLR(opt, 2e-3, total_steps=steps, pct_start=0.05)
batch, side = 24, 256
print(sum(p.numel() for p in net.parameters()), "weights,", len(train), "patches", flush=True)
start = time.time()
for step in range(1, steps + 1):
    index = torch.randint(len(train), (batch,)).tolist()
    ys, xs = (torch.randint((512 - side) // 4 + 1, (2, batch)) * 4).tolist()
    m = torch.stack([train[i, y : y + side, x : x + side] for i, y, x in zip(index, ys, xs)]).permute(0, 3, 1, 2).float() / 255
    if torch.rand(()) < 0.5:
        m = m.flip(3)
    m = torch.rot90(m, int(torch.randint(4, ())), (2, 3))
    third = [batch * 5 // 12, batch * 9 // 12]
    lr = torch.cat([degrade(part, k) for k, part in enumerate(m.tensor_split(third))])
    hr = F.avg_pool2d(m, 2)
    y = net(lr)
    # The gradient term keeps edges crisp where plain error would settle for a blur.
    edge = sum((torch.diff(y, dim=d) - torch.diff(hr, dim=d)).abs().mean() for d in (2, 3))
    loss = ((y - hr) ** 2 + 1e-6).sqrt().mean() + 0.5 * edge
    opt.zero_grad(set_to_none=True)
    loss.backward()
    nn.utils.clip_grad_norm_(net.parameters(), 1.0)
    opt.step()
    schedule.step()
    with torch.no_grad():
        for k, v in net.state_dict().items():
            ema[k].lerp_(v, 0.002 if step > 1000 else 0.05)
    if step % 5000 == 0 or step == steps:
        saved = {k: v.clone() for k, v in net.state_dict().items()}
        net.load_state_dict(ema)
        print(f"{step} {time.time() - start:.0f}s {evaluate(net, test)}", flush=True)
        # Shader order: per output vec4, per tap (row-major 3x3), per input vec4, a 4x4 matrix; then biases.
        blob = [np.array([features, layers], np.uint32).tobytes()]
        for conv in net.convs:
            w, b = conv.weight.detach().cpu(), conv.bias.detach().cpu()
            w = F.pad(w, (0, 0, 0, 0, 0, -w.shape[1] % 4))
            o, i = w.shape[0] // 4, w.shape[1] // 4
            blob.append(w.reshape(o, 4, i, 4, 9).permute(0, 4, 2, 3, 1).contiguous().numpy().astype(np.float32).tobytes())
            blob.append(b.numpy().astype(np.float32).tobytes())
        out.write_bytes(b"".join(blob))
        net.load_state_dict(saved)
