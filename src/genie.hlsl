
cbuffer C : register(b0) { float2 size; float alpha; float radius; float2 win; float sigma; float shadow; float drop; float3 pad; };
struct V { float2 pos : POSITION; float2 uv : TEXCOORD; };
struct P { float4 pos : SV_POSITION; float2 uv : TEXCOORD; };
P vs(V v) {
    P o;
    o.pos = float4(v.pos.x / size.x * 2.0 - 1.0, 1.0 - v.pos.y / size.y * 2.0, 0.0, 1.0);
    o.uv = v.uv;
    return o;
}
Texture2D tex : register(t0);
SamplerState smp : register(s0);
float box(float2 p, float2 half_, float r) {
    float2 q = abs(p) - half_ + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
float4 ps(P p) : SV_TARGET {
    float2 px = p.uv * win;
    float2 half_ = win * 0.5;
    float d = box(px - half_, half_, radius);
    float inside = saturate(0.5 - d / max(fwidth(d), 1e-4));
    float3 c = tex.Sample(smp, saturate(p.uv)).rgb;
    float sh = 0.0;
    if (shadow > 0.0) {
        float ds = box(px - half_ - float2(0.0, drop), half_, radius);
        sh = shadow * (0.5 - 0.5 * tanh(0.8 * ds / sigma)); // a blurred edge, about erfc
    }
    return float4(c * inside, inside + (1.0 - inside) * sh) * alpha;
}
