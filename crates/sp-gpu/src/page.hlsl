// #415: a web page's shared BGRA or RGBA texture -> NV12, BT.709 limited
// range, for the program. Two draws of one full-target triangle: ps_luma into
// an R8 texture of the page's size, ps_chroma into an R8G8 one of half its
// width and height. page.rs's `reference` is the CPU model of both.
//
// The constants are sp-gpu's uyvy::constants_bytes: the same conversion.

cbuffer Page : register(b0)
{
    float4 to_y;
    float4 to_u;
    float4 to_v;
};

// A view reads either pixel order as r, g, b.
Texture2D<float4> page : register(t0);

float4 vs_main(uint id : SV_VertexID) : SV_Position
{
    float2 t = float2((float)((id << 1u) & 2u), (float)(id & 2u));
    return float4(t.x * 2.0 - 1.0, 1.0 - t.y * 2.0, 0.0, 1.0);
}

float ps_luma(float4 position : SV_Position) : SV_Target0
{
    float3 rgb = page.Load(int3(int2(position.xy), 0)).rgb;
    return saturate(dot(to_y, float4(rgb, 1.0)));
}

// The average of the four pixels one colour sample stands for.
float2 ps_chroma(float4 position : SV_Position) : SV_Target0
{
    int2 at = 2 * int2(position.xy);
    float3 sum = page.Load(int3(at, 0)).rgb;
    sum += page.Load(int3(at + int2(1, 0), 0)).rgb;
    sum += page.Load(int3(at + int2(0, 1), 0)).rgb;
    sum += page.Load(int3(at + int2(1, 1), 0)).rgb;
    float4 mean = float4(sum * 0.25, 1.0);
    return saturate(float2(dot(to_u, mean), dot(to_v, mean)));
}
