cbuffer Params : register(b0)
{
    uint2 src_size;
    uint2 dst_size;
    int2 view_off;
    uint2 view_size;
    float2 cursor_pos;
    float2 cursor_size;
    float sharpness;
    float t;
    uint level;
    uint mode;
    float2 meter_pos;
    float2 meter_size;
};

SamplerState linear_clamp : register(s0);
