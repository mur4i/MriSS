// Runs the recolor network trained by train/realism.py. It never paints pixels: it predicts how colors change per region.
#include "common.hlsli"

#define WIDE 8

#if defined(STAGE_FIRST)
#define MATRICES (WIDE * 16)
#define OUT4 WIDE
#elif defined(STAGE_BODY)
#define MATRICES (WIDE * 9 * WIDE)
#define OUT4 WIDE
#elif defined(STAGE_SCENE)
#define MATRICES (WIDE * WIDE)
#define OUT4 WIDE
#else
#define MATRICES (3 * WIDE)
#define OUT4 3
#endif

cbuffer Weights : register(b1)
{
    row_major float4x4 weights[MATRICES];
    float4 bias[OUT4];
};

Texture2D<float4> image_tex : register(t0);
Texture2DArray<float4> features_tex : register(t1);
Texture2DArray<float4> scene_tex : register(t2);
RWTexture2DArray<float4> features_out : register(u0);
RWTexture2D<unorm float4> image_out : register(u1);

// src_size: input image, dst_size: small image.
[numthreads(8, 8, 1)]
void cs_shrink(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= dst_size)) return;
    float3 sum = 0;
    [unroll] for (int i = 0; i < 4; i++)
        sum += image_tex.SampleLevel(linear_clamp, (float2(id) + 0.25 + 0.5 * float2(i & 1, i >> 1)) / float2(dst_size), 0).rgb;
    image_out[id] = float4(sum / 4, 1);
}

// dst_size: network grid, one cell per 4x4 block of the small image.
[numthreads(8, 8, 1)]
void cs_first(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= dst_size)) return;
    float4 v[16];
    int tap, o;
    [unroll] for (tap = 0; tap < 16; tap++) v[tap] = float4(image_tex.Load(int3(id * 4 + uint2(tap % 4, tap / 4), 0)).rgb, 0);
    [unroll] for (o = 0; o < WIDE; o++)
    {
        float4 acc = bias[o];
        [unroll] for (tap = 0; tap < 16; tap++) acc += mul(v[tap], weights[min(o * 16 + tap, MATRICES - 1)]);
        features_out[uint3(id, o)] = max(acc, 0);
    }
}

// level: dilation, mode 1: add the scene vector.
[numthreads(8, 8, 1)]
void cs_body(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= dst_size)) return;
    float4 acc[WIDE], self[WIDE];
    int o, i;
    [unroll] for (o = 0; o < WIDE; o++) { acc[o] = bias[min(o, OUT4 - 1)]; self[o] = 0; }
    [unroll] for (int tap = 0; tap < 9; tap++)
    {
        int2 p = clamp(int2(id) + (int2(tap % 3, tap / 3) - 1) * int(level), 0, int2(dst_size) - 1);
        [unroll] for (i = 0; i < WIDE; i++)
        {
            float4 v = features_tex.Load(int4(p, i, 0));
            if (mode == 1) v += scene_tex.Load(int4(0, 0, i, 0));
            if (tap == 4) self[i] = v;
            [unroll] for (o = 0; o < WIDE; o++) acc[o] += mul(v, weights[min((o * 9 + tap) * WIDE + i, MATRICES - 1)]);
        }
    }
    [unroll] for (o = 0; o < WIDE; o++) features_out[uint3(id, o)] = self[o] + max(acc[o], 0);
}

// Scene average in two steps: one thread per row, then one per slice.
[numthreads(1, 8, WIDE)]
void cs_rows(uint3 id : SV_DispatchThreadID)
{
    if (id.y >= dst_size.y) return;
    float4 sum = 0;
    [loop] for (uint x = 0; x < dst_size.x; x++) sum += features_tex.Load(int4(x, id.y, id.z, 0));
    features_out[uint3(0, id.y, id.z)] = sum / dst_size.x;
}

[numthreads(1, 1, 1)]
void cs_scene_vector()
{
    float4 mean[WIDE];
    int i, o;
    [unroll] for (i = 0; i < WIDE; i++)
    {
        mean[i] = 0;
        [loop] for (uint y = 0; y < dst_size.y; y++) mean[i] += features_tex.Load(int4(0, y, i, 0));
        mean[i] /= dst_size.y;
    }
    [unroll] for (o = 0; o < WIDE; o++)
    {
        float4 acc = bias[min(o, OUT4 - 1)];
        [unroll] for (i = 0; i < WIDE; i++) acc += mul(mean[i], weights[min(o * WIDE + i, MATRICES - 1)]);
        features_out[uint3(0, 0, o)] = acc;
    }
}

// scene_tex: previous grid, t: share of the new one. Averaging over time keeps the recolor from flickering.
[numthreads(8, 8, 1)]
void cs_last(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= dst_size)) return;
    [unroll] for (int o = 0; o < 3; o++)
    {
        float4 acc = bias[o];
        [unroll] for (int i = 0; i < WIDE; i++) acc += mul(features_tex.Load(int4(id, i, 0)), weights[min(o * WIDE + i, MATRICES - 1)]);
        features_out[uint3(id, o)] = t >= 1 ? acc : lerp(scene_tex.Load(int4(id, o, 0)), acc, t);
    }
}

// sharpness: strength of the effect.
[numthreads(8, 8, 1)]
void cs_recolor(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= src_size)) return;
    float2 uv = (float2(id) + 0.5) / float2(src_size);
    float3 color = image_tex.Load(int3(id, 0)).rgb, change;
    [unroll] for (int c = 0; c < 3; c++) change[c] = dot(features_tex.SampleLevel(linear_clamp, float3(uv, c), 0), float4(color, 1));
    image_out[id] = float4(saturate(color + change * sharpness), 1);
}
