// The UYVY pass (#279 P1a): SP-program's full-range BGRA target -> BT.709
// limited-range UYVY, for NDI. One full-target triangle over an
// R8G8B8A8_UNORM texture of width/2 x height texels: texel (x, y) is the
// pixel pair (2x, y), (2x + 1, y) of the source, written as
// (U, Y0, V, Y1), so its four bytes in memory are one UYVY pair.
// #388: UYVA: a second render target, R8G8_UNORM of the same texels, gets
// the pair's two alphas (in memory one byte a pixel: NDI's alpha plane),
// and each pixel's premultiplied colour is made straight first.
//
// The constants are sp-gpu's uyvy::constants_bytes (uyvy.rs): three
// float4 registers in this order, the rows of uyvy::rows_f32. Change
// both together; uyvy.rs's pack_pair is the CPU model of ps_main.

cbuffer Uyvy : register(b0)
{
    float4 to_y; // Y' = dot(to_y, float4(r, g, b, 1)), code / 255
    float4 to_u; // Cb
    float4 to_v; // Cr
};

Texture2D<float4> source_bgra : register(t0);

// Vertex i of one triangle that covers the whole target, no vertex buffer:
// (-1, 1), (3, 1), (-1, -3) in NDC.
float4 vs_main(uint id : SV_VertexID) : SV_Position
{
    float2 t = float2((float)((id << 1u) & 2u), (float)(id & 2u));
    return float4(t.x * 2.0 - 1.0, 1.0 - t.y * 2.0, 0.0, 1.0);
}

// #388: the pass's two outputs for one pixel pair.
struct UyvaTexel
{
    float4 pair : SV_Target0;  // U, Y0, V, Y1
    float2 alpha : SV_Target1; // A0, A1
};

// #388: a pixel's straight colour (NDI's alpha is not premultiplied): its
// premultiplied RGB times 1 / alpha, saturated; at alpha 0 the black,
// whatever its bytes (review item 8: a receiver that drops the alpha shows
// black bars). uyvy.rs's straight is its CPU model.
float3 straight(float4 pixel)
{
    float inverse = pixel.a > 0.0 ? 1.0 / pixel.a : 0.0;
    return saturate(pixel.rgb * inverse);
}

// Each source pixel read exactly (Load: no filter), its own Y', and the
// pair's chroma from the two pixels' average RGB, each made straight first.
// The render targets saturate and round each to its byte; the alphas are
// the source's own bytes.
UyvaTexel ps_main(float4 position : SV_Position)
{
    int2 texel = int2(position.xy);
    float4 left_pixel = source_bgra.Load(int3(2 * texel.x, texel.y, 0));
    float4 right_pixel = source_bgra.Load(int3(2 * texel.x + 1, texel.y, 0));
    float3 left = straight(left_pixel);
    float3 right = straight(right_pixel);
    float4 mean = float4((left + right) * 0.5, 1.0);
    UyvaTexel output;
    output.pair = saturate(float4(dot(to_u, mean), dot(to_y, float4(left, 1.0)), dot(to_v, mean), dot(to_y, float4(right, 1.0))));
    output.alpha = float2(left_pixel.a, right_pixel.a);
    return output;
}
