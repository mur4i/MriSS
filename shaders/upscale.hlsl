// EASU and RCAS are ported from AMD FidelityFX FSR 1 (MIT, see licenses/FidelityFX-FSR.txt).
#include "common.hlsli"

Texture2D<float4> input_tex : register(t0);
Texture2D<float4> cursor_tex : register(t1);
Texture2D<float4> meter_tex : register(t2);
RWTexture2D<unorm float4> output_tex : register(u0);

float luma2(float3 c) { return c.b * 0.5 + (c.r * 0.5 + c.g); }

void easu_tap(inout float3 acc, inout float acc_w, float2 off, float2 dir, float2 len, float lob, float clp, float3 c)
{
    float2 v = float2(off.x * dir.x + off.y * dir.y, off.x * -dir.y + off.y * dir.x) * len;
    float d2 = min(dot(v, v), clp);
    float wb = 2.0 / 5.0 * d2 - 1.0;
    float wa = lob * d2 - 1.0;
    wb *= wb;
    wa *= wa;
    wb = 25.0 / 16.0 * wb - (25.0 / 16.0 - 1.0);
    float w = wb * wa;
    acc += c * w;
    acc_w += w;
}

void easu_set(inout float2 dir, inout float len, float w, float a, float b, float c, float d, float e)
{
    float dir_x = d - b;
    float len_x = saturate(abs(dir_x) / max(max(abs(d - c), abs(c - b)), 1e-5));
    dir.x += dir_x * w;
    len += len_x * len_x * w;
    float dir_y = e - a;
    float len_y = saturate(abs(dir_y) / max(max(abs(e - c), abs(c - a)), 1e-5));
    dir.y += dir_y * w;
    len += len_y * len_y * w;
}

[numthreads(8, 8, 1)]
void cs_easu(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= view_size)) return;
    float2 pp = (float2(id) + 0.5) * float2(src_size) / float2(view_size) - 0.5;
    int2 fp = int2(floor(pp));
    pp -= fp;

    //   b c
    // e f g h
    // i j k l
    //   n o
    int2 hi = int2(src_size) - 1;
#define TAP(x, y) input_tex.Load(int3(clamp(fp + int2(x, y), 0, hi), 0)).rgb
    float3 b = TAP(0, -1), c = TAP(1, -1);
    float3 e = TAP(-1, 0), f = TAP(0, 0), g = TAP(1, 0), h = TAP(2, 0);
    float3 i = TAP(-1, 1), j = TAP(0, 1), k = TAP(1, 1), l = TAP(2, 1);
    float3 n = TAP(0, 2), o = TAP(1, 2);
    float bl = luma2(b), cl = luma2(c), el = luma2(e), fl = luma2(f), gl = luma2(g), hl = luma2(h);
    float il = luma2(i), jl = luma2(j), kl = luma2(k), ll = luma2(l), nl = luma2(n), ol = luma2(o);

    float2 dir = 0;
    float len = 0;
    easu_set(dir, len, (1 - pp.x) * (1 - pp.y), bl, el, fl, gl, jl);
    easu_set(dir, len, pp.x * (1 - pp.y), cl, fl, gl, hl, kl);
    easu_set(dir, len, (1 - pp.x) * pp.y, fl, il, jl, kl, nl);
    easu_set(dir, len, pp.x * pp.y, gl, jl, kl, ll, ol);

    float dir_r = dot(dir, dir);
    dir = dir_r < 1.0 / 32768.0 ? float2(1, 0) : dir * rsqrt(max(dir_r, 1e-9));
    len *= 0.5;
    len *= len;
    float stretch = dot(dir, dir) / max(abs(dir.x), abs(dir.y));
    float2 len2 = float2(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    float lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
    float clp = 1.0 / lob;

    float3 acc = 0;
    float w = 0;
    easu_tap(acc, w, float2(0, -1) - pp, dir, len2, lob, clp, b);
    easu_tap(acc, w, float2(1, -1) - pp, dir, len2, lob, clp, c);
    easu_tap(acc, w, float2(-1, 1) - pp, dir, len2, lob, clp, i);
    easu_tap(acc, w, float2(0, 1) - pp, dir, len2, lob, clp, j);
    easu_tap(acc, w, float2(0, 0) - pp, dir, len2, lob, clp, f);
    easu_tap(acc, w, float2(-1, 0) - pp, dir, len2, lob, clp, e);
    easu_tap(acc, w, float2(1, 1) - pp, dir, len2, lob, clp, k);
    easu_tap(acc, w, float2(2, 1) - pp, dir, len2, lob, clp, l);
    easu_tap(acc, w, float2(2, 0) - pp, dir, len2, lob, clp, h);
    easu_tap(acc, w, float2(1, 0) - pp, dir, len2, lob, clp, g);
    easu_tap(acc, w, float2(1, 2) - pp, dir, len2, lob, clp, o);
    easu_tap(acc, w, float2(0, 2) - pp, dir, len2, lob, clp, n);

    float3 lo = min(min(f, g), min(j, k));
    float3 up = max(max(f, g), max(j, k));
    output_tex[id] = float4(clamp(acc / w, lo, up), 1);
}

