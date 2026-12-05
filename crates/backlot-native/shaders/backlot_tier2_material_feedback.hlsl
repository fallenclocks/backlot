// Backlot Tier 2A Cross-API Biomechanical Tension & Thermal Material Feedback Compute Shader
//
// Single-source HLSL Shader Model 6.0 targeting BOTH:
//   - DirectX 12 (DXIL): dxc -T cs_6_0 -E CSMainMaterialFeedback -O3 -WX
//   - Vulkan 1.3 (SPIR-V): dxc -spirv -fspv-target-env=vulkan1.3 -T cs_6_0 -E CSMainMaterialFeedback -O3 -WX -DBACKLOT_SPIRV=1
//
// Red-Team Audit Compliance (#25):
//   - Zero mesh adjacency buffers (100% LOD0 -> LOD1 invariant).
//   - Computes analytical spatial displacement Jacobian (d1 - d0, d2 - d0) for area stretch/compression.
//   - Gram-Schmidt orthonormalizes vertex TANGENT against the perturbed normal (zero normal-map shearing).
//   - Consumes CPU-accumulated exertion heat & moisture from MaterialFeedbackDispatchParams without
//     allocating per-vertex GPU thermal history arrays.

#ifdef BACKLOT_SPIRV
#define BACKLOT_VK_BINDING(binding_idx, set_idx) [[vk::binding(binding_idx, set_idx)]]
#else
#define BACKLOT_VK_BINDING(binding_idx, set_idx)
#endif

static const uint  DEFORM_KIND_INDENT         = 0u;
static const uint  DEFORM_KIND_CORRIDOR_BULGE = 1u;
static const uint  DEFORM_KIND_SURFACE_DRAG   = 2u;
static const uint  DEFORM_KIND_SQUASH_VOLUME  = 3u;
static const uint  DEFORM_KIND_RADIAL_STRETCH = 4u;

static const uint  DEFORM_FLAG_VOLUME_PRESERVE     = 1u << 0;
static const uint  DEFORM_FLAG_MICRO_SURFACE_ONLY  = 1u << 1;
static const uint  DEFORM_FLAG_ANISOTROPIC_ELLIPSE = 1u << 2;

static const uint  MAX_DEFORM_PRIMITIVES_PER_ACTOR = 24u;
static const float MIN_DEFORM_RADIUS_M             = 1e-4f;
static const float DEFAULT_MAX_DISPLACEMENT_M      = 0.065f;
static const float DEFAULT_NORMAL_EPS_M            = 0.002f;

struct DeformFieldPod
{
    float3 center_world;
    float  radius_m;
    float3 axis_world;
    float  strength_m;
    float3 aux_vec;
    float  falloff_pow;
    uint   kind;
    uint   actor_slot;
    uint   region_mask;
    uint   flags;
};

// Exact 48-byte vertex layout matching `backlot_native::tier2_deform::NativeDeformVertexWithTangentPod`.
struct DeformVertexWithTangentPod
{
    float3 pos;     // offset  0..12
    float  pad0;    // offset 12..16 (bitcast u32 region_mask)
    float3 normal;  // offset 16..28
    float  pad1;    // offset 28..32 (bitcast u32 material_id)
    float4 tangent; // offset 32..48 (.xyz = tangent, .w = handedness sign)
};

// Exact 16-byte per-vertex strain/heat output matching `DeformMaterialFeedbackPod` and PS interpolant.
struct DeformMaterialFeedbackPod
{
    float4 strain_heat; // .x=stretch_blanch, .y=compression_crease, .z=heat_flush, .w=moisture_sheen
};

// Exact 64-byte cbuffer matching `backlot_native::tier2_deform::NativeMaterialFeedbackDispatchParams`.
BACKLOT_VK_BINDING(0, 0)
cbuffer MaterialFeedbackDispatchParams : register(b0)
{
    uint   g_actor_slot;
    uint   g_primitive_offset;
    uint   g_primitive_count;
    uint   g_vertex_count;
    uint   g_region_mask_filter;
    float  g_max_displacement_m;
    float  g_normal_eps_m;
    uint   g_flags;
    float4 g_heat_moisture; // (.x = actor_heat_flush, .y = actor_moisture_sheen, .z = env_wetness, .w = preserve_weather_wetness)
    float4 g_gains;         // (.x = blanch_gain, .y = flush_gain, .z = moisture_gain, .w = crease_wrinkle_gain)
};

