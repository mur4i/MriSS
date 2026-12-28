// Runs the network trained by train/train.py: 3x3 convolutions with ReLU, then a 2x pixel shuffle over bilinear.
#include "common.hlsli"

// Set per permutation by build.rs: how many vec4 go in and come out.
#ifndef IN4
#define IN4 1
#define OUT4 1
#endif

cbuffer Weights : register(b1)
{
    row_major float4x4 weights[OUT4 * 9 * IN4];
    float4 bias[OUT4];
};

#if IN4 == 1
Texture2D<float4> input_tex : register(t0);
#define FETCH(p, i) float4(input_tex.Load(int3(p, 0)).rgb, 0)
#else
Texture2DArray<float4> input_tex : register(t0);
#define FETCH(p, i) input_tex.Load(int4(p, i, 0))
#endif
Texture2D<float4> image_tex : register(t1);
RWTexture2DArray<float4> features_out : register(u0);
RWTexture2D<unorm float4> image_out : register(u1);

void convolve(int2 id, out float4 acc[OUT4])
{
    int o, i;
    [unroll] for (o = 0; o < OUT4; o++) acc[o] = bias[o];
    int2 hi = int2(src_size) - 1;
    [unroll] for (int tap = 0; tap < 9; tap++)
    {
        int2 p = clamp(id + int2(tap % 3, tap / 3) - 1, 0, hi);
        [unroll] for (i = 0; i < IN4; i++)
        {
            float4 v = FETCH(p, i);
            [unroll] for (o = 0; o < OUT4; o++) acc[o] += mul(v, weights[(o * 9 + tap) * IN4 + i]);
        }
    }
}

[numthreads(8, 8, 1)]
void cs_conv(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= src_size)) return;
    float4 acc[OUT4];
    convolve(id, acc);
    [unroll] for (int o = 0; o < OUT4; o++) features_out[uint3(id, o)] = max(acc[o], 0);
}

#if OUT4 == 3
[numthreads(8, 8, 1)]
void cs_shuffle(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= src_size)) return;
    float4 acc[OUT4];
    convolve(id, acc);
    [unroll] for (int k = 0; k < 4; k++)
    {
        uint2 p = id * 2 + uint2(k & 1, k >> 1);
        float3 base = image_tex.SampleLevel(linear_clamp, (float2(p) + 0.5) / float2(src_size * 2), 0).rgb;
        image_out[p] = float4(saturate(base + float3(acc[0][k], acc[1][k], acc[2][k])), 1);
    }
}
#endif
