// Screen image -> video frame, on the graphics card.

Texture2D    tex : register(t0);
SamplerState smp : register(s0);

cbuffer Params : register(b0) {
    float4 uvm;      // turns an upright position into the grabbed image's own orientation
    float4 uvo;      // xy: offset for the above.  z: 80 / SDR white.  w: peak / SDR white
    float4 taps;     // x: samples per axis when shrinking.  yz: size of one output pixel
    float4 mode;     // x: input is scRGB (HDR desktop).  y: output is PQ (HDR video).  z: SDR white in nits
};

struct V { float4 pos : SV_Position; float2 p : TEXCOORD0; };

V vs_full(uint id : SV_VertexID) {
    V o;
    o.p = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.p * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

float3 to_srgb(float3 c) { return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(max(c, 1e-6), 1.0 / 2.4) - 0.055; }
float3 from_srgb(float3 c) { return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4); }

float3 to_pq(float3 nits) {
    float3 y = pow(saturate(nits / 10000.0), 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * y) / (1.0 + 18.6875 * y), 78.84375);
}

static const float3x3 BT709_TO_2020 = {
    0.627403896, 0.329283038, 0.043313066,
    0.069097289, 0.919540395, 0.011362316,
    0.016391439, 0.088013308, 0.895595253 };

// HDR desktop -> SDR. The desktop is linear light where 1.0 = 80 nits, and Windows
// draws SDR apps at the user's "SDR content brightness" (often 200+ nits), i.e. well
// above 1.0. Dividing by that white level puts SDR content back exactly where it was;
// only highlights brighter than SDR white are rolled off, keeping their hue.
float3 tone_map(float3 c) {
    c *= uvo.z;
    // Colors outside the SDR gamut have negative parts: pull them towards gray until they fit.
    float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
    float lo = min(c.r, min(c.g, c.b));
    if (lo < 0 && luma > 0) c = luma + (c - luma) * (luma / (luma - lo));
    c = max(c, 0);
    const float knee = 0.85;
    float m = max(c.r, max(c.g, c.b));
    if (m > knee) {
        float t = (m - knee) / (1 - knee), p = max((uvo.w - knee) / (1 - knee), 1.001);
        float y = knee + (1 - knee) * saturate(t * (1 + t / (p * p)) / (1 + t));
        c *= y / m;
    }
    return c;
}

float4 ps_screen(V i) : SV_Target {
    int n = (int)taps.x;
    float3 c = 0;
    [loop] for (int y = 0; y < n; y++)
        [loop] for (int x = 0; x < n; x++) {
            float2 p = i.p + taps.yz * ((float2(x, y) + 0.5) / n - 0.5);
            c += tex.SampleLevel(smp, float2(dot(uvm.xy, p), dot(uvm.zw, p)) + uvo.xy, 0).rgb;
        }
    c /= n * n;
    if (mode.y > 0.5) {
        float3 lin709 = mode.x > 0.5 ? c * 80.0 : from_srgb(c) * mode.z;
        return float4(to_pq(max(mul(BT709_TO_2020, lin709), 0)), 1);
    }
    if (mode.x > 0.5) c = to_srgb(tone_map(c));
    return float4(c, 1);
}

float4 ps_cursor(V i) : SV_Target {
    float4 c = tex.SampleLevel(smp, i.p, 0);
    if (mode.y > 0.5) c.rgb = to_pq(max(mul(BT709_TO_2020, from_srgb(c.rgb) * mode.z), 0));
    return c;
}

// RGB -> Y and CbCr planes. SDR: BT.709, 8-bit, video range. HDR: BT.2020, 10-bit.
float luma_of(float3 c) { return dot(c, mode.y > 0.5 ? float3(0.2627, 0.6780, 0.0593) : float3(0.2126, 0.7152, 0.0722)); }

float ps_y(V i) : SV_Target {
    float y = luma_of(tex.SampleLevel(smp, i.p, 0).rgb);
    return mode.y > 0.5 ? (64 + 876 * y) * 64 / 65535 : (16 + 219 * y) / 255;
}

float2 ps_uv(V i) : SV_Target {
    // Chroma sits on the left column of each 2x2 block (the usual H.264/HEVC layout).
    float w, h;
    tex.GetDimensions(w, h);
    float3 c = 0.5 * (tex.SampleLevel(smp, i.p - float2(1.0 / w, 0), 0).rgb + tex.SampleLevel(smp, i.p, 0).rgb);
    float y = luma_of(c);
    float2 d = mode.y > 0.5 ? float2(1.8814, 1.4746) : float2(1.8556, 1.5748);
    float2 uv = (float2(c.b, c.r) - y) / d;
    return mode.y > 0.5 ? (512 + 896 * uv) * 64 / 65535 : (128 + 224 * uv) / 255;
}