BACKLOT_VK_BINDING(1, 0)
StructuredBuffer<DeformFieldPod> g_primitives : register(t0);

BACKLOT_VK_BINDING(2, 0)
StructuredBuffer<DeformVertexWithTangentPod> g_src_vertices : register(t1);

BACKLOT_VK_BINDING(3, 0)
RWStructuredBuffer<DeformVertexWithTangentPod> g_dst_vertices : register(u0);

BACKLOT_VK_BINDING(4, 0)
RWStructuredBuffer<DeformMaterialFeedbackPod> g_dst_feedback : register(u1);

float3 safe_normalize_fallback(float3 v, float3 fallback)
{
    float len_sq = dot(v, v);
    if (len_sq > 1e-10f)
    {
        return v * rsqrt(len_sq);
    }
    return fallback;
}

float deform_falloff_c2(float dist_norm, float falloff_pow)
{
    if (dist_norm >= 1.0f)
    {
        return 0.0f;
    }
    float t = max(dist_norm, 0.0f);
    float u = 1.0f - t;
    float k = clamp(falloff_pow, 0.5f, 8.0f) + 2.0f;
    return pow(u, k) * (1.0f + k * t);
}

float3 compute_radial_dir(float3 rel, float3 axis, float3 normal)
{
    float axial = dot(rel, axis);
    float3 radial_vec = rel - axis * axial;
    float radial_len_sq = dot(radial_vec, radial_vec);
    if (radial_len_sq > 1e-10f)
    {
        return radial_vec * rsqrt(radial_len_sq);
    }
    float3 n_perp = normal - axis * dot(normal, axis);
    float n_perp_sq = dot(n_perp, n_perp);
    if (n_perp_sq > 1e-10f)
    {
        return n_perp * rsqrt(n_perp_sq);
    }
    return float3(0.0f, 0.0f, 0.0f);
}

