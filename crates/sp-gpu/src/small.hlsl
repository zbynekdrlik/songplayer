// #279 P3b: one plane of a ring slot's NV12 -> the same plane of its small
// picture, the nearest sample (small.rs's `reference` is the CPU model).

cbuffer Small : register(b0)
{
    uint2 from_size;
    uint2 to_size;
};

// R8 (the luma) or R8G8 (the colour pairs).
Texture2D<float4> plane : register(t0);

float4 vs_main(uint id : SV_VertexID) : SV_Position
{
    float2 t = float2((float)((id << 1u) & 2u), (float)(id & 2u));
    return float4(t.x * 2.0 - 1.0, 1.0 - t.y * 2.0, 0.0, 1.0);
}

float4 ps_main(float4 position : SV_Position) : SV_Target0
{
    return plane.Load(int3(uint2(position.xy) * from_size / to_size, 0));
}
