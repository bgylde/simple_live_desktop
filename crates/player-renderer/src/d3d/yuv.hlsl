Texture2D<float> luma : register(t0);
Texture2D<float> cb : register(t1);
Texture2D<float> cr : register(t2);
SamplerState bilinear : register(s0);

cbuffer Conversion : register(b0) {
    float4 red;
    float4 green;
    float4 blue;
    // xyz map the vertical coordinates of Y, U and V independently.
    // w maps the horizontal coordinate of both chroma textures.
    float4 offsets;
    float4 scales;
};

float4 pixel(float4 position : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    float4 coord = uv.yyyx * scales + offsets;
    float4 sample_yuv = float4(
        luma.Sample(bilinear, float2(uv.x, coord.x)),
        cb.Sample(bilinear, coord.wy),
        cr.Sample(bilinear, coord.wz),
        1.0
    );
    return float4(dot(sample_yuv, red), dot(sample_yuv, green), dot(sample_yuv, blue), 1.0);
}