float3 evaluate_single_primitive(DeformFieldPod prim, float3 pos, float3 normal, float max_disp_m, out bool in_range, float range_pad)
{
    in_range = false;

    float radius = clamp(prim.radius_m, MIN_DEFORM_RADIUS_M, 2.0f);
    float strength = clamp(prim.strength_m, -max_disp_m, max_disp_m);
    if (abs(strength) < 1e-7f)
    {
        return float3(0.0f, 0.0f, 0.0f);
    }

    bool is_aniso_stretch = (prim.kind == DEFORM_KIND_RADIAL_STRETCH)
        && ((prim.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE) != 0u);
    float rx_ratio = is_aniso_stretch
        ? ((prim.aux_vec.y > 1e-4f) ? clamp(prim.aux_vec.y, 0.25f, 4.0f) : 1.0f)
        : 1.0f;
    float rz_ratio = is_aniso_stretch
        ? ((prim.aux_vec.z > 1e-4f) ? clamp(prim.aux_vec.z, 0.25f, 4.0f) : 1.0f)
        : 1.0f;
    float bound_radius = is_aniso_stretch
        ? (radius * max(max(rx_ratio, rz_ratio), 1.0f))
        : radius;

    float3 rel = pos - prim.center_world;
    float dist_sq = dot(rel, rel);
    float padded_r = bound_radius + range_pad;
    if (dist_sq >= padded_r * padded_r)
    {
        return float3(0.0f, 0.0f, 0.0f);
    }
    in_range = true;

    float dist = sqrt(dist_sq);
    if (!is_aniso_stretch && dist >= radius)
    {
        return float3(0.0f, 0.0f, 0.0f);
    }

    float t = dist / radius;
    float3 axis = safe_normalize_fallback(prim.axis_world, float3(0.0f, 1.0f, 0.0f));
    float w = deform_falloff_c2(t, prim.falloff_pow);

    if (prim.kind == DEFORM_KIND_INDENT)
    {
        float3 disp = axis * (strength * w);
        if ((prim.flags & DEFORM_FLAG_VOLUME_PRESERVE) != 0u)
        {
            float ring_w = 4.0f * t * (1.0f - t) * w;
            float3 radial_dir = compute_radial_dir(rel, axis, normal);
            disp += radial_dir * (abs(strength) * 0.35f * ring_w);
        }
        return disp;
    }

    if (prim.kind == DEFORM_KIND_CORRIDOR_BULGE)
    {
        float3 radial_dir = compute_radial_dir(rel, axis, normal);
        return radial_dir * (strength * w);
    }

    if (prim.kind == DEFORM_KIND_SURFACE_DRAG)
    {
        float3 drag_dir = safe_normalize_fallback(prim.aux_vec, axis);
        return drag_dir * (strength * w);
    }

    if (prim.kind == DEFORM_KIND_SQUASH_VOLUME)
    {
        float3 radial_dir = compute_radial_dir(rel, axis, normal);
        float axial_norm = clamp(dot(rel, axis) / radius, -1.0f, 1.0f);
        float3 radial_disp = radial_dir * (strength * w);
        float3 axial_disp = axis * (-0.5f * strength * w * axial_norm);
        return radial_disp + axial_disp;
    }

    if (prim.kind == DEFORM_KIND_RADIAL_STRETCH)
    {
        float inner_r = clamp(prim.aux_vec.x, 0.0f, radius * 0.85f);
        float3 radial_dir = compute_radial_dir(rel, axis, normal);
        if (is_aniso_stretch)
        {
            float3 up_hint = (abs(axis.z) < 0.9f) ? float3(0.0f, 0.0f, 1.0f) : float3(1.0f, 0.0f, 0.0f);
            float3 t1 = safe_normalize_fallback(cross(axis, up_hint), float3(1.0f, 0.0f, 0.0f));
            float3 t2 = safe_normalize_fallback(cross(t1, axis), float3(0.0f, 0.0f, 1.0f));

            float axial = dot(rel, axis);
            float u_ell = dot(rel, t1) / rx_ratio;
            float v_ell = dot(rel, t2) / rz_ratio;
            float eff_dist = sqrt(u_ell * u_ell + v_ell * v_ell + axial * axial);
            if (eff_dist >= radius)
            {
                return float3(0.0f, 0.0f, 0.0f);
            }

            float w_stretch = deform_falloff_c2(eff_dist / radius, prim.falloff_pow);
            if (inner_r > 1e-5f)
            {
                if (eff_dist <= inner_r)
                {
                    w_stretch = 1.0f;
                }
                else
                {
                    float ring_t = (eff_dist - inner_r) / max(radius - inner_r, MIN_DEFORM_RADIUS_M);
                    w_stretch = deform_falloff_c2(ring_t, prim.falloff_pow);
                }
            }

            float ru = dot(radial_dir, t1);
            float rv = dot(radial_dir, t2);
            float3 aniso_dir = t1 * (ru * rx_ratio) + t2 * (rv * rz_ratio);
            return aniso_dir * (strength * w_stretch);
        }

        float w_stretch = w;
        if (inner_r > 1e-5f)
        {
            if (dist <= inner_r)
            {
                w_stretch = 1.0f;
            }
            else
            {
                float ring_t = (dist - inner_r) / max(radius - inner_r, MIN_DEFORM_RADIUS_M);
                w_stretch = deform_falloff_c2(ring_t, prim.falloff_pow);
            }
        }
        return radial_dir * (strength * w_stretch);
    }

    return float3(0.0f, 0.0f, 0.0f);
}