float cubic(float x)
{
    x = abs(x);
    return x < 1 ? (1.5 * x - 2.5) * x * x + 1 : x < 2 ? ((-0.5 * x + 2.5) * x - 4) * x + 2 : 0;
}

// Catmull-Rom widened to the output pixel, so shrinking the 2x network image to the screen does not alias.
[numthreads(8, 8, 1)]
void cs_resample(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= view_size)) return;
    float2 ratio = float2(src_size) / float2(view_size);
    float2 stretch = max(ratio, 1.0);
    float2 center = (float2(id) + 0.5) * ratio - 0.5;
    int2 first = int2(ceil(center - 2 * stretch)), hi = int2(src_size) - 1;
    float3 acc = 0;
    float total = 0;
    [loop] for (int y = 0; y < 8; y++)
    {
        float wy = cubic((first.y + y - center.y) / stretch.y);
        if (wy == 0) continue;
        [loop] for (int x = 0; x < 8; x++)
        {
            float w = wy * cubic((first.x + x - center.x) / stretch.x);
            acc += w * input_tex.Load(int3(clamp(first + int2(x, y), 0, hi), 0)).rgb;
            total += w;
        }
    }
    output_tex[id] = float4(saturate(acc / total), 1);
}

// mode 0: input is already at view size, 1: nearest, 2: bilinear.
float3 fetch(int2 p)
{
    p = clamp(p, 0, int2(view_size) - 1);
    if (mode == 1) return input_tex.Load(int3(uint2(p) * src_size / view_size, 0)).rgb;
    if (mode == 2) return input_tex.SampleLevel(linear_clamp, (float2(p) + 0.5) / float2(view_size), 0).rgb;
    return input_tex.Load(int3(p, 0)).rgb;
}

float3 rcas(int2 p)
{
    float3 e = fetch(p);
    if (sharpness <= 0) return e;
    float3 b = fetch(p + int2(0, -1)), d = fetch(p + int2(-1, 0));
    float3 f = fetch(p + int2(1, 0)), h = fetch(p + int2(0, 1));
    float3 mn = min(min(b, d), min(f, h));
    float3 mx = max(max(b, d), max(f, h));
    float3 hit_min = min(mn, e) / max(4.0 * mx, 1e-5);
    float3 hit_max = (1.0 - max(mx, e)) / min(4.0 * mn - 4.0, -1e-5);
    float3 lobes = max(-hit_min, hit_max);
    float lobe = max(-(0.25 - 1.0 / 16.0), min(max(lobes.r, max(lobes.g, lobes.b)), 0.0)) * sharpness;
    return (lobe * (b + d + h + f) + e) / (4.0 * lobe + 1.0);
}

[numthreads(8, 8, 1)]
void cs_present(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= dst_size)) return;
    int2 p = int2(id) - view_off;
    float3 color = 0;
    if (all(p >= 0) && all(p < int2(view_size)))
    {
        color = rcas(p);
        float2 cuv = (float2(id) + 0.5 - cursor_pos) / max(cursor_size, 1e-3);
        if (cursor_size.x > 0 && all(cuv >= 0) && all(cuv < 1))
        {
            float4 cur = cursor_tex.SampleLevel(linear_clamp, cuv, 0);
            color = color * (1 - cur.a) + cur.rgb;
        }
    }
    int2 mp = int2(id) - int2(meter_pos);
    if (all(mp >= 0) && all(mp < int2(meter_size)))
    {
        float4 label = meter_tex.Load(int3(mp, 0));
        color = color * (1 - label.a) + label.rgb;
    }
    output_tex[id] = float4(color, 1);
}
