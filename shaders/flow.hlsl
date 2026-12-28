#include "common.hlsli"

Texture2D<float4> prev_tex : register(t0);
Texture2D<float4> cur_tex : register(t1);
Texture2D<float2> flow_tex : register(t2);
RWTexture2D<unorm float4> color_out : register(u0);
RWTexture2D<unorm float> luma_out : register(u1);
RWTexture2D<float2> flow_out : register(u2);

[numthreads(8, 8, 1)]
void cs_luma(uint2 id : SV_DispatchThreadID)
{
    uint2 size;
    luma_out.GetDimensions(size.x, size.y);
    if (any(id >= size)) return;
    float3 c = prev_tex.SampleLevel(linear_clamp, (float2(id) + 0.5) / float2(size), 0).rgb;
    luma_out[id] = dot(c, float3(0.299, 0.587, 0.114));
}

[numthreads(8, 8, 1)]
void cs_downsample(uint2 id : SV_DispatchThreadID)
{
    uint2 size;
    luma_out.GetDimensions(size.x, size.y);
    if (any(id >= size)) return;
    luma_out[id] = prev_tex.SampleLevel(linear_clamp, (float2(id) + 0.5) / float2(size), 0).r;
}

// Bilateral cost: a vector is right for the in-between pixel when both real frames agree along it.
float match_cost(float2 uv, float2 v, float2 texel)
{
    float2 ua = uv - t * v / float2(src_size);
    float2 ub = uv + (1 - t) * v / float2(src_size);
    float sum = 0;
    [unroll] for (int y = -2; y <= 2; y++)
        [unroll] for (int x = -2; x <= 2; x++)
        {
            float2 o = float2(x, y) * texel;
            sum += abs(prev_tex.SampleLevel(linear_clamp, ua + o, 0).r - cur_tex.SampleLevel(linear_clamp, ub + o, 0).r);
        }
    return sum / 25.0;
}

// mode bit 0: coarsest level, bit 1: finest level.
[numthreads(8, 8, 1)]
void cs_flow(uint2 id : SV_DispatchThreadID)
{
    uint2 size, luma_size;
    flow_out.GetDimensions(size.x, size.y);
    if (any(id >= size)) return;
    prev_tex.GetDimensions(luma_size.x, luma_size.y);
    float2 uv = (float2(id) + 0.5) / float2(size);
    float2 texel = 1.0 / float2(luma_size);
    float2 texel_px = float2(src_size) * texel;

    float2 best = 0;
    float best_cost = match_cost(uv, best, texel) - 0.001;
    if (mode & 1)
    {
        [loop] for (int y = -4; y <= 4; y++)
            [loop] for (int x = -4; x <= 4; x++)
            {
                float2 v = float2(x, y) * texel_px;
                float c = match_cost(uv, v, texel) + 0.0005 * length(float2(x, y));
                if (c < best_cost) { best_cost = c; best = v; }
            }
    }
    else
    {
        uint2 coarse_size;
        flow_tex.GetDimensions(coarse_size.x, coarse_size.y);
        int2 base = int2(uv * float2(coarse_size));
        static const int2 around[9] = { int2(0, 0), int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1), int2(-2, -2), int2(2, -2), int2(-2, 2), int2(2, 2) };
        [loop] for (int n = 0; n < 9; n++)
        {
            float2 v = flow_tex.Load(int3(clamp(base + around[n], 0, int2(coarse_size) - 1), 0));
            float c = match_cost(uv, v, texel);
            if (c < best_cost) { best_cost = c; best = v; }
        }
    }

    uint steps = (mode & 2) ? 3 : 2;
    float scale = 1.0;
    [loop] for (uint s = 0; s < steps; s++)
    {
        float2 center = best;
        [loop] for (int y = -1; y <= 1; y++)
            [loop] for (int x = -1; x <= 1; x++)
            {
                if (x == 0 && y == 0) continue;
                float2 v = center + float2(x, y) * texel_px * scale;
                float c = match_cost(uv, v, texel) + 0.0005 * scale;
                if (c < best_cost) { best_cost = c; best = v; }
            }
        scale *= 0.5;
    }
    flow_out[id] = best;
}