float3 evaluate_total_displacement(
    float3 pos,
    float3 normal,
    uint prim_offset,
    uint prim_count,
    uint actor_slot,
    uint region_filter,
    float max_disp_m,
    float range_pad,
    out bool touched)
{
    touched = false;
    float3 total_disp = float3(0.0f, 0.0f, 0.0f);

    [loop]
    for (uint i = 0u; i < prim_count; ++i)
    {
        DeformFieldPod prim = g_primitives[prim_offset + i];
        if (prim.actor_slot != actor_slot)
        {
            continue;
        }
        if (region_filter != 0u && (prim.region_mask & region_filter) == 0u)
        {
            continue;
        }
        bool local_hit = false;
        total_disp += evaluate_single_primitive(prim, pos, normal, max_disp_m, local_hit, range_pad);
        if (local_hit)
        {
            touched = true;
        }
    }

    float disp_len_sq = dot(total_disp, total_disp);
    float knee = 0.75f * max_disp_m;
    if (disp_len_sq > knee * knee && disp_len_sq > 1e-12f)
    {
        float disp_len = sqrt(disp_len_sq);
        float headroom = 0.25f * max_disp_m;
        if (headroom > 1e-6f)
        {
            float u = min((disp_len - knee) / headroom, 10.0f);
            float sat_len = knee + headroom * tanh(u);
            total_disp *= sat_len / disp_len;
        }
    }
    return total_disp;
}

// RAGE G-buffer Pixel Shader pre-pack modulation helper (RT0..RT3).
// Preserves environmental rain/mud wetness while injecting exertion moisture sheen & vascular flush.
void ApplyBacklotGBufferMaterialFeedback(
    float4 backlot_strain_heat,
    float base_roughness,
    float base_sss_weight,
    float env_wetness,
    float4 gains,
    bool preserve_weather_wetness,
    out float out_roughness,
    out float out_sss_weight,
    out float3 out_sss_tint_shift,
    out float out_wrinkle_weight)
{
    float stretch = saturate(backlot_strain_heat.x);
    float comp    = saturate(backlot_strain_heat.y);
    float heat    = saturate(backlot_strain_heat.z);
    float moist   = saturate(backlot_strain_heat.w);

    float effective_wet = preserve_weather_wetness ? max(saturate(env_wetness), moist) : moist;
    float sheen_drop = clamp(effective_wet * 0.35f * clamp(gains.z / 0.40f, 0.0f, 2.0f), 0.0f, 0.45f);
    out_roughness = clamp(base_roughness * (1.0f - sheen_drop), 0.12f, 1.0f);

    float blanch = saturate(stretch * clamp(gains.x, 0.0f, 1.5f));
    float flush  = saturate(heat * clamp(gains.y, 0.0f, 1.5f));
    out_sss_weight = saturate(base_sss_weight + 0.28f * flush - 0.14f * blanch);
    out_sss_tint_shift = clamp(
        float3(0.22f * flush + 0.08f * blanch, -0.12f * flush + 0.06f * blanch, -0.14f * flush + 0.04f * blanch),
        float3(-0.5f, -0.5f, -0.5f),
        float3(0.5f, 0.5f, 0.5f));
    out_wrinkle_weight = saturate(comp * clamp(gains.w, 0.0f, 1.5f));
}

