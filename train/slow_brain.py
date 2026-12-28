"""Can a heavy realism network that answers late and rarely still drive every frame?

Its answer for an old frame is fitted as local affine recolors (a color guided filter), moved along the motion
and applied to the current frame. Scored against the heavy network run on the current frame itself.
usage: slow_brain.py TEACHER.pth CLIP.npy STUDENT.pth OUT.png"""
import sys

import numpy as np
import torch
import torch.nn.functional as F
from PIL import Image

teacher_path, clip_path, student_path, out = sys.argv[1:5]
# The model classes live in a script that trains on import, so only their source is taken.
source = open(__file__.replace("slow_brain", "realism"), encoding="utf8").read()
space = {"torch": torch, "nn": torch.nn, "F": F, "features": 32, "layers": 6, "cell": 4, "bins": 1}
exec(source[source.index("class Residual") : source.index("def psnr")], space)
teacher = space["Teacher"]().cuda().eval()
teacher.load_state_dict(torch.load(teacher_path, map_location="cpu", weights_only=True))
student = space["Student"]().cuda().eval()
student.load_state_dict(torch.load(student_path, map_location="cpu", weights_only=True))
clip = torch.from_numpy(np.load(clip_path)).permute(0, 3, 1, 2)
psnr = lambda a, b: -10 * torch.log10(((a.clamp(0, 1) - b) ** 2).mean()).item()
box = lambda x, r: F.avg_pool2d(F.pad(x, (r, r, r, r), mode="replicate"), 2 * r + 1, 1)


def fit(x, y, r=6, eps=1e-3):
    """Per-pixel affine map from x to y over a window, at half resolution."""
    x, y = F.avg_pool2d(x, 2), F.avg_pool2d(y, 2)
    mx, my = box(x, r), box(y, r)
    xx = box((x[:, :, None] * x[:, None]).flatten(1, 2), r).unflatten(1, (3, 3)) - mx[:, :, None] * mx[:, None]
    yx = box((y[:, :, None] * x[:, None]).flatten(1, 2), r).unflatten(1, (3, 3)) - my[:, :, None] * mx[:, None]
    xx, yx = xx.permute(0, 3, 4, 1, 2) + eps * torch.eye(3, device=x.device), yx.permute(0, 3, 4, 1, 2)
    a = torch.linalg.solve(xx, yx.transpose(-1, -2)).transpose(-1, -2).permute(0, 3, 4, 1, 2)
    b = my - (a * mx[:, None]).sum(2)
    return box(torch.cat([a.flatten(1, 2), b], 1), r)


def motion(old, new, reach=10):
    """Offset in quarter-size pixels from each new block to where it was."""
    old, new = (F.avg_pool2d(v, 4) for v in (old, new))
    best, flow = None, None
    for dy in range(-reach // 2, reach // 2 + 1):
        for dx in range(-reach, reach + 1):
            moved = F.pad(old, (reach, reach, reach, reach), mode="replicate")[:, :, reach + dy : reach + dy + old.shape[2], reach + dx : reach + dx + old.shape[3]]
            cost = box((moved - new).abs().mean(1, keepdim=True), 4) + 0.0004 * (abs(dx) + abs(dy))
            v = cost.new_tensor([dx, dy])[None, :, None, None].expand(1, 2, *cost.shape[2:])
            flow = v if best is None else torch.where(cost < best, v, flow)
            best = cost if best is None else torch.minimum(cost, best)
    return box(flow.float(), 2)


def apply(coef, x, flow=None):
    n, _, h, w = x.shape
    ys, xs = (torch.arange(h, device=x.device) * 2 + 1) / h - 1, (torch.arange(w, device=x.device) * 2 + 1) / w - 1
    at = torch.stack([xs.expand(h, w), ys[:, None].expand(h, w)], 2)[None]
    if flow is not None:
        f = F.interpolate(flow, (h, w), mode="bilinear", align_corners=False)
        at = at + torch.stack([f[:, 0] * 8 / w, f[:, 1] * 8 / h], 3)
    c = F.grid_sample(coef, at, padding_mode="border", align_corners=False)
    return (c[:, :9].unflatten(1, (3, 3)) * x[:, None]).sum(2) + c[:, 9:]


with torch.no_grad():
    frame = lambda i: clip[i : i + 1].cuda().float() / 255
    ages, rows = [0, 1, 2, 3, 4, 6, 8, 12, 16], {}
    keys = range(20, len(clip) - 17, 9)
    base = [(psnr(frame(k), teacher(frame(k))), psnr(student(frame(k)), teacher(frame(k)))) for k in keys]
    print("untouched %.2f dB, light network every frame %.2f dB" % tuple(np.mean(base, 0)))
    print("age(ms)  recipe still  recipe follows motion  corrects light network")
    for age in ages:
        score = []
        for k in keys:
            old, new = frame(k), frame(k + age)
            coef, truth = fit(old, teacher(old)), teacher(new)
            flow = motion(old, new)
            still, moved = apply(coef, new), apply(coef, new, flow)
            both = apply(fit(student(old), teacher(old)), student(new), flow)
            score.append((psnr(still, truth), psnr(moved, truth), psnr(both, truth)))
            if age == 4 and k == keys[len(keys) // 2]:
                sheet = torch.cat([torch.cat([new, student(new)], 3), torch.cat([both, truth], 3)], 2)[0].clamp(0, 1)
                Image.fromarray((sheet * 255).byte().permute(1, 2, 0).cpu().numpy()).save(out)
        print("%7.0f  %12.2f  %21.2f  %22.2f" % (age * 1000 / 30, *np.mean(score, 0)), flush=True)
