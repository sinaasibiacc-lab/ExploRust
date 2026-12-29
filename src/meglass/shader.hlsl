Texture2D<float4> Tex0 : register(t0);
Texture2D<float4> Tex1 : register(t1);
Texture2D<float4> Tex2 : register(t2);
Texture2D<float4> Tex3 : register(t3);
Texture2D<float4> Tex4 : register(t4);
SamplerState LinearClamp : register(s0);

cbuffer MeGlassCB : register(b0) {
    float4 winRect;
    float2 deskSize;
    float2 srcSize;
    float frost;
    float refraction;
    float saturation;
    float tint;
    float cornerRadius;
    float bevelWidth;
    float padPx;
    float blurOffset;
};

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID) {
    float2 uv = float2((id << 1) & 2, id & 2);
    VSOut o;
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}

float4 ps_crop(VSOut input) : SV_TARGET {
    float2 paddedSize = winRect.zw + padPx * 2.0;
    float2 deskPx = (winRect.xy - padPx) + input.uv * paddedSize;
    float2 uv = clamp(deskPx / deskSize, 0.0, 1.0);
    return float4(Tex0.Sample(LinearClamp, uv).rgb, 1.0);
}

float4 ps_down(VSOut input) : SV_TARGET {
    float2 hp = (0.5 / max(srcSize, float2(1.0, 1.0))) * blurOffset;
    float3 sum = Tex0.Sample(LinearClamp, input.uv).rgb * 4.0;
    sum += Tex0.Sample(LinearClamp, input.uv + float2(-hp.x, -hp.y)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( hp.x, -hp.y)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2(-hp.x,  hp.y)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( hp.x,  hp.y)).rgb;
    return float4(sum / 8.0, 1.0);
}

float4 ps_up(VSOut input) : SV_TARGET {
    float2 hp = (0.5 / max(srcSize, float2(1.0, 1.0))) * blurOffset;
    float3 sum = float3(0.0, 0.0, 0.0);
    sum += Tex0.Sample(LinearClamp, input.uv + float2(-hp.x * 2.0,  0.0)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2(-hp.x,  hp.y)).rgb * 2.0;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( 0.0,  hp.y * 2.0)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( hp.x,  hp.y)).rgb * 2.0;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( hp.x * 2.0,  0.0)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( hp.x, -hp.y)).rgb * 2.0;
    sum += Tex0.Sample(LinearClamp, input.uv + float2( 0.0, -hp.y * 2.0)).rgb;
    sum += Tex0.Sample(LinearClamp, input.uv + float2(-hp.x, -hp.y)).rgb * 2.0;
    return float4(sum / 12.0, 1.0);
}

float sdBox(float2 p, float2 b) {
    float2 q = abs(p) - b;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0);
}

float2 sdfNormal(float2 p, float2 b) {
    float eps = 1.5;
    float dx = sdBox(p + float2(eps, 0.0), b) - sdBox(p - float2(eps, 0.0), b);
    float dy = sdBox(p + float2(0.0, eps), b) - sdBox(p - float2(0.0, eps), b);
    return float2(dx, dy) / max(length(float2(dx, dy)), 1e-4);
}

float3 samplePyramid(float2 uv, float f) {
    float s = saturate(f) * 4.0;
    if (s <= 1.0) {
        return lerp(Tex0.Sample(LinearClamp, uv).rgb, Tex1.Sample(LinearClamp, uv).rgb, s);
    } else if (s <= 2.0) {
        return lerp(Tex1.Sample(LinearClamp, uv).rgb, Tex2.Sample(LinearClamp, uv).rgb, s - 1.0);
    } else if (s <= 3.0) {
        return lerp(Tex2.Sample(LinearClamp, uv).rgb, Tex3.Sample(LinearClamp, uv).rgb, s - 2.0);
    } else {
        return lerp(Tex3.Sample(LinearClamp, uv).rgb, Tex4.Sample(LinearClamp, uv).rgb, s - 3.0);
    }
}

float4 ps_main(VSOut input) : SV_TARGET {
    float2 size = max(winRect.zw, float2(1.0, 1.0));
    float2 paddedSize = size + padPx * 2.0;
    float2 px = input.uv * size;
    float2 p = px - size * 0.5;
    float2 halfSize = size * 0.5;

    // بدون گرد کردن اضافی: خود ویندوز ۱۱ گوشه‌ها رو گرد می‌کنه!
    float d = sdBox(p, halfSize);
    float2 n = sdfNormal(p, halfSize);

    // محو کردن نرمِ افکت روی درزِ بالایی (جایی که به نوار عنوان ویندوز می‌چسبه)
    float topFade = smoothstep(0.0, 14.0, px.y);

    float bevel = max(bevelWidth, 8.0);
    float t = saturate(1.0 + d / bevel) * topFade;
    float curve = t * t * (3.0 - 2.0 * t);

    float bendPx = curve * curve * (refraction * 46.0);
    float2 baseUV = (px + padPx) / paddedSize;
    float2 uvOffset = -n * (bendPx / paddedSize);

    float3 col;
    if (refraction > 0.01 && t > 0.02) {
        float disp = refraction * curve * 2.6;
        float2 dispVec = -n * (disp / paddedSize);
        float r = samplePyramid(baseUV + uvOffset + dispVec, frost).r;
        float g = samplePyramid(baseUV + uvOffset, frost).g;
        float b = samplePyramid(baseUV + uvOffset - dispVec, frost).b;
        col = float3(r, g, b);
    } else {
        col = samplePyramid(baseUV + uvOffset, frost);
    }

    float luma = dot(col, float3(0.299, 0.587, 0.114));
    col = saturate(lerp(luma.xxx, col, saturation));

    float3 glassTint = float3(0.03, 0.035, 0.055);
    col = lerp(col, glassTint, tint * 0.72);

    float rim = smoothstep(-2.0, 0.0, d) * topFade;
    float lightDir = dot(n, normalize(float2(-0.6, -0.8)));
    float spec = rim * saturate(0.30 + lightDir * 0.65) * 0.36;
    float innerGlow = pow(t, 3.0) * saturate(0.25 - lightDir * 0.35) * 0.10;
    col += (spec + innerGlow);

    return float4(saturate(col), 1.0);
}