"""Packs a trained student (.pth) into the layout shaders/realism.hlsl reads. usage: export_realism.py IN.pth OUT.bin"""
import sys

import numpy as np
import torch

state = torch.load(sys.argv[1], map_location="cpu", weights_only=True)


def pack(weight, bias):
    """[out, in, taps] becomes, per output vec4, per tap, per input vec4, a 4x4 matrix with inputs as rows."""
    o, i, taps = weight.shape
    w = torch.nn.functional.pad(weight, (0, 0, 0, -i % 4))
    w = w.reshape(o // 4, 4, w.shape[1] // 4, 4, taps).permute(0, 4, 2, 3, 1)
    return w.contiguous().numpy().astype(np.float32).tobytes() + bias.numpy().astype(np.float32).tobytes()


layers = len([k for k in state if k.startswith("body.") and k.endswith("weight")])
first = state["first.weight"]
assert first.shape == (32, 48, 1, 1) and layers == 6, "the shader is written for 32 features, 6 layers, 4x4 cells"
blob = pack(first.reshape(32, 3, 16), state["first.bias"])
for n in range(layers):
    blob += pack(state[f"body.{n}.weight"].flatten(2), state[f"body.{n}.bias"])
blob += pack(state["scene.weight"][:, :, None], state["scene.bias"])
blob += pack(state["last.weight"].flatten(2), state["last.bias"])
open(sys.argv[2], "wb").write(blob)
print(len(blob), "bytes")
