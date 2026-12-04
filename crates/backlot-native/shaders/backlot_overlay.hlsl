// Backlot Vulkan 1.3 Overlay Shader (1:1 attribute & shading parity with dx12_overlay_renderer.cpp)
//
// Vertex layout (`crate::overlay_tessellator::OverlayVertex`, stride = 32 bytes):
//   location 0: float2 pos : POSITION   (offset  0, VK_FORMAT_R32G32_SFLOAT)
//   location 1: float2 uv  : TEXCOORD0  (offset  8, VK_FORMAT_R32G32_SFLOAT)
//   location 2: float4 col : COLOR      (offset 16, VK_FORMAT_R32G32B32A32_SFLOAT)
//
// Push constants (`crate::vulkan_overlay::VulkanOverlayPushConstants`, 16 bytes):
//   float2 inv_viewport_x2;  // [2.0 / viewport_w, 2.0 / viewport_h]
//   uint   flags;            // bit 0: pixel-space input; bit 1: invert Y for Vulkan clip space
//   uint   pad;              // reserved / 16-byte alignment padding
//
// Descriptor set 0:
//   binding 0: Texture2D<float4> fontAtlas   (VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, RGBA8_UNORM)
//   binding 1: SamplerState      fontSampler (VK_DESCRIPTOR_TYPE_SAMPLER, linear clamp)

[[vk::push_constant]]
cbuffer OverlayPushConstants {
    float2 inv_viewport_x2;
    uint   flags;
    uint   pad;
};

[[vk::binding(0, 0)]]
Texture2D<float4> fontAtlas : register(t0, space0);

[[vk::binding(1, 0)]]
SamplerState fontSampler : register(s0, space0);

struct VSIn {
    [[vk::location(0)]] float2 pos : POSITION;
    [[vk::location(1)]] float2 uv  : TEXCOORD0;
    [[vk::location(2)]] float4 col : COLOR;
};

struct VSOut {
    float4 pos : SV_Position;
    [[vk::location(0)]] float2 uv  : TEXCOORD0;
    [[vk::location(1)]] float4 col : COLOR;
};

static const uint PUSH_FLAG_INPUT_IS_PIXELS = 1u;
static const uint PUSH_FLAG_FLIP_Y          = 2u;

VSOut VSMain(VSIn i) {
    VSOut o;
    float2 ndc;
    if ((flags & PUSH_FLAG_INPUT_IS_PIXELS) != 0u) {
        ndc.x = i.pos.x * inv_viewport_x2.x - 1.0f;
        ndc.y = i.pos.y * inv_viewport_x2.y - 1.0f;
    } else {
        ndc = i.pos;
    }
    if ((flags & PUSH_FLAG_FLIP_Y) != 0u) {
        ndc.y = -ndc.y;
    }
    o.pos = float4(ndc.x, ndc.y, 0.0f, 1.0f);
    o.uv  = i.uv;
    o.col = i.col;
    return o;
}

float4 PSMain(VSOut i) : SV_Target0 {
    float4 tex = fontAtlas.Sample(fontSampler, i.uv);
    return float4(i.col.rgb * tex.rgb, i.col.a * tex.a);
}
