// Analytic test scene: supersampled, so any resolution and any instant has an exact ground truth.
#include "common.hlsli"

RWTexture2D<unorm float4> output_tex : register(u0);

float hash(float2 p)
{
    float3 q = frac(float3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}

float noise(float2 p)
{
    float2 i = floor(p), f = frac(p);
    f = f * f * (3 - 2 * f);
    return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x), lerp(hash(i + float2(0, 1)), hash(i + float2(1, 1)), f.x), f.y);
}

float3 shade(float2 uv)
{
    float2 p = uv * float2(16.0 / 9.0, 1);
    float2 w = p + float2(t * 0.22, sin(t * 0.7) * 0.05);
    float n = noise(w * 6) * 0.5 + noise(w * 22) * 0.3 + noise(w * 90) * 0.2;
    float3 c = lerp(float3(0.08, 0.13, 0.2), float3(0.75, 0.62, 0.45), n);
    float2 brick = frac(w * float2(5, 9) + float2(floor(w.y * 9) * 0.5, 0));
    if (brick.x < 0.03 || brick.y < 0.05) c *= 0.45;

    [loop] for (int i = 0; i < 6; i++)
    {
        float2 center = float2(0.3 + 0.24 * i + 0.12 * sin(t * (0.9 + i * 0.2) + i), 0.5 + 0.3 * cos(t * (1.1 - i * 0.13) + i * 2.1));
        float2 d = p - center;
        float angle = t * (i & 1 ? 0.8 : -0.6) + i;
        d = float2(d.x * cos(angle) - d.y * sin(angle), d.x * sin(angle) + d.y * cos(angle));
        bool inside = i & 1 ? max(abs(d.x), abs(d.y)) < 0.07 : length(d) < 0.08;
        if (inside)
        {
            float3 tint = 0.5 + 0.5 * cos(float3(0, 2, 4) + i * 1.7);
            float check = (int(floor(d.x * 60)) + int(floor(d.y * 60))) & 1 ? 1.0 : 0.6;
            c = tint * check * (0.75 + 0.25 * noise(d * 80 + i * 10));
        }
    }

    float2 pole = p - float2(1.78 - frac(t * 0.18) * 1.9, 0.0);
    if (abs(pole.x + 0.12 * p.y) < 0.004) c = float3(0.95, 0.95, 0.9);

    if (uv.x > 0.03 && uv.x < 0.25 && uv.y > 0.9 && uv.y < 0.95)
        c = uv.x < 0.2 ? float3(0.9, 0.25, 0.2) : float3(0.1, 0.1, 0.1);
    float2 glyph = (uv - float2(0.78, 0.04)) / float2(0.18, 0.06);
    if (all(glyph > 0) && all(glyph < 1))
        c = hash(floor(glyph * float2(48, 10)) + 7) > 0.55 ? 1.0 : c * 0.4;
    return c;
}

[numthreads(8, 8, 1)]
void cs_scene(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= dst_size)) return;
    float3 sum = 0;
    [loop] for (uint i = 0; i < 16; i++)
        sum += shade((float2(id) + (float2(i & 3, i >> 2) + 0.5) / 4.0) / float2(dst_size));
    output_tex[id] = float4(sum / 16, 1);
}
