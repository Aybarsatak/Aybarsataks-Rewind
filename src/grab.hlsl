// Screen image -> video frame, on the graphics card.

Texture2D    tex : register(t0);
SamplerState smp : register(s0);

cbuffer Params : register(b0) {
    float4 uvm;      // turns an upright position into the grabbed image's own orientation
    float4 uvo;      // xy: offset for the above
    float4 taps;     // x: samples per axis when shrinking.  yz: size of one output pixel.  w: 1 = BT.601
};

struct V { float4 pos : SV_Position; float2 p : TEXCOORD0; };

V vs_full(uint id : SV_VertexID) {
    V o;
    o.p = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.p * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

float4 ps_screen(V i) : SV_Target {
    int n = (int)taps.x;
    float3 c = 0;
    [loop] for (int y = 0; y < n; y++)
        [loop] for (int x = 0; x < n; x++) {
            float2 p = i.p + taps.yz * ((float2(x, y) + 0.5) / n - 0.5);
            c += tex.SampleLevel(smp, float2(dot(uvm.xy, p), dot(uvm.zw, p)) + uvo.xy, 0).rgb;
        }
    return float4(c / (n * n), 1);
}

float4 ps_cursor(V i) : SV_Target { return tex.SampleLevel(smp, i.p, 0); }

// RGB -> Y and CbCr planes: 8-bit, video range, BT.709 (or BT.601).
float luma_of(float3 c) { return dot(c, taps.w > 0 ? float3(0.299, 0.587, 0.114) : float3(0.2126, 0.7152, 0.0722)); }

float ps_y(V i) : SV_Target {
    return (16 + 219 * luma_of(tex.SampleLevel(smp, i.p, 0).rgb)) / 255;
}

float2 ps_uv(V i) : SV_Target {
    // Chroma sits on the left column of each 2x2 block (the usual H.264 layout).
    float w, h;
    tex.GetDimensions(w, h);
    float3 c = 0.5 * (tex.SampleLevel(smp, i.p - float2(1.0 / w, 0), 0).rgb + tex.SampleLevel(smp, i.p, 0).rgb);
    float y = luma_of(c);
    return (128 + 224 * (float2(c.b, c.r) - y) / (taps.w > 0 ? float2(1.772, 1.402) : float2(1.8556, 1.5748))) / 255;
}
