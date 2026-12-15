// SP-program-MAX compositor (#223 S1a): one textured quad per picture,
// drawn over the black 3840x2160 render target with additive blending.
// #388: alpha too: the target is cleared to the composition's black weight
// and each quad adds its weight, so a bar no quad reaches is transparent.
//
// The constants are sp-gpu's QuadConstants (quad.rs): six float4
// registers in this order. Change both together.

cbuffer Quad : register(b0)
{
    float4 rect;    // the quad in NDC: left, top, right, bottom
    float4 uv_rect; // #267: the picture's part it shows, in texture coordinates: left, top, right, bottom
    float4 to_r;    // R = dot(to_r, float4(y, u, v, 1))
    float4 to_g;    // G
    float4 to_b;    // B
    float4 weight;  // x: the blend weight, y: #388 the alpha the quad adds
};

Texture2D<float> luma_plane : register(t0);
Texture2D<float2> chroma_plane : register(t1);
SamplerState bilinear : register(s0);

struct Corner
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

// A 4-vertex triangle strip, no vertex buffer: vertex i is corner
// (i & 1, i >> 1) of the unit square, placed on the quad's edges exactly,
// and its texture coordinate is uv_rect's edge on the same side (#267: a
// picture cropped to its target shows only that part; the whole picture is
// uv_rect = 0, 0, 1, 1).
Corner vs_main(uint id : SV_VertexID)
{
    float2 t = float2((float)(id & 1u), (float)(id >> 1u));
    Corner corner;
    corner.position = float4(t.x > 0.5 ? rect.z : rect.x, t.y > 0.5 ? rect.w : rect.y, 0.0, 1.0);
    corner.uv = float2(t.x > 0.5 ? uv_rect.z : uv_rect.x, t.y > 0.5 ? uv_rect.w : uv_rect.y);
    return corner;
}

// Both planes sampled bilinear at the pixel centre's uv (the chroma plane
// on its own half-size grid), BT.709 limited -> full range, saturated,
// times the blend weight; #388: its alpha is weight.y (the weight times the
// picture's own fade gain, Layer::alpha), added to the target's
// (premultiplied: the colour already carries the weight and the fade).
float4 ps_main(Corner corner) : SV_Target
{
    float y = luma_plane.Sample(bilinear, corner.uv);
    float2 uv = chroma_plane.Sample(bilinear, corner.uv);
    float4 yuv1 = float4(y, uv.x, uv.y, 1.0);
    float3 rgb = saturate(float3(dot(to_r, yuv1), dot(to_g, yuv1), dot(to_b, yuv1)));
    return float4(rgb * weight.x, weight.x);
}
