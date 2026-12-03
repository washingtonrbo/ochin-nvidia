// AMD FidelityFX Contrast Adaptive Sharpening (CAS), the sharpen-only filter,
// written out from GPUOpen-Effects/FidelityFX-CAS ffx-cas/ffx_cas.h (its
// default cross shape and green-channel weight, with exact division and
// square root). Changed: the colour is clamped at the edges of the picture,
// and the sharpness is the weight itself ("peak").
//
// Copyright (c) 2020 Advanced Micro Devices, Inc. All rights reserved.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

cbuffer cb : register(b0) {
    float peak; // the weight of a neighbour at full amplitude, 0 to -1/5
    uint2 size; // the region sharpened
};
Texture2D in_texture : register(t0);
RWTexture2D<float4> out_texture : register(u0);

// Display-coded colour to linear and back as AMD suggests for CAS: gamma 2.0.
float3 load(int2 at) {
    float3 c = saturate(in_texture.Load(int3(clamp(at, int2(0, 0), int2(size) - 1), 0)).rgb);
    return c * c;
}

[RootSignature(OCHIN_CAS_RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    int2 at = int2(id.xy);
    //   b
    // d e f
    //   h
    float3 b = load(at + int2(0, -1));
    float3 d = load(at + int2(-1, 0));
    float3 e = load(at);
    float3 f = load(at + int2(1, 0));
    float3 h = load(at + int2(0, 1));
    float mn = min(min(min(d.g, e.g), min(f.g, b.g)), h.g);
    float mx = max(max(max(d.g, e.g), max(f.g, b.g)), h.g);
    // The smooth distance to the signal's limit, over the maximum (all black: none).
    float amp = sqrt(saturate(min(mn, 1.0 - mx) / max(mx, 1e-6)));
    float w = amp * peak;
    float3 c = saturate(((b + d + f + h) * w + e) / (1.0 + 4.0 * w));
    out_texture[id.xy] = float4(sqrt(c), in_texture.Load(int3(at, 0)).a);
}
