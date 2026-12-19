// One triangle. The only per-frame upload is this 16-byte constant buffer.
cbuffer Pattern : register(b0) {
    float seconds;
    float texelX;
    float texelY;
    float sweep;
};

struct Vertex {
    float4 position : SV_Position;
    float2 uv : TEXCOORD;
};

Vertex vertex(uint id : SV_VertexID) {
    Vertex v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.position = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}

float hash(float x) {
    x = frac(x * 0.1031);
    x *= x + 33.33;
    return frac(x * (x + x));
}

float ridge(float x) {
    // Angular folds with progressively smaller rock contours.
    float4 u = x * float4(1, 2.63, 7.21, 22.83) + float4(0.2, 0.63, 0.11, 0.5);
    return dot(abs(frac(u) - 0.5), float4(0.10, 0.04, 0.016, 0.006));
}

float below(float y, float edge) {
    return smoothstep(edge - texelY, edge + texelY, y);
}

float gull(float2 p, float size, float phase) {
    float span = abs(p.x) / size;
    float arc = span * (1.5 - span) * (0.52 + 0.12 * sin(3.0 * seconds + phase));
    float wing = abs(p.y + arc * size);
    return saturate((size * 0.09 * (1.0 - span) - wing) / texelY + 0.5) * saturate(5 - 5 * span);
}

float4 pixel(Vertex v) : SV_Target {
    float2 uv = v.uv;
    const float horizon = 0.635;
    const float sunX = 0.675;
    float depth = saturate((uv.y - horizon) / (1.0 - horizon));

    // Ripple spacing grows towards the camera. Mirror the entire landscape
    // using the perturbed coordinate, without an intermediate texture.
    float row = log2(1 + 3 * depth) * 87;
    float wave = sin(row * 3.7 - seconds * 2 + uv.x * 21)
               + sin(row * 2.1 + seconds * 1.6 - uv.x * 52);
    float ripple = hash(floor(row)) - 0.5;
    float x = uv.x + (0.011 * wave + ripple * 0.032) * depth;
    float y = uv.y - depth * (0.65 + 0.012 * wave + 0.045 * ripple);
    float2 sun = float2((x - sunX) * (16.0 / 9.0), y - 0.39);
    float radius = length(sun);
    float glow = exp2(-4.5 * radius);
    float3 color = lerp(float3(0.105, 0.36, 0.59), float3(0.51, 0.74, 0.81), smoothstep(-0.08, 0.36, y));
    color = lerp(color, float3(1.0, 0.57, 0.48), smoothstep(0.19, 0.55, y));
    color = lerp(color, float3(1.0, 0.81, 0.47), glow * 1.4);

    // Wind-stretched, layered wisps.
    float cloud = y + 0.038 * sin(5.0 * x + 0.08 * seconds) + 0.006 * sin(31.0 * x + 0.22 * seconds);
    float streaks = sin(48 * cloud) + 0.42 * sin(117 * cloud + 12 * x) + 0.25 * sin(205 * cloud - 18 * x);
    color = lerp(color, float3(1.0, 0.88, 0.8), 0.4 * smoothstep(0.8, 1.68, streaks) * smoothstep(0.09, 0.45, y));
    color += float3(0.22, 0.19, 0.11) * glow * glow;
    color = lerp(color, float3(1.0, 0.98, 0.81), 1.0 - below(radius, 0.093));

    // Distant peaks, a hazy pass, then the dark, forested slopes.
    float farEdge = 0.47 + ridge(x * 6.3)
                  - 0.15 * saturate(1.0 - abs(x - 0.31) * 5)
                  - 0.11 * saturate(1.0 - abs(x - 0.87) * 6);
    float haze = smoothstep(0.32, horizon, y);
    float3 farColor = lerp(float3(0.36, 0.38, 0.59), float3(1.0, 0.72, 0.62), haze * 0.75 + glow);
    color = lerp(color, farColor, below(y, farEdge));

    float middle = 0.51 + ridge(x * 4.6 + 1.5) - 0.13 * sin(x * 6.2 + 0.6) * sin(x * 6.2 + 0.6);
    middle += 0.12 * saturate(1.0 - 4 * abs(x - 0.65));
    float3 midColor = lerp(float3(0.12, 0.28, 0.47), float3(0.68, 0.65, 0.74), haze * 0.56 + glow);
    color = lerp(color, midColor, below(y, middle));

    float slope = abs(x - 0.595);
    float foothill = 0.59 + ridge(3 * x) - 0.63 * slope * slope;
    color = lerp(color, float3(0.044, 0.25, 0.34) + float3(0.17, 0.2, 0.19) * (0.35 * haze + glow),
                 below(y, foothill));
    float pines = (1.0 - abs(2 * frac(420 * x) - 1)) * (0.004 + hash(floor(420 * x)) * 0.018);
    float shore = 0.76 - 0.58 * slope + ridge(2.3 * x + 4.0) - pines;
    color = lerp(color, float3(0.025, 0.112, 0.172) + 0.11 * haze, below(y, shore));

    // Teal water and a broken path of reflected sunlight.
    if (uv.y > horizon) {
        color = lerp(color, float3(0.017, 0.255, 0.35), 0.22 + 0.69 * depth);
        color += (wave * 0.022 + ripple * 0.073) * float3(0.8, 1, 1);
        float gold = saturate(1 - abs(x - sunX) / (0.022 + depth * 0.12));
        float glint = smoothstep(0.38, 0.67, gold + wave * 0.27 + ripple * 0.73);
        color = lerp(color, float3(1, 0.83, 0.55), gold * (0.21 + glint * 0.77));
    } else {
        float2 flock = uv - float2(1.15 * frac(seconds * 0.030 + 0.34) - 0.08, 0.274 + 0.017 * sin(seconds * 0.8));
        float birds = gull(flock, 0.013, 0.0)
                    + gull(flock + float2(0.045, -0.031), 0.010, 1.7)
                    + gull(flock + float2(0.022, 0.033), 0.008, 2.4);
        color = lerp(color, float3(0.04, 0.14, 0.22), saturate(birds));
    }

    // Luminous test bar with short edge markers, moving left to right in 8 s.
    float distanceX = abs(uv.x - sweep);
    float marker = 1 - smoothstep(0.0, 0.017, min(uv.y, 1 - uv.y));
    float width = max(0.0012, texelX) + marker * 0.005;
    float bar = 1.0 - smoothstep(width - texelX, width + texelX, distanceX);
    float trail = saturate(1 - distanceX * 28) * step(uv.x, sweep);
    color = lerp(color, float3(0.25, 0.94, 1.0), trail * trail * 0.38);
    color = lerp(color, float3(0.79, 1, 1), bar * 0.92);
    return float4(color, 1.0);
}