[numthreads(64, 1, 1)]
void CSMainMaterialFeedback(uint3 dispatch_id : SV_DispatchThreadID)
{
    uint idx = dispatch_id.x;
    if (idx >= g_vertex_count)
    {
        return;
    }

    DeformVertexWithTangentPod v = g_src_vertices[idx];
    float heat_flush = saturate(g_heat_moisture.x);
    float moist_sheen = saturate(g_heat_moisture.y);

    uint prim_count = min(g_primitive_count, MAX_DEFORM_PRIMITIVES_PER_ACTOR);
    if (prim_count == 0u)
    {
        g_dst_vertices[idx] = v;
        DeformMaterialFeedbackPod fb_idle;
        fb_idle.strain_heat = float4(0.0f, 0.0f, heat_flush, moist_sheen);
        g_dst_feedback[idx] = fb_idle;
        return;
    }

    float max_disp_m = (g_max_displacement_m > 0.0f) ? g_max_displacement_m : DEFAULT_MAX_DISPLACEMENT_M;
    float eps_m      = (g_normal_eps_m > 1e-5f) ? g_normal_eps_m : DEFAULT_NORMAL_EPS_M;
    float3 unit_n    = safe_normalize_fallback(v.normal, float3(0.0f, 0.0f, 1.0f));

    bool touched = false;
    float3 d0 = evaluate_total_displacement(
        v.pos,
        unit_n,
        g_primitive_offset,
        prim_count,
        g_actor_slot,
        g_region_mask_filter,
        max_disp_m,
        eps_m * 2.0f,
        touched);

    if (!touched)
    {
        g_dst_vertices[idx] = v;
        DeformMaterialFeedbackPod fb_untouched;
        fb_untouched.strain_heat = float4(0.0f, 0.0f, heat_flush, moist_sheen);
        g_dst_feedback[idx] = fb_untouched;
        return;
    }

    float3 out_pos = v.pos + d0;
    float3 out_normal = unit_n;

    float3 up_hint = (abs(unit_n.z) < 0.9f) ? float3(0.0f, 0.0f, 1.0f) : float3(1.0f, 0.0f, 0.0f);
    float3 t1 = safe_normalize_fallback(cross(up_hint, unit_n), float3(1.0f, 0.0f, 0.0f));
    float3 t2 = cross(unit_n, t1);

    bool unused_hit1 = false;
    bool unused_hit2 = false;
    float3 d1 = evaluate_total_displacement(
        v.pos + t1 * eps_m,
        unit_n,
        g_primitive_offset,
        prim_count,
        g_actor_slot,
        g_region_mask_filter,
        max_disp_m,
        0.0f,
        unused_hit1);
    float3 d2 = evaluate_total_displacement(
        v.pos + t2 * eps_m,
        unit_n,
        g_primitive_offset,
        prim_count,
        g_actor_slot,
        g_region_mask_filter,
        max_disp_m,
        0.0f,
        unused_hit2);

    float3 e1 = t1 * eps_m + (d1 - d0);
    float3 e2 = t2 * eps_m + (d2 - d0);
    float3 raw_n = cross(e1, e2);
    float raw_n_sq = dot(raw_n, raw_n);
    if (raw_n_sq > 1e-14f)
    {
        out_normal = raw_n * rsqrt(raw_n_sq);
    }

    // Analytical tangent-plane area Jacobian + Gram-Schmidt tangent re-orthonormalization.
    float area_ratio = clamp(length(raw_n) / max(eps_m * eps_m, 1e-10f), 0.2f, 3.0f);
    float stretch_blanch = saturate((area_ratio - 1.0f) * 1.8f);
    float compression_crease = saturate((1.0f - area_ratio) * 1.8f);

    float3 in_tan = safe_normalize_fallback(v.tangent.xyz, t1);
    float u_t = dot(in_tan, t1);
    float v_t = dot(in_tan, t2);
    float w_n = dot(in_tan, unit_n);
    float3 pushed_t = (e1 * u_t + e2 * v_t) / max(eps_m, 1e-6f) + out_normal * w_n;
    float3 ortho_t = pushed_t - out_normal * dot(pushed_t, out_normal);
    float3 fallback_t = safe_normalize_fallback(t1 - out_normal * dot(t1, out_normal), float3(1.0f, 0.0f, 0.0f));
    float3 out_tan = safe_normalize_fallback(ortho_t, fallback_t);

    DeformVertexWithTangentPod dst;
    dst.pos     = out_pos;
    dst.pad0    = v.pad0;
    dst.normal  = out_normal;
    dst.pad1    = v.pad1;
    dst.tangent = float4(out_tan, v.tangent.w);
    g_dst_vertices[idx] = dst;

    DeformMaterialFeedbackPod fb;
    fb.strain_heat = float4(stretch_blanch, compression_crease, heat_flush, moist_sheen);
    g_dst_feedback[idx] = fb;
}