// Vector median over 3x3 removes isolated bad matches without blurring motion edges.
[numthreads(8, 8, 1)]
void cs_filter(uint2 id : SV_DispatchThreadID)
{
    uint2 size;
    flow_out.GetDimensions(size.x, size.y);
    if (any(id >= size)) return;
    float2 v[9];
    int n = 0;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++)
            v[n++] = flow_tex.Load(int3(clamp(int2(id) + int2(x, y), 0, int2(size) - 1), 0));
    float2 best = v[4];
    float best_sum = 1e9;
    [unroll] for (int i = 0; i < 9; i++)
    {
        float sum = i == 4 ? -0.01 : 0;
        [unroll] for (int j = 0; j < 9; j++) sum += abs(v[i].x - v[j].x) + abs(v[i].y - v[j].y);
        if (sum < best_sum) { best_sum = sum; best = v[i]; }
    }
    flow_out[id] = best;
}

float3 catmull_rom(Texture2D<float4> tex, float2 uv)
{
    float2 size = float2(src_size);
    float2 pos = uv * size;
    float2 center = floor(pos - 0.5) + 0.5;
    float2 f = pos - center;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2;
    float2 p0 = (center - 1) / size, p3 = (center + 2) / size, p12 = (center + w2 / w12) / size;
    float4 sum = 0;
    sum += float4(tex.SampleLevel(linear_clamp, float2(p12.x, p0.y), 0).rgb, 1) * w12.x * w0.y;
    sum += float4(tex.SampleLevel(linear_clamp, float2(p0.x, p12.y), 0).rgb, 1) * w0.x * w12.y;
    sum += float4(tex.SampleLevel(linear_clamp, p12, 0).rgb, 1) * w12.x * w12.y;
    sum += float4(tex.SampleLevel(linear_clamp, float2(p3.x, p12.y), 0).rgb, 1) * w3.x * w12.y;
    sum += float4(tex.SampleLevel(linear_clamp, float2(p12.x, p3.y), 0).rgb, 1) * w12.x * w3.y;
    return saturate(sum.rgb / sum.a);
}

float color_cost(float2 uv, float2 v)
{
    static const float2 taps[5] = { float2(0, 0), float2(-1.5, -0.5), float2(1.5, 0.5), float2(0.5, -1.5), float2(-0.5, 1.5) };
    float2 px = 1.0 / float2(src_size);
    float2 ua = uv - t * v * px, ub = uv + (1 - t) * v * px;
    float sum = 0;
    [unroll] for (int i = 0; i < 5; i++)
    {
        float3 d = abs(prev_tex.SampleLevel(linear_clamp, ua + taps[i] * px, 0).rgb - cur_tex.SampleLevel(linear_clamp, ub + taps[i] * px, 0).rgb);
        sum += d.r + d.g + d.b;
    }
    return sum / 15.0;
}

[numthreads(8, 8, 1)]
void cs_interpolate(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= src_size)) return;
    float2 px = 1.0 / float2(src_size);
    float2 uv = (float2(id) + 0.5) * px;
    uint2 size;
    flow_tex.GetDimensions(size.x, size.y);

    // Zero motion competes first so a static HUD over a moving background stays put.
    float2 best = 0;
    float best_cost = color_cost(uv, best);
    int2 base = int2(floor(uv * float2(size) - 0.5));
    [loop] for (int i = 0; i < 4; i++)
    {
        float2 v = flow_tex.Load(int3(clamp(base + int2(i & 1, i >> 1), 0, int2(size) - 1), 0));
        float c = color_cost(uv, v);
        if (c < best_cost) { best_cost = c; best = v; }
    }

    float2 ua = uv - t * best * px, ub = uv + (1 - t) * best * px;
    float3 a = catmull_rom(prev_tex, ua), b = catmull_rom(cur_tex, ub);
    bool a_in = all(ua == saturate(ua)), b_in = all(ub == saturate(ub));
    float3 nearest = t < 0.5 ? a : b;
    float3 color = lerp(lerp(a, b, t), nearest, smoothstep(0.08, 0.25, best_cost));
    if (a_in != b_in) color = a_in ? a : b;
    color_out[id] = float4(color, 1);
}
