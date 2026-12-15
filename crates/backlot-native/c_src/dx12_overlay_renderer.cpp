// Dynamic zero-static-link D3D12 2D/text/gizmo + 3D custom body & Tier 2 compute renderer compiled on Windows only.
// Zero C++ STL, zero exceptions, zero static d3d12.lib / dxgi.lib / d3dcompiler.lib linkage.

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <d3dcompiler.h>
#include <stdint.h>
#include <string.h>

namespace {

static const GUID BACKLOT_IID_ID3D12Device = {
    0x189819f1u, 0x1db6u, 0x4b57u, { 0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7 }
};
static const GUID BACKLOT_IID_ID3D12Resource = {
    0x696442beu, 0xa72eu, 0x4059u, { 0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad }
};
static const GUID BACKLOT_IID_ID3D12RootSignature = {
    0xc54a6b66u, 0x72dfu, 0x4ee8u, { 0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14 }
};
static const GUID BACKLOT_IID_ID3D12PipelineState = {
    0x765a30f3u, 0xf624u, 0x4c6fu, { 0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45 }
};
static const GUID BACKLOT_IID_ID3D12DescriptorHeap = {
    0x8efb471du, 0x616cu, 0x4f49u, { 0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51 }
};
static const GUID BACKLOT_IID_ID3D12CommandAllocator = {
    0x6102dee4u, 0xaf59u, 0x4b09u, { 0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24 }
};
static const GUID BACKLOT_IID_ID3D12GraphicsCommandList = {
    0x5b160d0fu, 0xac1bu, 0x4185u, { 0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55 }
};
static const GUID BACKLOT_IID_ID3D12Fence = {
    0x0a753dcfu, 0xc4d8u, 0x4b91u, { 0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76 }
};
static const GUID BACKLOT_IID_IDXGISwapChain3 = {
    0x94d99bdbu, 0xf1f8u, 0x4ab0u, { 0xb2, 0x36, 0x7d, 0xa0, 0x17, 0x0e, 0xda, 0xb1 }
};

typedef HRESULT(WINAPI* FnD3D12CreateDevice)(
    IUnknown*,
    D3D_FEATURE_LEVEL,
    REFIID,
    void**);
typedef HRESULT(WINAPI* FnSerializeRootSignature)(
    const D3D12_ROOT_SIGNATURE_DESC*,
    D3D_ROOT_SIGNATURE_VERSION,
    ID3DBlob**,
    ID3DBlob**);
typedef HRESULT(WINAPI* FnD3DCompile)(
    LPCVOID,
    SIZE_T,
    LPCSTR,
    const D3D_SHADER_MACRO*,
    ID3DInclude*,
    LPCSTR,
    LPCSTR,
    UINT,
    UINT,
    ID3DBlob**,
    ID3DBlob**);
typedef void(WINAPI* FnExecuteCommandLists)(
    ID3D12CommandQueue*,
    UINT,
    ID3D12CommandList* const*);

struct OverlayGpuVertex {
    float pos_ndc[2];
    float uv[2];
    float color[4];
};
static_assert(sizeof(OverlayGpuVertex) == 32, "OverlayGpuVertex must be 32 bytes");

struct CustomMeshActorDrawC {
    uint32_t actor_slot;
    uint32_t vertex_offset;
    uint32_t vertex_count;
    uint32_t index_offset;
    uint32_t index_count;
    float cutaway_plane[4];
    uint32_t flags;
};
static_assert(sizeof(CustomMeshActorDrawC) == 40, "CustomMeshActorDrawC must be 40 bytes");

struct DeformVertexPodC {
    float pos[3];
    uint32_t region_mask;
    float normal[3];
    uint32_t material_id;
};
static_assert(sizeof(DeformVertexPodC) == 32, "DeformVertexPodC must be 32 bytes");

struct DeformFieldPodC {
    float center_world[3];
    float radius_m;
    float axis_world[3];
    float strength_m;
    float aux_vec[3];
    float falloff_pow;
    uint32_t kind;
    uint32_t actor_slot;
    uint32_t region_mask;
    uint32_t flags;
};
static_assert(sizeof(DeformFieldPodC) == 64, "DeformFieldPodC must be 64 bytes");

struct DeformDispatchParamsC {
    uint32_t actor_slot;
    uint32_t primitive_offset;
    uint32_t primitive_count;
    uint32_t vertex_count;
    uint32_t region_mask_filter;
    float max_displacement_m;
    float normal_eps_m;
    uint32_t flags;
};
static_assert(sizeof(DeformDispatchParamsC) == 32, "DeformDispatchParamsC must be 32 bytes");

struct MeshDrawConstantsC {
    float view_proj[16];
    float cam_pos[4];
    float cutaway_plane[4];
};
static_assert(sizeof(MeshDrawConstantsC) == 96, "MeshDrawConstantsC must be 96 bytes (24 DWORDs)");

static const char* BACKLOT_OVERLAY_HLSL =
    "Texture2D fontAtlas : register(t0);\n"
    "SamplerState fontSampler : register(s0);\n"
    "struct VSIn {\n"
    "    float2 pos : POSITION;\n"
    "    float2 uv  : TEXCOORD0;\n"
    "    float4 col : COLOR;\n"
    "};\n"
    "struct VSOut {\n"
    "    float4 pos : SV_Position;\n"
    "    float2 uv  : TEXCOORD0;\n"
    "    float4 col : COLOR;\n"
    "};\n"
    "VSOut VSMain(VSIn i) {\n"
    "    VSOut o;\n"
    "    o.pos = float4(i.pos.x, i.pos.y, 0.0f, 1.0f);\n"
    "    o.uv = i.uv;\n"
    "    o.col = i.col;\n"
    "    return o;\n"
    "}\n"
    "float4 PSMain(VSOut i) : SV_Target {\n"
    "    float4 tex = fontAtlas.Sample(fontSampler, i.uv);\n"
    "    return float4(i.col.rgb * tex.rgb, i.col.a * tex.a);\n"
    "}\n";

static const char* BACKLOT_CUSTOM_MESH_HLSL =
    "cbuffer MeshDrawCB : register(b0) {\n"
    "    column_major float4x4 view_proj;\n"
    "    float4 cam_pos;\n"
    "    float4 cutaway_plane;\n"
    "};\n"
    "struct VSIn {\n"
    "    float3 pos         : POSITION;\n"
    "    uint   region_mask : TEXCOORD0;\n"
    "    float3 normal      : NORMAL;\n"
    "    uint   material_id : TEXCOORD1;\n"
    "};\n"
    "struct VSOut {\n"
    "    float4 clip_pos     : SV_Position;\n"
    "    float3 world_pos    : TEXCOORD0;\n"
    "    float3 world_normal : TEXCOORD1;\n"
    "    nointerpolation uint material_id : TEXCOORD2;\n"
    "};\n"
    "VSOut VSMain(VSIn i) {\n"
    "    VSOut o;\n"
    "    o.clip_pos = mul(view_proj, float4(i.pos, 1.0f));\n"
    "    o.world_pos = i.pos;\n"
    "    o.world_normal = i.normal;\n"
    "    o.material_id = i.material_id;\n"
    "    return o;\n"
    "}\n"
    "float3 material_albedo(uint mat_id) {\n"
    "    if (mat_id == 0u) return float3(0.84f, 0.66f, 0.55f);\n"
    "    if (mat_id == 1u) return float3(0.78f, 0.50f, 0.47f);\n"
    "    if (mat_id == 2u) return float3(0.46f, 0.17f, 0.20f);\n"
    "    if (mat_id == 3u) return float3(0.79f, 0.56f, 0.50f);\n"
    "    if (mat_id == 4u) return float3(0.48f, 0.18f, 0.21f);\n"
    "    if (mat_id == 5u) return float3(0.76f, 0.54f, 0.48f);\n"
    "    if (mat_id == 6u) return float3(0.42f, 0.17f, 0.19f);\n"
    "    if (mat_id == 7u) return float3(0.82f, 0.64f, 0.53f);\n"
    "    if (mat_id == 8u) return float3(0.92f, 0.90f, 0.88f);\n"
    "    if (mat_id == 9u) return float3(0.38f, 0.27f, 0.18f);\n"
    "    if (mat_id == 10u) return float3(0.04f, 0.04f, 0.05f);\n"
    "    return float3(0.72f, 0.64f, 0.60f);\n"
    "}\n"
    "float4 PSMain(VSOut i, bool is_front_face : SV_IsFrontFace) : SV_Target {\n"
    "    if (cam_pos.w > 0.5f && (dot(i.world_pos, cutaway_plane.xyz) - cutaway_plane.w) < 0.0f) {\n"
    "        discard;\n"
    "    }\n"
    "    float n_len_sq = dot(i.world_normal, i.world_normal);\n"
    "    float3 n = (n_len_sq > 1e-10f) ? (i.world_normal * rsqrt(n_len_sq)) : float3(0.0f, 0.0f, 1.0f);\n"
    "    if (!is_front_face) {\n"
    "        n = -n;\n"
    "    }\n"
    "    float3 v_raw = cam_pos.xyz - i.world_pos;\n"
    "    float v_len_sq = dot(v_raw, v_raw);\n"
    "    float3 v_dir = (v_len_sq > 1e-10f) ? (v_raw * rsqrt(v_len_sq)) : float3(0.0f, -1.0f, 0.0f);\n"
    "    float hemi = saturate(n.z * 0.5f + 0.5f);\n"
    "    float3 ambient = lerp(float3(0.22f, 0.18f, 0.20f), float3(0.42f, 0.40f, 0.44f), hemi);\n"
    "    float3 key_dir = normalize(float3(0.45f, -0.55f, 0.70f));\n"
    "    float ndotl_key = saturate(dot(n, key_dir));\n"
    "    float3 fill_dir = normalize(float3(-0.60f, 0.50f, 0.25f));\n"
    "    float ndotl_fill = saturate(dot(n, fill_dir));\n"
    "    float ndotv = saturate(dot(n, v_dir));\n"
    "    float one_minus = max(1.0f - ndotv, 0.0f);\n"
    "    float fresnel = one_minus * one_minus * one_minus;\n"
    "    bool is_eye = (i.material_id >= 8u && i.material_id <= 10u);\n"
    "    bool is_mucosa = (i.material_id == 2u || i.material_id == 4u || i.material_id == 6u);\n"
    "    float rim = fresnel * (is_eye ? 0.10f : (is_mucosa ? 0.14f : 0.22f));\n"
    "    float3 h_raw = key_dir + v_dir;\n"
    "    float h_len_sq = dot(h_raw, h_raw);\n"
    "    float3 h_dir = (h_len_sq > 1e-10f) ? (h_raw * rsqrt(h_len_sq)) : key_dir;\n"
    "    float ndoth = saturate(dot(n, h_dir));\n"
    "    float p2 = ndoth * ndoth;\n"
    "    float p4 = p2 * p2;\n"
    "    float p8 = p4 * p4;\n"
    "    float p16 = p8 * p8;\n"
    "    float spec = is_eye ? ((p16 * p16) * 0.55f) : ((p16 * p8) * (is_mucosa ? 0.10f : 0.14f));\n"
    "    float3 albedo = material_albedo(i.material_id);\n"
    "    float3 spec_tint = is_eye\n"
    "        ? float3(1.0f, 1.0f, 1.0f)\n"
    "        : (is_mucosa ? float3(0.98f, 0.86f, 0.84f) : float3(0.95f, 0.92f, 0.90f));\n"
    "    float3 lit = albedo * (ambient + float3(0.85f, 0.82f, 0.78f) * ndotl_key + float3(0.25f, 0.28f, 0.34f) * ndotl_fill)\n"
    "        + spec_tint * (rim + spec);\n"
    "    return float4(saturate(lit), 1.0f);\n"
    "}\n";

static const uint32_t MAX_CACHED_BUFFERS = 8;
static const uint32_t kOverlayFrameCount = 3;
static const uint32_t kMaxCustomMeshActors = 16;
static const uint32_t kMaxPrimitivesPerActor = 24;
static const uint32_t kCustomMeshFlagCutawayActive = 1u << 0;
static const uint32_t kMeshSrvDescriptorsPerFrame = 1u + kMaxCustomMeshActors * 2u;
static const uint32_t kTotalSrvHeapDescriptors =
    1u + kOverlayFrameCount * kMeshSrvDescriptorsPerFrame;

struct OverlayFrameSlot {
    ID3D12CommandAllocator* cmd_alloc;
    ID3D12Resource* vb;
    uint32_t vb_bytes;
    ID3D12Resource* ib;
    uint32_t ib_bytes;
    uint64_t fence_value;
};

struct CustomMeshFrameSlot {
    ID3D12CommandAllocator* cmd_alloc;
    ID3D12Resource* src_vb_upload;
    uint32_t src_vb_upload_bytes;
    ID3D12Resource* src_vb_default;
    uint32_t src_vb_default_bytes;
    D3D12_RESOURCE_STATES src_vb_state;
    ID3D12Resource* dst_vb_default;
    uint32_t dst_vb_default_bytes;
    D3D12_RESOURCE_STATES dst_vb_state;
    ID3D12Resource* ib_upload;
    uint32_t ib_upload_bytes;
    ID3D12Resource* fields_upload;
    uint32_t fields_upload_bytes;
    uint64_t fence_value;
};

struct OverlayDx12State {
    ID3D12Device* device;
    ID3D12RootSignature* root_sig;
    ID3D12PipelineState* pso;
    DXGI_FORMAT rtv_format;
    ID3DBlob* vs_blob;
    ID3DBlob* ps_blob;
    ID3D12DescriptorHeap* rtv_heap;
    uint32_t rtv_stride;
    ID3D12DescriptorHeap* srv_heap;
    uint32_t srv_stride;
    ID3D12DescriptorHeap* dsv_heap;
    ID3D12Resource* dsv_tex;
    uint32_t dsv_w;
    uint32_t dsv_h;
    ID3D12RootSignature* mesh_root_sig;
    ID3D12PipelineState* mesh_pso;
    DXGI_FORMAT mesh_rtv_format;
    ID3DBlob* mesh_vs_blob;
    ID3DBlob* mesh_ps_blob;
    ID3D12RootSignature* compute_root_sig;
    ID3D12PipelineState* compute_pso;
    bool compute_pso_failed;
    OverlayFrameSlot frames[kOverlayFrameCount];
    uint32_t frame_cursor;
    ID3D12GraphicsCommandList* cmd_list;
    CustomMeshFrameSlot mesh_frames[kOverlayFrameCount];
    uint32_t mesh_frame_cursor;
    ID3D12GraphicsCommandList* mesh_cmd_list;
    ID3D12Fence* fence;
    HANDLE fence_event;
    uint64_t next_fence_value;
    ID3D12Resource* back_buffers[MAX_CACHED_BUFFERS];
    uint32_t buffer_count;
    ID3D12Resource* font_tex;
    ID3D12Resource* font_upload;
    bool font_uploaded;
    ID3D12CommandAllocator* capture_cmd_alloc;
    ID3D12GraphicsCommandList* capture_cmd_list;
    ID3D12Resource* capture_readback;
    uint64_t capture_readback_bytes;
    uint64_t capture_fence_value;
};

static SRWLOCK g_lock = SRWLOCK_INIT;
static OverlayDx12State g_state = {};

template <typename T>
void safe_release(T*& p) {
    if (p != nullptr) {
        p->Release();
        p = nullptr;
    }
}

void clear_inspection_slot(UINT i);

void wait_for_fence_value_locked(uint64_t target) {
    if (target == 0 || g_state.fence == nullptr || g_state.fence_event == nullptr) {
        return;
    }
    uint64_t completed = g_state.fence->GetCompletedValue();
    if (completed == UINT64_MAX) {
        // Device removed / hung: fail gracefully instead of deadlocking Present.
        return;
    }
    if (completed < target) {
        if (SUCCEEDED(g_state.fence->SetEventOnCompletion(target, g_state.fence_event))) {
            WaitForSingleObject(g_state.fence_event, 2000);
        }
    }
}

bool is_fence_slot_ready_locked(uint64_t target) {
    if (target == 0 || g_state.fence == nullptr) {
        return true;
    }
    uint64_t completed = g_state.fence->GetCompletedValue();
    if (completed == UINT64_MAX) {
        return false;
    }
    return completed >= target;
}

void wait_for_all_frames_locked() {
    uint64_t max_val = g_state.capture_fence_value;
    for (uint32_t i = 0; i < kOverlayFrameCount; ++i) {
        if (g_state.frames[i].fence_value > max_val) {
            max_val = g_state.frames[i].fence_value;
        }
        if (g_state.mesh_frames[i].fence_value > max_val) {
            max_val = g_state.mesh_frames[i].fence_value;
        }
    }
    wait_for_fence_value_locked(max_val);
}

void release_capture_resources_locked() {
    safe_release(g_state.capture_readback);
    g_state.capture_readback_bytes = 0;
    safe_release(g_state.capture_cmd_list);
    safe_release(g_state.capture_cmd_alloc);
    g_state.capture_fence_value = 0;
}

void release_depth_buffer_locked() {
    safe_release(g_state.dsv_tex);
    g_state.dsv_w = 0;
    g_state.dsv_h = 0;
}

void release_back_buffers_locked() {
    for (uint32_t i = 0; i < MAX_CACHED_BUFFERS; ++i) {
        safe_release(g_state.back_buffers[i]);
    }
    g_state.buffer_count = 0;
}

void shutdown_locked() {
    wait_for_all_frames_locked();
    release_capture_resources_locked();
    release_depth_buffer_locked();
    release_back_buffers_locked();
    for (uint32_t i = 0; i < kOverlayFrameCount; ++i) {
        clear_inspection_slot(i);
        safe_release(g_state.frames[i].vb);
        g_state.frames[i].vb_bytes = 0;
        safe_release(g_state.frames[i].ib);
        g_state.frames[i].ib_bytes = 0;
        safe_release(g_state.frames[i].cmd_alloc);
        g_state.frames[i].fence_value = 0;

        safe_release(g_state.mesh_frames[i].src_vb_upload);
        g_state.mesh_frames[i].src_vb_upload_bytes = 0;
        safe_release(g_state.mesh_frames[i].src_vb_default);
        g_state.mesh_frames[i].src_vb_default_bytes = 0;
        g_state.mesh_frames[i].src_vb_state = D3D12_RESOURCE_STATE_COMMON;
        safe_release(g_state.mesh_frames[i].dst_vb_default);
        g_state.mesh_frames[i].dst_vb_default_bytes = 0;
        g_state.mesh_frames[i].dst_vb_state = D3D12_RESOURCE_STATE_COMMON;
        safe_release(g_state.mesh_frames[i].ib_upload);
        g_state.mesh_frames[i].ib_upload_bytes = 0;
        safe_release(g_state.mesh_frames[i].fields_upload);
        g_state.mesh_frames[i].fields_upload_bytes = 0;
        safe_release(g_state.mesh_frames[i].cmd_alloc);
        g_state.mesh_frames[i].fence_value = 0;
    }
    g_state.frame_cursor = 0;
    g_state.mesh_frame_cursor = 0;
    safe_release(g_state.font_tex);
    safe_release(g_state.font_upload);
    g_state.font_uploaded = false;
    safe_release(g_state.mesh_cmd_list);
    safe_release(g_state.cmd_list);
    safe_release(g_state.dsv_heap);
    safe_release(g_state.srv_heap);
    g_state.srv_stride = 0;
    safe_release(g_state.rtv_heap);
    g_state.rtv_stride = 0;
    safe_release(g_state.compute_pso);
    safe_release(g_state.compute_root_sig);
    g_state.compute_pso_failed = false;
    safe_release(g_state.mesh_pso);
    safe_release(g_state.mesh_root_sig);
    safe_release(g_state.mesh_vs_blob);
    safe_release(g_state.mesh_ps_blob);
    g_state.mesh_rtv_format = DXGI_FORMAT_UNKNOWN;
    safe_release(g_state.pso);
    safe_release(g_state.root_sig);
    safe_release(g_state.vs_blob);
    safe_release(g_state.ps_blob);
    safe_release(g_state.fence);
    if (g_state.fence_event != nullptr) {
        CloseHandle(g_state.fence_event);
        g_state.fence_event = nullptr;
    }
    safe_release(g_state.device);
    g_state.rtv_format = DXGI_FORMAT_UNKNOWN;
    g_state.next_fence_value = 0;
}

ID3D12Resource* create_buffer_for_device(
    ID3D12Device* dev,
    uint64_t bytes,
    D3D12_HEAP_TYPE heap_type,
    D3D12_RESOURCE_FLAGS flags,
    D3D12_RESOURCE_STATES initial_state) {
    D3D12_HEAP_PROPERTIES hp;
    memset(&hp, 0, sizeof(hp));
    hp.Type = heap_type;

    D3D12_RESOURCE_DESC rd;
    memset(&rd, 0, sizeof(rd));
    rd.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    rd.Width = bytes;
    rd.Height = 1;
    rd.DepthOrArraySize = 1;
    rd.MipLevels = 1;
    rd.SampleDesc.Count = 1;
    rd.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    rd.Flags = flags;

    ID3D12Resource* res = nullptr;
    if (FAILED(dev->CreateCommittedResource(
            &hp,
            D3D12_HEAP_FLAG_NONE,
            &rd,
            initial_state,
            nullptr,
            BACKLOT_IID_ID3D12Resource,
            reinterpret_cast<void**>(&res)))) {
        return nullptr;
    }
    return res;
}

ID3D12Resource* create_upload_buffer_locked(uint32_t bytes) {
    return create_buffer_for_device(
        g_state.device,
        bytes,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_FLAG_NONE,
        D3D12_RESOURCE_STATE_GENERIC_READ);
}

bool ensure_upload_buffer_locked(ID3D12Resource*& buf, uint32_t& cap, uint32_t req_bytes) {
    if (req_bytes == 0) {
        return true;
    }
    if (buf != nullptr && req_bytes <= cap) {
        return true;
    }
    safe_release(buf);
    cap = 0;
    uint32_t alloc_bytes = req_bytes < 65536u ? 65536u : ((req_bytes + 255u) & ~255u);
    buf = create_upload_buffer_locked(alloc_bytes);
    if (buf == nullptr) {
        return false;
    }
    cap = alloc_bytes;
    return true;
}

bool ensure_default_buffer_locked(
    ID3D12Resource*& buf,
    uint32_t& cap,
    D3D12_RESOURCE_STATES& state,
    uint32_t req_bytes,
    D3D12_RESOURCE_FLAGS flags,
    D3D12_RESOURCE_STATES initial_state) {
    if (req_bytes == 0) {
        return true;
    }
    if (buf != nullptr && req_bytes <= cap) {
        return true;
    }
    safe_release(buf);
    cap = 0;
    state = D3D12_RESOURCE_STATE_COMMON;
    uint32_t alloc_bytes = req_bytes < 65536u ? 65536u : ((req_bytes + 255u) & ~255u);
    buf = create_buffer_for_device(
        g_state.device,
        alloc_bytes,
        D3D12_HEAP_TYPE_DEFAULT,
        flags,
        initial_state);
    if (buf == nullptr) {
        return false;
    }
    cap = alloc_bytes;
    state = initial_state;
    return true;
}

void transition_resource_locked(
    ID3D12GraphicsCommandList* cmd_list,
    ID3D12Resource* res,
    D3D12_RESOURCE_STATES before,
    D3D12_RESOURCE_STATES after) {
    if (before == after || res == nullptr) {
        return;
    }
    D3D12_RESOURCE_BARRIER barrier;
    memset(&barrier, 0, sizeof(barrier));
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    barrier.Transition.pResource = res;
    barrier.Transition.StateBefore = before;
    barrier.Transition.StateAfter = after;
    barrier.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    cmd_list->ResourceBarrier(1, &barrier);
}

bool serialize_and_create_root_sig_for_device(
    ID3D12Device* dev,
    const D3D12_ROOT_SIGNATURE_DESC* rs_desc,
    ID3D12RootSignature** out_sig) {
    HMODULE d3d12_mod = GetModuleHandleA("d3d12.dll");
    if (d3d12_mod == nullptr) {
        return false;
    }
    auto fn_serialize = reinterpret_cast<FnSerializeRootSignature>(
        GetProcAddress(d3d12_mod, "D3D12SerializeRootSignature"));
    if (fn_serialize == nullptr) {
        return false;
    }

    ID3DBlob* sig_blob = nullptr;
    ID3DBlob* err_blob = nullptr;
    HRESULT hr = fn_serialize(rs_desc, D3D_ROOT_SIGNATURE_VERSION_1, &sig_blob, &err_blob);
    safe_release(err_blob);
    if (FAILED(hr) || sig_blob == nullptr) {
        safe_release(sig_blob);
        return false;
    }
    hr = dev->CreateRootSignature(
        0,
        sig_blob->GetBufferPointer(),
        sig_blob->GetBufferSize(),
        BACKLOT_IID_ID3D12RootSignature,
        reinterpret_cast<void**>(out_sig));
    safe_release(sig_blob);
    return SUCCEEDED(hr) && (*out_sig != nullptr);
}

bool compile_hlsl_shader(
    const char* src,
    const char* source_name,
    const char* entry,
    const char* target,
    ID3DBlob** out_blob) {
    if (*out_blob != nullptr) {
        return true;
    }
    HMODULE compiler = GetModuleHandleA("d3dcompiler_47.dll");
    if (compiler == nullptr) {
        compiler = LoadLibraryA("d3dcompiler_47.dll");
    }
    if (compiler == nullptr) {
        return false;
    }
    auto fn_compile =
        reinterpret_cast<FnD3DCompile>(GetProcAddress(compiler, "D3DCompile"));
    if (fn_compile == nullptr) {
        return false;
    }
    size_t src_len = strlen(src);
    ID3DBlob* err = nullptr;
    HRESULT hr = fn_compile(
        src,
        src_len,
        source_name,
        nullptr,
        nullptr,
        entry,
        target,
        0,
        0,
        out_blob,
        &err);
    safe_release(err);
    return SUCCEEDED(hr) && (*out_blob != nullptr);
}

bool build_compute_root_sig_for_device(ID3D12Device* dev, ID3D12RootSignature** out_sig) {
    D3D12_DESCRIPTOR_RANGE range_t0;
    memset(&range_t0, 0, sizeof(range_t0));
    range_t0.RangeType = D3D12_DESCRIPTOR_RANGE_TYPE_SRV;
    range_t0.NumDescriptors = 1;
    range_t0.BaseShaderRegister = 0;

    D3D12_DESCRIPTOR_RANGE range_t1;
    memset(&range_t1, 0, sizeof(range_t1));
    range_t1.RangeType = D3D12_DESCRIPTOR_RANGE_TYPE_SRV;
    range_t1.NumDescriptors = 1;
    range_t1.BaseShaderRegister = 1;

    D3D12_DESCRIPTOR_RANGE range_u0;
    memset(&range_u0, 0, sizeof(range_u0));
    range_u0.RangeType = D3D12_DESCRIPTOR_RANGE_TYPE_UAV;
    range_u0.NumDescriptors = 1;
    range_u0.BaseShaderRegister = 0;

    D3D12_ROOT_PARAMETER params[4];
    memset(params, 0, sizeof(params));

    // Root param 0: b0 DeformDispatchParams (32 bytes = 8 DWORDs)
    params[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    params[0].Constants.ShaderRegister = 0;
    params[0].Constants.RegisterSpace = 0;
    params[0].Constants.Num32BitValues = 8;
    params[0].ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;

    // Root param 1: t0 StructuredBuffer<DeformFieldPod>
    params[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    params[1].DescriptorTable.NumDescriptorRanges = 1;
    params[1].DescriptorTable.pDescriptorRanges = &range_t0;
    params[1].ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;

    // Root param 2: t1 StructuredBuffer<DeformVertexPod>
    params[2].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    params[2].DescriptorTable.NumDescriptorRanges = 1;
    params[2].DescriptorTable.pDescriptorRanges = &range_t1;
    params[2].ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;

    // Root param 3: u0 RWStructuredBuffer<DeformVertexPod>
    params[3].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    params[3].DescriptorTable.NumDescriptorRanges = 1;
    params[3].DescriptorTable.pDescriptorRanges = &range_u0;
    params[3].ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;

    D3D12_ROOT_SIGNATURE_DESC rs_desc;
    memset(&rs_desc, 0, sizeof(rs_desc));
    rs_desc.NumParameters = 4;
    rs_desc.pParameters = params;
    rs_desc.Flags = D3D12_ROOT_SIGNATURE_FLAG_NONE;

    return serialize_and_create_root_sig_for_device(dev, &rs_desc, out_sig);
}

bool build_mesh_root_sig_for_device(ID3D12Device* dev, ID3D12RootSignature** out_sig) {
    D3D12_ROOT_PARAMETER param;
    memset(&param, 0, sizeof(param));
    param.ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    param.Constants.ShaderRegister = 0;
    param.Constants.RegisterSpace = 0;
    param.Constants.Num32BitValues = 24; // view_proj (16) + cam_pos (4) + cutaway_plane (4)
    param.ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;

    D3D12_ROOT_SIGNATURE_DESC rs_desc;
    memset(&rs_desc, 0, sizeof(rs_desc));
    rs_desc.NumParameters = 1;
    rs_desc.pParameters = &param;
    rs_desc.Flags = D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT;

    return serialize_and_create_root_sig_for_device(dev, &rs_desc, out_sig);
}

bool build_mesh_graphics_pso_for_device(
    ID3D12Device* dev,
    ID3D12RootSignature* root_sig,
    ID3DBlob* vs_blob,
    ID3DBlob* ps_blob,
    DXGI_FORMAT rtv_format,
    ID3D12PipelineState** out_pso) {
    D3D12_INPUT_ELEMENT_DESC inputs[4] = {};
    inputs[0].SemanticName = "POSITION";
    inputs[0].SemanticIndex = 0;
    inputs[0].Format = DXGI_FORMAT_R32G32B32_FLOAT;
    inputs[0].AlignedByteOffset = 0;
    inputs[0].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    inputs[1].SemanticName = "TEXCOORD";
    inputs[1].SemanticIndex = 0;
    inputs[1].Format = DXGI_FORMAT_R32_UINT;
    inputs[1].AlignedByteOffset = 12;
    inputs[1].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    inputs[2].SemanticName = "NORMAL";
    inputs[2].SemanticIndex = 0;
    inputs[2].Format = DXGI_FORMAT_R32G32B32_FLOAT;
    inputs[2].AlignedByteOffset = 16;
    inputs[2].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    inputs[3].SemanticName = "TEXCOORD";
    inputs[3].SemanticIndex = 1;
    inputs[3].Format = DXGI_FORMAT_R32_UINT;
    inputs[3].AlignedByteOffset = 28;
    inputs[3].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    D3D12_GRAPHICS_PIPELINE_STATE_DESC pso_desc;
    memset(&pso_desc, 0, sizeof(pso_desc));
    pso_desc.pRootSignature = root_sig;
    pso_desc.VS.pShaderBytecode = vs_blob->GetBufferPointer();
    pso_desc.VS.BytecodeLength = vs_blob->GetBufferSize();
    pso_desc.PS.pShaderBytecode = ps_blob->GetBufferPointer();
    pso_desc.PS.BytecodeLength = ps_blob->GetBufferSize();

    pso_desc.BlendState.RenderTarget[0].BlendEnable = FALSE;
    pso_desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL;

    pso_desc.SampleMask = D3D12_DEFAULT_SAMPLE_MASK;
    pso_desc.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    pso_desc.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    pso_desc.RasterizerState.DepthClipEnable = TRUE;

    pso_desc.DepthStencilState.DepthEnable = TRUE;
    pso_desc.DepthStencilState.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ALL;
    pso_desc.DepthStencilState.DepthFunc = D3D12_COMPARISON_FUNC_LESS_EQUAL;
    pso_desc.DepthStencilState.StencilEnable = FALSE;

    pso_desc.InputLayout.pInputElementDescs = inputs;
    pso_desc.InputLayout.NumElements = 4;
    pso_desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    pso_desc.NumRenderTargets = 1;
    pso_desc.RTVFormats[0] = rtv_format;
    pso_desc.DSVFormat = DXGI_FORMAT_D32_FLOAT;
    pso_desc.SampleDesc.Count = 1;

    return SUCCEEDED(dev->CreateGraphicsPipelineState(
               &pso_desc,
               BACKLOT_IID_ID3D12PipelineState,
               reinterpret_cast<void**>(out_pso))) &&
           (*out_pso != nullptr);
}

bool ensure_pso_locked(DXGI_FORMAT rtv_format) {
    if (g_state.pso != nullptr && g_state.rtv_format == rtv_format) {
        return true;
    }
    if (g_state.pso != nullptr) {
        wait_for_all_frames_locked();
        safe_release(g_state.pso);
    }
    if (!compile_hlsl_shader(
            BACKLOT_OVERLAY_HLSL,
            "BacklotOverlay.hlsl",
            "VSMain",
            "vs_5_0",
            &g_state.vs_blob) ||
        !compile_hlsl_shader(
            BACKLOT_OVERLAY_HLSL,
            "BacklotOverlay.hlsl",
            "PSMain",
            "ps_5_0",
            &g_state.ps_blob)) {
        return false;
    }

    D3D12_INPUT_ELEMENT_DESC inputs[3] = {};
    inputs[0].SemanticName = "POSITION";
    inputs[0].Format = DXGI_FORMAT_R32G32_FLOAT;
    inputs[0].AlignedByteOffset = 0;
    inputs[0].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    inputs[1].SemanticName = "TEXCOORD";
    inputs[1].Format = DXGI_FORMAT_R32G32_FLOAT;
    inputs[1].AlignedByteOffset = 8;
    inputs[1].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    inputs[2].SemanticName = "COLOR";
    inputs[2].Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    inputs[2].AlignedByteOffset = 16;
    inputs[2].InputSlotClass = D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA;

    D3D12_GRAPHICS_PIPELINE_STATE_DESC pso_desc;
    memset(&pso_desc, 0, sizeof(pso_desc));
    pso_desc.pRootSignature = g_state.root_sig;
    pso_desc.VS.pShaderBytecode = g_state.vs_blob->GetBufferPointer();
    pso_desc.VS.BytecodeLength = g_state.vs_blob->GetBufferSize();
    pso_desc.PS.pShaderBytecode = g_state.ps_blob->GetBufferPointer();
    pso_desc.PS.BytecodeLength = g_state.ps_blob->GetBufferSize();

    pso_desc.BlendState.RenderTarget[0].BlendEnable = TRUE;
    pso_desc.BlendState.RenderTarget[0].SrcBlend = D3D12_BLEND_SRC_ALPHA;
    pso_desc.BlendState.RenderTarget[0].DestBlend = D3D12_BLEND_INV_SRC_ALPHA;
    pso_desc.BlendState.RenderTarget[0].BlendOp = D3D12_BLEND_OP_ADD;
    pso_desc.BlendState.RenderTarget[0].SrcBlendAlpha = D3D12_BLEND_ONE;
    pso_desc.BlendState.RenderTarget[0].DestBlendAlpha = D3D12_BLEND_INV_SRC_ALPHA;
    pso_desc.BlendState.RenderTarget[0].BlendOpAlpha = D3D12_BLEND_OP_ADD;
    pso_desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL;

    pso_desc.SampleMask = D3D12_DEFAULT_SAMPLE_MASK;
    pso_desc.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    pso_desc.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    pso_desc.RasterizerState.DepthClipEnable = TRUE;

    pso_desc.InputLayout.pInputElementDescs = inputs;
    pso_desc.InputLayout.NumElements = 3;
    pso_desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    pso_desc.NumRenderTargets = 1;
    pso_desc.RTVFormats[0] = rtv_format;
    pso_desc.SampleDesc.Count = 1;

    if (FAILED(g_state.device->CreateGraphicsPipelineState(
            &pso_desc,
            BACKLOT_IID_ID3D12PipelineState,
            reinterpret_cast<void**>(&g_state.pso)))) {
        return false;
    }
    g_state.rtv_format = rtv_format;
    return true;
}

bool ensure_mesh_graphics_pso_locked(DXGI_FORMAT rtv_format) {
    if (g_state.mesh_pso != nullptr && g_state.mesh_rtv_format == rtv_format) {
        return true;
    }
    if (g_state.mesh_pso != nullptr) {
        wait_for_all_frames_locked();
        safe_release(g_state.mesh_pso);
    }
    if (g_state.mesh_root_sig == nullptr) {
        if (!build_mesh_root_sig_for_device(g_state.device, &g_state.mesh_root_sig)) {
            return false;
        }
    }
    if (!compile_hlsl_shader(
            BACKLOT_CUSTOM_MESH_HLSL,
            "BacklotCustomMesh.hlsl",
            "VSMain",
            "vs_5_0",
            &g_state.mesh_vs_blob) ||
        !compile_hlsl_shader(
            BACKLOT_CUSTOM_MESH_HLSL,
            "BacklotCustomMesh.hlsl",
            "PSMain",
            "ps_5_0",
            &g_state.mesh_ps_blob)) {
        return false;
    }
    if (!build_mesh_graphics_pso_for_device(
            g_state.device,
            g_state.mesh_root_sig,
            g_state.mesh_vs_blob,
            g_state.mesh_ps_blob,
            rtv_format,
            &g_state.mesh_pso)) {
        return false;
    }
    g_state.mesh_rtv_format = rtv_format;
    return true;
}

bool ensure_compute_pipeline_locked(const uint8_t* dxil_bytes, uint32_t dxil_len) {
    if (g_state.compute_pso != nullptr) {
        return true;
    }
    if (g_state.compute_pso_failed || dxil_bytes == nullptr || dxil_len < 32u) {
        return false;
    }
    if (g_state.compute_root_sig == nullptr) {
        if (!build_compute_root_sig_for_device(g_state.device, &g_state.compute_root_sig)) {
            g_state.compute_pso_failed = true;
            return false;
        }
    }
    D3D12_COMPUTE_PIPELINE_STATE_DESC cpso;
    memset(&cpso, 0, sizeof(cpso));
    cpso.pRootSignature = g_state.compute_root_sig;
    cpso.CS.pShaderBytecode = dxil_bytes;
    cpso.CS.BytecodeLength = dxil_len;
    cpso.NodeMask = 0;
    cpso.Flags = D3D12_PIPELINE_STATE_FLAG_NONE;

    if (FAILED(g_state.device->CreateComputePipelineState(
            &cpso,
            BACKLOT_IID_ID3D12PipelineState,
            reinterpret_cast<void**>(&g_state.compute_pso))) ||
        g_state.compute_pso == nullptr) {
        safe_release(g_state.compute_pso);
        safe_release(g_state.compute_root_sig);
        g_state.compute_pso_failed = true;
        return false;
    }
    return true;
}

bool ensure_depth_buffer_locked(uint32_t width, uint32_t height) {
    if (width == 0 || height == 0 || g_state.dsv_heap == nullptr) {
        return false;
    }
    if (g_state.dsv_tex != nullptr && g_state.dsv_w == width && g_state.dsv_h == height) {
        return true;
    }
    wait_for_all_frames_locked();
    release_depth_buffer_locked();

    D3D12_HEAP_PROPERTIES hp;
    memset(&hp, 0, sizeof(hp));
    hp.Type = D3D12_HEAP_TYPE_DEFAULT;

    D3D12_RESOURCE_DESC td;
    memset(&td, 0, sizeof(td));
    td.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    td.Width = width;
    td.Height = height;
    td.DepthOrArraySize = 1;
    td.MipLevels = 1;
    td.Format = DXGI_FORMAT_D32_FLOAT;
    td.SampleDesc.Count = 1;
    td.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
    td.Flags = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;

    D3D12_CLEAR_VALUE clear_val;
    memset(&clear_val, 0, sizeof(clear_val));
    clear_val.Format = DXGI_FORMAT_D32_FLOAT;
    clear_val.DepthStencil.Depth = 1.0f;
    clear_val.DepthStencil.Stencil = 0;

    if (FAILED(g_state.device->CreateCommittedResource(
            &hp,
            D3D12_HEAP_FLAG_NONE,
            &td,
            D3D12_RESOURCE_STATE_DEPTH_WRITE,
            &clear_val,
            BACKLOT_IID_ID3D12Resource,
            reinterpret_cast<void**>(&g_state.dsv_tex))) ||
        g_state.dsv_tex == nullptr) {
        return false;
    }

    D3D12_DEPTH_STENCIL_VIEW_DESC dsv_desc;
    memset(&dsv_desc, 0, sizeof(dsv_desc));
    dsv_desc.Format = DXGI_FORMAT_D32_FLOAT;
    dsv_desc.ViewDimension = D3D12_DSV_DIMENSION_TEXTURE2D;
    dsv_desc.Flags = D3D12_DSV_FLAG_NONE;
    g_state.device->CreateDepthStencilView(
        g_state.dsv_tex,
        &dsv_desc,
        g_state.dsv_heap->GetCPUDescriptorHandleForHeapStart());

    g_state.dsv_w = width;
    g_state.dsv_h = height;
    return true;
}

D3D12_CPU_DESCRIPTOR_HANDLE srv_cpu_handle(uint32_t index) {
    D3D12_CPU_DESCRIPTOR_HANDLE h = g_state.srv_heap->GetCPUDescriptorHandleForHeapStart();
    h.ptr += static_cast<SIZE_T>(index) * g_state.srv_stride;
    return h;
}

D3D12_GPU_DESCRIPTOR_HANDLE srv_gpu_handle(uint32_t index) {
    D3D12_GPU_DESCRIPTOR_HANDLE h = g_state.srv_heap->GetGPUDescriptorHandleForHeapStart();
    h.ptr += static_cast<SIZE_T>(index) * g_state.srv_stride;
    return h;
}

bool ensure_device_objects_locked(ID3D12Device* dev) {
    if (g_state.device != nullptr && g_state.device != dev) {
        shutdown_locked();
    }
    if (g_state.device != nullptr) {
        return true;
    }
    dev->AddRef();
    g_state.device = dev;

    D3D12_DESCRIPTOR_RANGE range;
    memset(&range, 0, sizeof(range));
    range.RangeType = D3D12_DESCRIPTOR_RANGE_TYPE_SRV;
    range.NumDescriptors = 1;
    range.BaseShaderRegister = 0;

    D3D12_ROOT_PARAMETER param;
    memset(&param, 0, sizeof(param));
    param.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    param.DescriptorTable.NumDescriptorRanges = 1;
    param.DescriptorTable.pDescriptorRanges = &range;
    param.ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;

    D3D12_STATIC_SAMPLER_DESC sampler;
    memset(&sampler, 0, sizeof(sampler));
    sampler.Filter = D3D12_FILTER_MIN_MAG_MIP_LINEAR;
    sampler.AddressU = D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.AddressV = D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.AddressW = D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;

    D3D12_ROOT_SIGNATURE_DESC rs_desc;
    memset(&rs_desc, 0, sizeof(rs_desc));
    rs_desc.NumParameters = 1;
    rs_desc.pParameters = &param;
    rs_desc.NumStaticSamplers = 1;
    rs_desc.pStaticSamplers = &sampler;
    rs_desc.Flags = D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT;

    if (!serialize_and_create_root_sig_for_device(g_state.device, &rs_desc, &g_state.root_sig)) {
        shutdown_locked();
        return false;
    }

    D3D12_DESCRIPTOR_HEAP_DESC rtv_desc;
    memset(&rtv_desc, 0, sizeof(rtv_desc));
    rtv_desc.Type = D3D12_DESCRIPTOR_HEAP_TYPE_RTV;
    rtv_desc.NumDescriptors = MAX_CACHED_BUFFERS;
    if (FAILED(g_state.device->CreateDescriptorHeap(
            &rtv_desc,
            BACKLOT_IID_ID3D12DescriptorHeap,
            reinterpret_cast<void**>(&g_state.rtv_heap)))) {
        shutdown_locked();
        return false;
    }
    g_state.rtv_stride =
        g_state.device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);

    D3D12_DESCRIPTOR_HEAP_DESC srv_desc;
    memset(&srv_desc, 0, sizeof(srv_desc));
    srv_desc.Type = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    srv_desc.NumDescriptors = kTotalSrvHeapDescriptors;
    srv_desc.Flags = D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE;
    if (FAILED(g_state.device->CreateDescriptorHeap(
            &srv_desc,
            BACKLOT_IID_ID3D12DescriptorHeap,
            reinterpret_cast<void**>(&g_state.srv_heap)))) {
        shutdown_locked();
        return false;
    }
    g_state.srv_stride =
        g_state.device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);

    D3D12_DESCRIPTOR_HEAP_DESC dsv_desc;
    memset(&dsv_desc, 0, sizeof(dsv_desc));
    dsv_desc.Type = D3D12_DESCRIPTOR_HEAP_TYPE_DSV;
    dsv_desc.NumDescriptors = 1;
    dsv_desc.Flags = D3D12_DESCRIPTOR_HEAP_FLAG_NONE;
    if (FAILED(g_state.device->CreateDescriptorHeap(
            &dsv_desc,
            BACKLOT_IID_ID3D12DescriptorHeap,
            reinterpret_cast<void**>(&g_state.dsv_heap)))) {
        shutdown_locked();
        return false;
    }

    for (uint32_t i = 0; i < kOverlayFrameCount; ++i) {
        g_state.frames[i].vb = nullptr;
        g_state.frames[i].vb_bytes = 0;
        g_state.frames[i].ib = nullptr;
        g_state.frames[i].ib_bytes = 0;
        g_state.frames[i].fence_value = 0;
        if (FAILED(g_state.device->CreateCommandAllocator(
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                BACKLOT_IID_ID3D12CommandAllocator,
                reinterpret_cast<void**>(&g_state.frames[i].cmd_alloc)))) {
            shutdown_locked();
            return false;
        }

        memset(&g_state.mesh_frames[i], 0, sizeof(CustomMeshFrameSlot));
        if (FAILED(g_state.device->CreateCommandAllocator(
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                BACKLOT_IID_ID3D12CommandAllocator,
                reinterpret_cast<void**>(&g_state.mesh_frames[i].cmd_alloc)))) {
            shutdown_locked();
            return false;
        }
    }
    g_state.frame_cursor = 0;
    g_state.mesh_frame_cursor = 0;
    g_state.next_fence_value = 0;

    if (FAILED(g_state.device->CreateCommandList(
            0,
            D3D12_COMMAND_LIST_TYPE_DIRECT,
            g_state.frames[0].cmd_alloc,
            nullptr,
            BACKLOT_IID_ID3D12GraphicsCommandList,
            reinterpret_cast<void**>(&g_state.cmd_list)))) {
        shutdown_locked();
        return false;
    }
    g_state.cmd_list->Close();

    if (FAILED(g_state.device->CreateCommandList(
            0,
            D3D12_COMMAND_LIST_TYPE_DIRECT,
            g_state.mesh_frames[0].cmd_alloc,
            nullptr,
            BACKLOT_IID_ID3D12GraphicsCommandList,
            reinterpret_cast<void**>(&g_state.mesh_cmd_list)))) {
        shutdown_locked();
        return false;
    }
    g_state.mesh_cmd_list->Close();

    if (FAILED(g_state.device->CreateFence(
            0,
            D3D12_FENCE_FLAG_NONE,
            BACKLOT_IID_ID3D12Fence,
            reinterpret_cast<void**>(&g_state.fence)))) {
        shutdown_locked();
        return false;
    }
    g_state.fence_event = CreateEventA(nullptr, FALSE, FALSE, nullptr);
    if (g_state.fence_event == nullptr) {
        shutdown_locked();
        return false;
    }
    return true;
}

bool validate_swapchain_and_queue(
    void* swap_chain_raw,
    void* command_queue_raw,
    IDXGISwapChain3** out_sc3,
    ID3D12Device** out_dev,
    DXGI_SWAP_CHAIN_DESC* out_desc) {
    if (swap_chain_raw == nullptr || command_queue_raw == nullptr) {
        return false;
    }
    auto* sc = reinterpret_cast<IDXGISwapChain*>(swap_chain_raw);
    IDXGISwapChain3* sc3 = nullptr;
    if (FAILED(sc->QueryInterface(BACKLOT_IID_IDXGISwapChain3, reinterpret_cast<void**>(&sc3))) ||
        sc3 == nullptr) {
        return false;
    }

    ID3D12Device* sc_dev = nullptr;
    if (FAILED(sc3->GetDevice(BACKLOT_IID_ID3D12Device, reinterpret_cast<void**>(&sc_dev))) ||
        sc_dev == nullptr) {
        sc3->Release();
        return false;
    }

    auto* queue = reinterpret_cast<ID3D12CommandQueue*>(command_queue_raw);
    ID3D12Device* q_dev = nullptr;
    if (FAILED(queue->GetDevice(BACKLOT_IID_ID3D12Device, reinterpret_cast<void**>(&q_dev))) ||
        q_dev != sc_dev) {
        safe_release(q_dev);
        sc_dev->Release();
        sc3->Release();
        return false;
    }
    q_dev->Release();

    memset(out_desc, 0, sizeof(*out_desc));
    if (FAILED(sc3->GetDesc(out_desc)) || out_desc->BufferCount == 0) {
        sc_dev->Release();
        sc3->Release();
        return false;
    }
    *out_sc3 = sc3;
    *out_dev = sc_dev;
    return true;
}

bool ensure_font_texture_locked(
    const uint8_t* rgba,
    uint32_t atlas_w,
    uint32_t atlas_h,
    ID3D12GraphicsCommandList* cmd_list) {
    if (g_state.font_uploaded) {
        return true;
    }
    if (rgba == nullptr || atlas_w == 0 || atlas_h == 0) {
        return false;
    }

    D3D12_HEAP_PROPERTIES def_hp;
    memset(&def_hp, 0, sizeof(def_hp));
    def_hp.Type = D3D12_HEAP_TYPE_DEFAULT;

    D3D12_RESOURCE_DESC tex_desc;
    memset(&tex_desc, 0, sizeof(tex_desc));
    tex_desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    tex_desc.Width = atlas_w;
    tex_desc.Height = atlas_h;
    tex_desc.DepthOrArraySize = 1;
    tex_desc.MipLevels = 1;
    tex_desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    tex_desc.SampleDesc.Count = 1;
    tex_desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;

    if (FAILED(g_state.device->CreateCommittedResource(
            &def_hp,
            D3D12_HEAP_FLAG_NONE,
            &tex_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            nullptr,
            BACKLOT_IID_ID3D12Resource,
            reinterpret_cast<void**>(&g_state.font_tex)))) {
        return false;
    }

    uint32_t row_pitch = ((atlas_w * 4) + D3D12_TEXTURE_DATA_PITCH_ALIGNMENT - 1) &
                         ~(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT - 1);
    uint32_t upload_bytes = row_pitch * atlas_h;
    g_state.font_upload = create_upload_buffer_locked(upload_bytes);
    if (g_state.font_upload == nullptr) {
        safe_release(g_state.font_tex);
        return false;
    }

    void* mapped = nullptr;
    D3D12_RANGE read_range = {0, 0};
    if (FAILED(g_state.font_upload->Map(0, &read_range, &mapped)) || mapped == nullptr) {
        safe_release(g_state.font_upload);
        safe_release(g_state.font_tex);
        return false;
    }
    uint8_t* dst_ptr = reinterpret_cast<uint8_t*>(mapped);
    for (uint32_t y = 0; y < atlas_h; ++y) {
        memcpy(dst_ptr + y * row_pitch, rgba + y * atlas_w * 4, atlas_w * 4);
    }
    g_state.font_upload->Unmap(0, nullptr);

    D3D12_TEXTURE_COPY_LOCATION dst_loc;
    memset(&dst_loc, 0, sizeof(dst_loc));
    dst_loc.pResource = g_state.font_tex;
    dst_loc.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
    dst_loc.SubresourceIndex = 0;

    D3D12_TEXTURE_COPY_LOCATION src_loc;
    memset(&src_loc, 0, sizeof(src_loc));
    src_loc.pResource = g_state.font_upload;
    src_loc.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
    src_loc.PlacedFootprint.Footprint.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    src_loc.PlacedFootprint.Footprint.Width = atlas_w;
    src_loc.PlacedFootprint.Footprint.Height = atlas_h;
    src_loc.PlacedFootprint.Footprint.Depth = 1;
    src_loc.PlacedFootprint.Footprint.RowPitch = row_pitch;

    cmd_list->CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, nullptr);

    D3D12_RESOURCE_BARRIER barrier;
    memset(&barrier, 0, sizeof(barrier));
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    barrier.Transition.pResource = g_state.font_tex;
    barrier.Transition.StateBefore = D3D12_RESOURCE_STATE_COPY_DEST;
    barrier.Transition.StateAfter = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
    barrier.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    cmd_list->ResourceBarrier(1, &barrier);

    D3D12_SHADER_RESOURCE_VIEW_DESC srv;
    memset(&srv, 0, sizeof(srv));
    srv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    srv.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
    srv.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    srv.Texture2D.MipLevels = 1;
    g_state.device->CreateShaderResourceView(
        g_state.font_tex,
        &srv,
        g_state.srv_heap->GetCPUDescriptorHandleForHeapStart());

    g_state.font_uploaded = true;
    return true;
}

bool ensure_back_buffers_locked(IDXGISwapChain3* sc3, uint32_t buf_count) {
    uint32_t clamped = buf_count > MAX_CACHED_BUFFERS ? MAX_CACHED_BUFFERS : buf_count;
    if (g_state.buffer_count == clamped && g_state.back_buffers[0] != nullptr) {
        return true;
    }
    wait_for_all_frames_locked();
    release_back_buffers_locked();
    D3D12_CPU_DESCRIPTOR_HANDLE rtv = g_state.rtv_heap->GetCPUDescriptorHandleForHeapStart();
    for (uint32_t i = 0; i < clamped; ++i) {
        if (FAILED(sc3->GetBuffer(
                i,
                BACKLOT_IID_ID3D12Resource,
                reinterpret_cast<void**>(&g_state.back_buffers[i])))) {
            release_back_buffers_locked();
            return false;
        }
        g_state.device->CreateRenderTargetView(g_state.back_buffers[i], nullptr, rtv);
        rtv.ptr += g_state.rtv_stride;
    }
    g_state.buffer_count = clamped;
    return clamped > 0;
}

#include "inspect_dx12.inl"

void clear_inspection_slot(UINT i) {
    inspection_slots[i].clear();
}

} // namespace

extern "C" int backlot_dx12_is_direct_queue(void* command_queue) {
    if (command_queue == nullptr) {
        return 0;
    }
    auto* queue = reinterpret_cast<ID3D12CommandQueue*>(command_queue);
    D3D12_COMMAND_QUEUE_DESC desc = queue->GetDesc();
    return desc.Type == D3D12_COMMAND_LIST_TYPE_DIRECT ? 1 : 0;
}

extern "C" int backlot_dx12_queue_matches_swapchain(
    void* swap_chain_raw,
    void* command_queue_raw) {
    if (swap_chain_raw == nullptr || command_queue_raw == nullptr) {
        return 0;
    }
    auto* queue = reinterpret_cast<ID3D12CommandQueue*>(command_queue_raw);
    if (queue->GetDesc().Type != D3D12_COMMAND_LIST_TYPE_DIRECT) {
        return 0;
    }
    IDXGISwapChain3* sc3 = nullptr;
    ID3D12Device* sc_dev = nullptr;
    DXGI_SWAP_CHAIN_DESC sc_desc;
    if (!validate_swapchain_and_queue(
            swap_chain_raw, command_queue_raw, &sc3, &sc_dev, &sc_desc)) {
        return 0;
    }
    sc_dev->Release();
    sc3->Release();
    return 1;
}

extern "C" void backlot_dx12_on_resize_buffers(void) {
    AcquireSRWLockExclusive(&g_lock);
    // Drain all in-flight overlay, custom-mesh & capture frames BEFORE releasing RTV/DSV buffers.
    wait_for_all_frames_locked();
    safe_release(g_state.capture_readback);
    g_state.capture_readback_bytes = 0;
    release_depth_buffer_locked();
    release_back_buffers_locked();
    ReleaseSRWLockExclusive(&g_lock);
}

extern "C" void backlot_dx12_shutdown(void) {
    AcquireSRWLockExclusive(&g_lock);
    shutdown_locked();
    ReleaseSRWLockExclusive(&g_lock);
}

extern "C" int backlot_dx12_render_custom_meshes(
    void* swap_chain_raw,
    void* command_queue_raw,
    void* orig_exec_fn_raw,
    const float* view_proj_16,
    const float* cam_pos_3,
    const void* vertices,
    uint32_t vertex_count,
    const uint32_t* indices,
    uint32_t index_count,
    const CustomMeshActorDrawC* actors,
    uint32_t actor_count,
    const void* deform_fields,
    uint32_t deform_field_count,
    const uint32_t* actor_prim_ranges,
    const uint8_t* tier2_dxil_bytes,
    uint32_t tier2_dxil_len,
    uint32_t viewport_w,
    uint32_t viewport_h,
    uint32_t* out_gpu_compute_active) {
    if (out_gpu_compute_active != nullptr) {
        *out_gpu_compute_active = 0;
    }
    if (swap_chain_raw == nullptr || command_queue_raw == nullptr || orig_exec_fn_raw == nullptr ||
        view_proj_16 == nullptr || cam_pos_3 == nullptr || vertices == nullptr ||
        indices == nullptr || actors == nullptr || vertex_count == 0 || index_count == 0 ||
        actor_count == 0) {
        return 0;
    }

    uint32_t capped_actors = actor_count > kMaxCustomMeshActors ? kMaxCustomMeshActors : actor_count;
    bool any_drawable_actor = false;
    for (uint32_t a = 0; a < capped_actors; ++a) {
        const CustomMeshActorDrawC& act = actors[a];
        if (act.vertex_count > 0 && act.index_count > 0 &&
            act.vertex_offset <= vertex_count &&
            act.vertex_count <= (vertex_count - act.vertex_offset) &&
            act.index_offset <= index_count &&
            act.index_count <= (index_count - act.index_offset)) {
            any_drawable_actor = true;
            break;
        }
    }
    if (!any_drawable_actor) {
        return 0;
    }

    IDXGISwapChain3* sc3 = nullptr;
    ID3D12Device* sc_dev = nullptr;
    DXGI_SWAP_CHAIN_DESC sc_desc;
    if (!validate_swapchain_and_queue(
            swap_chain_raw, command_queue_raw, &sc3, &sc_dev, &sc_desc)) {
        return 0;
    }
    auto* queue = reinterpret_cast<ID3D12CommandQueue*>(command_queue_raw);

    AcquireSRWLockExclusive(&g_lock);
    int result = 0;
    uint32_t compute_used = 0;

    if (ensure_device_objects_locked(sc_dev) &&
        ensure_mesh_graphics_pso_locked(sc_desc.BufferDesc.Format) &&
        ensure_back_buffers_locked(sc3, sc_desc.BufferCount)) {
        uint32_t slot_idx = g_state.mesh_frame_cursor % kOverlayFrameCount;
        CustomMeshFrameSlot& slot = g_state.mesh_frames[slot_idx];

        // Non-blocking in Present: skip debug cutaway draw if all ring slots remain GPU-busy.
        if (is_fence_slot_ready_locked(slot.fence_value)) {
            uint32_t vb_req = vertex_count * static_cast<uint32_t>(sizeof(DeformVertexPodC));
        uint32_t ib_req = index_count * static_cast<uint32_t>(sizeof(uint32_t));
        bool have_fields = (deform_fields != nullptr && deform_field_count > 0);
        uint32_t fields_req =
            have_fields ? deform_field_count * static_cast<uint32_t>(sizeof(DeformFieldPodC)) : 0u;

        bool buffers_ok =
            ensure_upload_buffer_locked(slot.src_vb_upload, slot.src_vb_upload_bytes, vb_req) &&
            ensure_default_buffer_locked(
                slot.src_vb_default,
                slot.src_vb_default_bytes,
                slot.src_vb_state,
                vb_req,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST) &&
            ensure_upload_buffer_locked(slot.ib_upload, slot.ib_upload_bytes, ib_req) &&
            (!have_fields ||
             ensure_upload_buffer_locked(slot.fields_upload, slot.fields_upload_bytes, fields_req));

        bool pso_ready = ensure_compute_pipeline_locked(tier2_dxil_bytes, tier2_dxil_len);
        bool compute_ready = false;
        if (buffers_ok && have_fields && pso_ready) {
            if (ensure_default_buffer_locked(
                    slot.dst_vb_default,
                    slot.dst_vb_default_bytes,
                    slot.dst_vb_state,
                    vb_req,
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS)) {
                compute_ready = true;
            }
        }

        if (buffers_ok && slot.cmd_alloc != nullptr) {
            D3D12_RANGE empty_range = {0, 0};
            void* vb_map = nullptr;
            void* ib_map = nullptr;
            void* fields_map = nullptr;
            bool mapped = false;

            if (SUCCEEDED(slot.src_vb_upload->Map(0, &empty_range, &vb_map)) && vb_map != nullptr) {
                if (SUCCEEDED(slot.ib_upload->Map(0, &empty_range, &ib_map)) && ib_map != nullptr) {
                    bool fields_ok = true;
                    if (have_fields && compute_ready) {
                        fields_ok =
                            SUCCEEDED(slot.fields_upload->Map(0, &empty_range, &fields_map)) &&
                            fields_map != nullptr;
                    }
                    if (fields_ok) {
                        memcpy(vb_map, vertices, vb_req);
                        memcpy(ib_map, indices, ib_req);
                        if (fields_map != nullptr) {
                            memcpy(fields_map, deform_fields, fields_req);
                            slot.fields_upload->Unmap(0, nullptr);
                        }
                        mapped = true;
                    }
                    slot.ib_upload->Unmap(0, nullptr);
                }
                slot.src_vb_upload->Unmap(0, nullptr);
            }

            uint32_t bb_idx = sc3->GetCurrentBackBufferIndex();
            if (mapped && bb_idx < g_state.buffer_count && g_state.back_buffers[bb_idx] != nullptr) {
                ID3D12Resource* target = g_state.back_buffers[bb_idx];
                D3D12_RESOURCE_DESC bb_desc = target->GetDesc();
                uint32_t target_w = static_cast<uint32_t>(bb_desc.Width);
                uint32_t target_h = bb_desc.Height;

                if (bb_desc.SampleDesc.Count == 1 &&
                    ensure_depth_buffer_locked(target_w, target_h) &&
                    SUCCEEDED(slot.cmd_alloc->Reset()) &&
                    SUCCEEDED(g_state.mesh_cmd_list->Reset(slot.cmd_alloc, nullptr))) {
                    // Copy uploaded vertices into DEFAULT src_vb_default and transition to SRV | VB.
                    transition_resource_locked(
                        g_state.mesh_cmd_list,
                        slot.src_vb_default,
                        slot.src_vb_state,
                        D3D12_RESOURCE_STATE_COPY_DEST);
                    slot.src_vb_state = D3D12_RESOURCE_STATE_COPY_DEST;

                    g_state.mesh_cmd_list->CopyBufferRegion(
                        slot.src_vb_default, 0, slot.src_vb_upload, 0, vb_req);

                    D3D12_RESOURCE_STATES vb_read_state =
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE |
                        D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER;
                    transition_resource_locked(
                        g_state.mesh_cmd_list,
                        slot.src_vb_default,
                        slot.src_vb_state,
                        vb_read_state);
                    slot.src_vb_state = vb_read_state;

                    ID3D12Resource* active_vb = slot.src_vb_default;

                    if (compute_ready) {
                        transition_resource_locked(
                            g_state.mesh_cmd_list,
                            slot.dst_vb_default,
                            slot.dst_vb_state,
                            D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                        slot.dst_vb_state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

                        uint32_t frame_srv_base =
                            1u + slot_idx * kMeshSrvDescriptorsPerFrame;

                        D3D12_SHADER_RESOURCE_VIEW_DESC fields_srv;
                        memset(&fields_srv, 0, sizeof(fields_srv));
                        fields_srv.Format = DXGI_FORMAT_UNKNOWN;
                        fields_srv.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
                        fields_srv.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
                        fields_srv.Buffer.FirstElement = 0;
                        fields_srv.Buffer.NumElements = deform_field_count;
                        fields_srv.Buffer.StructureByteStride =
                            static_cast<UINT>(sizeof(DeformFieldPodC));
                        fields_srv.Buffer.Flags = D3D12_BUFFER_SRV_FLAG_NONE;
                        g_state.device->CreateShaderResourceView(
                            slot.fields_upload, &fields_srv, srv_cpu_handle(frame_srv_base));

                        ID3D12DescriptorHeap* heaps[1] = {g_state.srv_heap};
                        g_state.mesh_cmd_list->SetDescriptorHeaps(1, heaps);
                        g_state.mesh_cmd_list->SetComputeRootSignature(g_state.compute_root_sig);
                        g_state.mesh_cmd_list->SetPipelineState(g_state.compute_pso);
                        g_state.mesh_cmd_list->SetComputeRootDescriptorTable(
                            1, srv_gpu_handle(frame_srv_base));

                        for (uint32_t a = 0; a < capped_actors; ++a) {
                            const CustomMeshActorDrawC& act = actors[a];
                            if (act.vertex_count == 0 || act.index_count == 0 ||
                                act.vertex_offset > vertex_count ||
                                act.vertex_count > (vertex_count - act.vertex_offset) ||
                                act.index_offset > index_count ||
                                act.index_count > (index_count - act.index_offset)) {
                                continue;
                            }

                            uint32_t t1_idx = frame_srv_base + 1u + a * 2u;
                            uint32_t u0_idx = t1_idx + 1u;

                            D3D12_SHADER_RESOURCE_VIEW_DESC src_srv;
                            memset(&src_srv, 0, sizeof(src_srv));
                            src_srv.Format = DXGI_FORMAT_UNKNOWN;
                            src_srv.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
                            src_srv.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
                            src_srv.Buffer.FirstElement = act.vertex_offset;
                            src_srv.Buffer.NumElements = act.vertex_count;
                            src_srv.Buffer.StructureByteStride =
                                static_cast<UINT>(sizeof(DeformVertexPodC));
                            src_srv.Buffer.Flags = D3D12_BUFFER_SRV_FLAG_NONE;
                            g_state.device->CreateShaderResourceView(
                                slot.src_vb_default, &src_srv, srv_cpu_handle(t1_idx));

                            D3D12_UNORDERED_ACCESS_VIEW_DESC dst_uav;
                            memset(&dst_uav, 0, sizeof(dst_uav));
                            dst_uav.Format = DXGI_FORMAT_UNKNOWN;
                            dst_uav.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
                            dst_uav.Buffer.FirstElement = act.vertex_offset;
                            dst_uav.Buffer.NumElements = act.vertex_count;
                            dst_uav.Buffer.StructureByteStride =
                                static_cast<UINT>(sizeof(DeformVertexPodC));
                            dst_uav.Buffer.CounterOffsetInBytes = 0;
                            dst_uav.Buffer.Flags = D3D12_BUFFER_UAV_FLAG_NONE;
                            g_state.device->CreateUnorderedAccessView(
                                slot.dst_vb_default, nullptr, &dst_uav, srv_cpu_handle(u0_idx));

                            uint32_t prim_off = 0;
                            uint32_t prim_cnt = deform_field_count;
                            if (actor_prim_ranges != nullptr) {
                                prim_off = actor_prim_ranges[a * 2u + 0u];
                                prim_cnt = actor_prim_ranges[a * 2u + 1u];
                            }
                            if (prim_off > deform_field_count) {
                                prim_off = deform_field_count;
                            }
                            if (prim_cnt > (deform_field_count - prim_off)) {
                                prim_cnt = deform_field_count - prim_off;
                            }
                            if (prim_cnt > kMaxPrimitivesPerActor) {
                                prim_cnt = kMaxPrimitivesPerActor;
                            }

                            DeformDispatchParamsC params;
                            params.actor_slot = act.actor_slot;
                            params.primitive_offset = prim_off;
                            params.primitive_count = prim_cnt;
                            params.vertex_count = act.vertex_count;
                            params.region_mask_filter = 0u;
                            params.max_displacement_m = 0.065f;
                            params.normal_eps_m = 0.002f;
                            params.flags = 0u;

                            g_state.mesh_cmd_list->SetComputeRoot32BitConstants(0, 8, &params, 0);
                            g_state.mesh_cmd_list->SetComputeRootDescriptorTable(
                                2, srv_gpu_handle(t1_idx));
                            g_state.mesh_cmd_list->SetComputeRootDescriptorTable(
                                3, srv_gpu_handle(u0_idx));

                            uint32_t groups_x = (act.vertex_count - 1u) / 64u + 1u;
                            g_state.mesh_cmd_list->Dispatch(groups_x, 1u, 1u);
                        }

                        D3D12_RESOURCE_BARRIER uav_barrier;
                        memset(&uav_barrier, 0, sizeof(uav_barrier));
                        uav_barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
                        uav_barrier.UAV.pResource = slot.dst_vb_default;
                        g_state.mesh_cmd_list->ResourceBarrier(1, &uav_barrier);

                        transition_resource_locked(
                            g_state.mesh_cmd_list,
                            slot.dst_vb_default,
                            slot.dst_vb_state,
                            vb_read_state);
                        slot.dst_vb_state = vb_read_state;

                        active_vb = slot.dst_vb_default;
                        compute_used = 1;
                    }

                    // 3D Lit Mesh Pass (with D32_FLOAT depth buffer, before 2D HUD overlay & readback).
                    transition_resource_locked(
                        g_state.mesh_cmd_list,
                        target,
                        D3D12_RESOURCE_STATE_PRESENT,
                        D3D12_RESOURCE_STATE_RENDER_TARGET);

                    D3D12_CPU_DESCRIPTOR_HANDLE rtv =
                        g_state.rtv_heap->GetCPUDescriptorHandleForHeapStart();
                    rtv.ptr += static_cast<SIZE_T>(bb_idx) * g_state.rtv_stride;
                    D3D12_CPU_DESCRIPTOR_HANDLE dsv =
                        g_state.dsv_heap->GetCPUDescriptorHandleForHeapStart();

                    g_state.mesh_cmd_list->ClearDepthStencilView(
                        dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0f, 0, 0, nullptr);
                    g_state.mesh_cmd_list->OMSetRenderTargets(1, &rtv, FALSE, &dsv);

                    uint32_t vp_w =
                        (viewport_w > 0 && viewport_w <= target_w) ? viewport_w : target_w;
                    uint32_t vp_h =
                        (viewport_h > 0 && viewport_h <= target_h) ? viewport_h : target_h;
                    D3D12_VIEWPORT vp = {
                        0.0f,
                        0.0f,
                        static_cast<float>(vp_w),
                        static_cast<float>(vp_h),
                        0.0f,
                        1.0f,
                    };
                    D3D12_RECT scissor = {
                        0,
                        0,
                        static_cast<LONG>(vp_w),
                        static_cast<LONG>(vp_h),
                    };
                    g_state.mesh_cmd_list->RSSetViewports(1, &vp);
                    g_state.mesh_cmd_list->RSSetScissorRects(1, &scissor);

                    g_state.mesh_cmd_list->SetGraphicsRootSignature(g_state.mesh_root_sig);
                    g_state.mesh_cmd_list->SetPipelineState(g_state.mesh_pso);
                    g_state.mesh_cmd_list->IASetPrimitiveTopology(
                        D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);

                    D3D12_VERTEX_BUFFER_VIEW vbv = {
                        active_vb->GetGPUVirtualAddress(),
                        vb_req,
                        static_cast<uint32_t>(sizeof(DeformVertexPodC)),
                    };
                    D3D12_INDEX_BUFFER_VIEW ibv = {
                        slot.ib_upload->GetGPUVirtualAddress(),
                        ib_req,
                        DXGI_FORMAT_R32_UINT,
                    };
                    g_state.mesh_cmd_list->IASetVertexBuffers(0, 1, &vbv);
                    g_state.mesh_cmd_list->IASetIndexBuffer(&ibv);

                    for (uint32_t a = 0; a < capped_actors; ++a) {
                        const CustomMeshActorDrawC& act = actors[a];
                        if (act.vertex_count == 0 || act.index_count == 0 ||
                            act.vertex_offset > vertex_count ||
                            act.vertex_count > (vertex_count - act.vertex_offset) ||
                            act.index_offset > index_count ||
                            act.index_count > (index_count - act.index_offset)) {
                            continue;
                        }

                        MeshDrawConstantsC cb;
                        memcpy(cb.view_proj, view_proj_16, sizeof(cb.view_proj));
                        cb.cam_pos[0] = cam_pos_3[0];
                        cb.cam_pos[1] = cam_pos_3[1];
                        cb.cam_pos[2] = cam_pos_3[2];
                        cb.cam_pos[3] =
                            ((act.flags & kCustomMeshFlagCutawayActive) != 0u) ? 1.0f : 0.0f;
                        memcpy(cb.cutaway_plane, act.cutaway_plane, sizeof(cb.cutaway_plane));

                        g_state.mesh_cmd_list->SetGraphicsRoot32BitConstants(0, 24, &cb, 0);
                        g_state.mesh_cmd_list->DrawIndexedInstanced(
                            act.index_count,
                            1,
                            act.index_offset,
                            static_cast<INT>(act.vertex_offset),
                            0);
                    }

                    transition_resource_locked(
                        g_state.mesh_cmd_list,
                        target,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        D3D12_RESOURCE_STATE_PRESENT);

                    if (SUCCEEDED(g_state.mesh_cmd_list->Close())) {
                        ID3D12CommandList* lists[1] = {g_state.mesh_cmd_list};
                        auto exec_fn = reinterpret_cast<FnExecuteCommandLists>(orig_exec_fn_raw);
                        exec_fn(queue, 1, lists);
                        g_state.next_fence_value += 1;
                        uint64_t sig_val = g_state.next_fence_value;
                        if (SUCCEEDED(queue->Signal(g_state.fence, sig_val))) {
                            slot.fence_value = sig_val;
                        } else {
                            slot.fence_value = 0;
                        }
                        g_state.mesh_frame_cursor = (slot_idx + 1) % kOverlayFrameCount;
                        if (compute_used == 0 && !have_fields && pso_ready) {
                            compute_used = 1;
                        }
                        result = 1;
                    }
                }
            }
        }
        }
    }

    if (out_gpu_compute_active != nullptr) {
        *out_gpu_compute_active = compute_used;
    }
    ReleaseSRWLockExclusive(&g_lock);
    sc_dev->Release();
    sc3->Release();
    return result;
}

extern "C" int backlot_dx12_selftest_pipelines(
    const uint8_t* tier2_dxil_bytes,
    uint32_t tier2_dxil_len,
    uint32_t* out_compute_ok,
    uint32_t* out_graphics_ok) {
    if (out_compute_ok != nullptr) *out_compute_ok = 0;
    if (out_graphics_ok != nullptr) *out_graphics_ok = 0;

    HMODULE d3d12_mod = GetModuleHandleA("d3d12.dll");
    if (d3d12_mod == nullptr) {
        d3d12_mod = LoadLibraryA("d3d12.dll");
    }
    if (d3d12_mod == nullptr) {
        return 0;
    }
    auto fn_create_dev = reinterpret_cast<FnD3D12CreateDevice>(
        GetProcAddress(d3d12_mod, "D3D12CreateDevice"));
    if (fn_create_dev == nullptr) {
        return 0;
    }

    ID3D12Device* dev = nullptr;
    if (FAILED(fn_create_dev(
            nullptr,
            D3D_FEATURE_LEVEL_11_0,
            BACKLOT_IID_ID3D12Device,
            reinterpret_cast<void**>(&dev))) ||
        dev == nullptr) {
        return 0;
    }

    uint32_t compute_ok = 0;
    if (tier2_dxil_bytes != nullptr && tier2_dxil_len >= 32u) {
        ID3D12RootSignature* cs_rs = nullptr;
        if (build_compute_root_sig_for_device(dev, &cs_rs)) {
            D3D12_COMPUTE_PIPELINE_STATE_DESC cpso;
            memset(&cpso, 0, sizeof(cpso));
            cpso.pRootSignature = cs_rs;
            cpso.CS.pShaderBytecode = tier2_dxil_bytes;
            cpso.CS.BytecodeLength = tier2_dxil_len;
            ID3D12PipelineState* cs_pso = nullptr;
            if (SUCCEEDED(dev->CreateComputePipelineState(
                    &cpso,
                    BACKLOT_IID_ID3D12PipelineState,
                    reinterpret_cast<void**>(&cs_pso))) &&
                cs_pso != nullptr) {
                compute_ok = 1;
            }
            safe_release(cs_pso);
            safe_release(cs_rs);
        }
    }

    uint32_t graphics_ok = 0;
    ID3D12RootSignature* gfx_rs = nullptr;
    ID3DBlob* vs_blob = nullptr;
    ID3DBlob* ps_blob = nullptr;
    ID3D12PipelineState* gfx_pso = nullptr;
    if (build_mesh_root_sig_for_device(dev, &gfx_rs) &&
        compile_hlsl_shader(
            BACKLOT_CUSTOM_MESH_HLSL,
            "BacklotCustomMesh.hlsl",
            "VSMain",
            "vs_5_0",
            &vs_blob) &&
        compile_hlsl_shader(
            BACKLOT_CUSTOM_MESH_HLSL,
            "BacklotCustomMesh.hlsl",
            "PSMain",
            "ps_5_0",
            &ps_blob) &&
        build_mesh_graphics_pso_for_device(
            dev, gfx_rs, vs_blob, ps_blob, DXGI_FORMAT_R8G8B8A8_UNORM, &gfx_pso)) {
        graphics_ok = 1;
    }
    safe_release(gfx_pso);
    safe_release(ps_blob);
    safe_release(vs_blob);
    safe_release(gfx_rs);
    dev->Release();

    if (out_compute_ok != nullptr) *out_compute_ok = compute_ok;
    if (out_graphics_ok != nullptr) *out_graphics_ok = graphics_ok;
    return 1;
}

extern "C" int backlot_inspect_readback(const InspectView* view, UINT size, uint8_t* out) {
    InspectionTest test = {};
    bool ok = test.run(*view, size, out);
    test.clear();
    return ok ? 1 : 0;
}

extern "C" int backlot_dx12_render_overlay(
    void* swap_chain_raw,
    void* command_queue_raw,
    void* orig_exec_fn_raw,
    const void* vertices,
    uint32_t vertex_count,
    const uint32_t* indices,
    uint32_t index_count,
    const uint8_t* font_atlas_rgba,
    uint32_t atlas_w,
    uint32_t atlas_h,
    uint32_t viewport_w,
    uint32_t viewport_h,
    const InspectView* inspect) {
    if (swap_chain_raw == nullptr || command_queue_raw == nullptr || orig_exec_fn_raw == nullptr ||
        vertices == nullptr || indices == nullptr || vertex_count == 0 || index_count == 0) {
        return 0;
    }

    IDXGISwapChain3* sc3 = nullptr;
    ID3D12Device* sc_dev = nullptr;
    DXGI_SWAP_CHAIN_DESC sc_desc;
    if (!validate_swapchain_and_queue(
            swap_chain_raw, command_queue_raw, &sc3, &sc_dev, &sc_desc)) {
        return 0;
    }
    auto* queue = reinterpret_cast<ID3D12CommandQueue*>(command_queue_raw);

    AcquireSRWLockExclusive(&g_lock);
    int result = 0;

    if (ensure_device_objects_locked(sc_dev) &&
        ensure_pso_locked(sc_desc.BufferDesc.Format) &&
        ensure_back_buffers_locked(sc3, sc_desc.BufferCount)) {
        uint32_t slot_idx = g_state.frame_cursor % kOverlayFrameCount;
        OverlayFrameSlot& slot = g_state.frames[slot_idx];

        // Non-blocking in Present: never stall the game swapchain on overlay WaitForSingleObject.
        bool frame_ready = is_fence_slot_ready_locked(slot.fence_value);

        uint32_t vb_req = vertex_count * static_cast<uint32_t>(sizeof(OverlayGpuVertex));
        uint32_t ib_req = index_count * static_cast<uint32_t>(sizeof(uint32_t));
        if (frame_ready && vb_req > slot.vb_bytes) {
            safe_release(slot.vb);
            uint32_t alloc_vb = vb_req < 65536 ? 65536 : vb_req;
            slot.vb = create_upload_buffer_locked(alloc_vb);
            slot.vb_bytes = slot.vb != nullptr ? alloc_vb : 0;
        }
        if (frame_ready && ib_req > slot.ib_bytes) {
            safe_release(slot.ib);
            uint32_t alloc_ib = ib_req < 65536 ? 65536 : ib_req;
            slot.ib = create_upload_buffer_locked(alloc_ib);
            slot.ib_bytes = slot.ib != nullptr ? alloc_ib : 0;
        }

        if (frame_ready && slot.vb != nullptr && slot.ib != nullptr && slot.cmd_alloc != nullptr) {
            void* vb_map = nullptr;
            void* ib_map = nullptr;
            D3D12_RANGE empty_range = {0, 0};
            bool mapped = false;
            if (SUCCEEDED(slot.vb->Map(0, &empty_range, &vb_map)) && vb_map != nullptr) {
                if (SUCCEEDED(slot.ib->Map(0, &empty_range, &ib_map)) && ib_map != nullptr) {
                    memcpy(vb_map, vertices, vb_req);
                    memcpy(ib_map, indices, ib_req);
                    slot.ib->Unmap(0, nullptr);
                    mapped = true;
                }
                slot.vb->Unmap(0, nullptr);
            }

            if (mapped) {
                uint32_t bb_idx = sc3->GetCurrentBackBufferIndex();
                if (bb_idx < g_state.buffer_count &&
                    SUCCEEDED(slot.cmd_alloc->Reset()) &&
                    SUCCEEDED(g_state.cmd_list->Reset(slot.cmd_alloc, g_state.pso))) {
                    bool atlas_ready = ensure_font_texture_locked(
                        font_atlas_rgba,
                        atlas_w,
                        atlas_h,
                        g_state.cmd_list);

                    if (atlas_ready) {
                        ID3D12Resource* target = g_state.back_buffers[bb_idx];
                        D3D12_RESOURCE_BARRIER to_rt;
                        memset(&to_rt, 0, sizeof(to_rt));
                        to_rt.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
                        to_rt.Transition.pResource = target;
                        to_rt.Transition.StateBefore = D3D12_RESOURCE_STATE_PRESENT;
                        to_rt.Transition.StateAfter = D3D12_RESOURCE_STATE_RENDER_TARGET;
                        to_rt.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
                        g_state.cmd_list->ResourceBarrier(1, &to_rt);

                        D3D12_CPU_DESCRIPTOR_HANDLE rtv =
                            g_state.rtv_heap->GetCPUDescriptorHandleForHeapStart();
                        rtv.ptr += static_cast<SIZE_T>(bb_idx) * g_state.rtv_stride;
                        g_state.cmd_list->OMSetRenderTargets(1, &rtv, FALSE, nullptr);

                        ID3D12DescriptorHeap* heaps[1] = {g_state.srv_heap};
                        g_state.cmd_list->SetDescriptorHeaps(1, heaps);
                        g_state.cmd_list->SetGraphicsRootSignature(g_state.root_sig);
                        g_state.cmd_list->SetGraphicsRootDescriptorTable(
                            0,
                            g_state.srv_heap->GetGPUDescriptorHandleForHeapStart());

                        uint32_t vp_w = viewport_w > 0 ? viewport_w : sc_desc.BufferDesc.Width;
                        uint32_t vp_h = viewport_h > 0 ? viewport_h : sc_desc.BufferDesc.Height;
                        D3D12_VIEWPORT vp = {
                            0.0f,
                            0.0f,
                            static_cast<float>(vp_w),
                            static_cast<float>(vp_h),
                            0.0f,
                            1.0f,
                        };
                        D3D12_RECT scissor = {
                            0,
                            0,
                            static_cast<LONG>(vp_w),
                            static_cast<LONG>(vp_h),
                        };
                        g_state.cmd_list->RSSetViewports(1, &vp);
                        g_state.cmd_list->RSSetScissorRects(1, &scissor);

                        D3D12_VERTEX_BUFFER_VIEW vbv = {
                            slot.vb->GetGPUVirtualAddress(),
                            vb_req,
                            static_cast<uint32_t>(sizeof(OverlayGpuVertex)),
                        };
                        D3D12_INDEX_BUFFER_VIEW ibv = {
                            slot.ib->GetGPUVirtualAddress(),
                            ib_req,
                            DXGI_FORMAT_R32_UINT,
                        };
                        g_state.cmd_list->IASetPrimitiveTopology(
                            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                        g_state.cmd_list->IASetVertexBuffers(0, 1, &vbv);
                        g_state.cmd_list->IASetIndexBuffer(&ibv);
                        g_state.cmd_list->DrawIndexedInstanced(index_count, 1, 0, 0, 0);

                        // Last pass: no world state and no subsequent UI bindings to restore.
                        auto& inspection = inspection_slots[slot_idx];
                        const auto target_desc = target->GetDesc();
                        bool inspected = inspect && inspect->rect[0]+inspect->rect[2] <= target_desc.Width &&
                            inspect->rect[1]+inspect->rect[3] <= target_desc.Height &&
                            inspect_prepare(g_state.device, inspection, *inspect, UINT(target_desc.Width),
                                target_desc.Height, g_state.rtv_format);
                        if (inspected) {
                            inspect_draw(g_state.device, g_state.cmd_list, rtv, inspection, *inspect);
                        } else if (!inspect && inspection.depth) {
                            inspection.clear_mesh();
                            safe_release(inspection.depth);
                        }

                        D3D12_RESOURCE_BARRIER to_present;
                        memset(&to_present, 0, sizeof(to_present));
                        to_present.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
                        to_present.Transition.pResource = target;
                        to_present.Transition.StateBefore = D3D12_RESOURCE_STATE_RENDER_TARGET;
                        to_present.Transition.StateAfter = D3D12_RESOURCE_STATE_PRESENT;
                        to_present.Transition.Subresource =
                            D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
                        g_state.cmd_list->ResourceBarrier(1, &to_present);

                        if (SUCCEEDED(g_state.cmd_list->Close())) {
                            ID3D12CommandList* lists[1] = {g_state.cmd_list};
                            auto exec_fn =
                                reinterpret_cast<FnExecuteCommandLists>(orig_exec_fn_raw);
                            exec_fn(queue, 1, lists);
                            if (inspected) inspection.uploaded = true;
                            g_state.next_fence_value += 1;
                            uint64_t sig_val = g_state.next_fence_value;
                            if (SUCCEEDED(queue->Signal(g_state.fence, sig_val))) {
                                slot.fence_value = sig_val;
                            } else {
                                slot.fence_value = UINT64_MAX; // Never recycle an untracked submission.
                            }
                            g_state.frame_cursor = (slot_idx + 1) % kOverlayFrameCount;
                            result = 1;
                        }
                    } else {
                        g_state.cmd_list->Close();
                    }
                }
            }
        }
    }

    ReleaseSRWLockExclusive(&g_lock);
    sc_dev->Release();
    sc3->Release();
    return result;
}

namespace {

inline float half_bits_to_float(uint16_t h) {
    uint32_t sign = static_cast<uint32_t>(h >> 15) << 31;
    uint32_t exp = (h >> 10) & 0x1Fu;
    uint32_t mant = h & 0x3FFu;
    uint32_t bits = 0;
    if (exp == 0) {
        if (mant == 0) {
            bits = sign;
        } else {
            exp = 1;
            while ((mant & 0x400u) == 0) {
                mant <<= 1;
                exp -= 1;
            }
            mant &= 0x3FFu;
            bits = sign | ((exp + 112u) << 23) | (mant << 13);
        }
    } else if (exp == 31u) {
        bits = sign | 0x7F800000u | (mant << 13);
    } else {
        bits = sign | ((exp + 112u) << 23) | (mant << 13);
    }
    float out = 0.0f;
    memcpy(&out, &bits, sizeof(out));
    return out;
}

inline uint8_t linear_hdr_to_u8(float v) {
    if (!(v > 0.0f)) {
        return 0;
    }
    // Simple Reinhard roll-off + gamma 2.2 approx for scRGB HDR swapchains.
    float mapped = v / (1.0f + v);
    // Approximate pow(mapped, 1/2.2) via sqrt(mapped) blend for fast zero-libm conversion.
    float s = mapped;
    // Newton-Raphson sqrt
    float x = s > 0.0f ? s : 0.0f;
    if (x > 0.0f) {
        float g = x;
        for (int i = 0; i < 6; ++i) {
            g = 0.5f * (g + x / g);
        }
        s = g;
    }
    int iv = static_cast<int>(s * 255.0f + 0.5f);
    if (iv < 0) return 0;
    if (iv > 255) return 255;
    return static_cast<uint8_t>(iv);
}

inline bool read_pixel_rgb24(
    const uint8_t* row_ptr,
    uint32_t x,
    DXGI_FORMAT fmt,
    uint8_t& out_r,
    uint8_t& out_g,
    uint8_t& out_b) {
    switch (fmt) {
        case DXGI_FORMAT_R8G8B8A8_UNORM:
        case DXGI_FORMAT_R8G8B8A8_UNORM_SRGB:
        case DXGI_FORMAT_R8G8B8A8_TYPELESS: {
            const uint8_t* p = row_ptr + static_cast<size_t>(x) * 4u;
            out_r = p[0];
            out_g = p[1];
            out_b = p[2];
            return true;
        }
        case DXGI_FORMAT_B8G8R8A8_UNORM:
        case DXGI_FORMAT_B8G8R8A8_UNORM_SRGB:
        case DXGI_FORMAT_B8G8R8A8_TYPELESS:
        case DXGI_FORMAT_B8G8R8X8_UNORM:
        case DXGI_FORMAT_B8G8R8X8_UNORM_SRGB:
        case DXGI_FORMAT_B8G8R8X8_TYPELESS: {
            const uint8_t* p = row_ptr + static_cast<size_t>(x) * 4u;
            out_r = p[2];
            out_g = p[1];
            out_b = p[0];
            return true;
        }
        case DXGI_FORMAT_R10G10B10A2_UNORM:
        case DXGI_FORMAT_R10G10B10A2_TYPELESS: {
            uint32_t packed = 0;
            memcpy(&packed, row_ptr + static_cast<size_t>(x) * 4u, 4);
            out_r = static_cast<uint8_t>((packed & 0x3FFu) >> 2);
            out_g = static_cast<uint8_t>(((packed >> 10) & 0x3FFu) >> 2);
            out_b = static_cast<uint8_t>(((packed >> 20) & 0x3FFu) >> 2);
            return true;
        }
        case DXGI_FORMAT_R16G16B16A16_FLOAT:
        case DXGI_FORMAT_R16G16B16A16_TYPELESS: {
            uint16_t h[4] = {};
            memcpy(h, row_ptr + static_cast<size_t>(x) * 8u, 8);
            out_r = linear_hdr_to_u8(half_bits_to_float(h[0]));
            out_g = linear_hdr_to_u8(half_bits_to_float(h[1]));
            out_b = linear_hdr_to_u8(half_bits_to_float(h[2]));
            return true;
        }
        default:
            return false;
    }
}

bool is_supported_capture_format(DXGI_FORMAT fmt) {
    uint8_t r = 0, g = 0, b = 0;
    uint8_t dummy[8] = {};
    return read_pixel_rgb24(dummy, 0, fmt, r, g, b);
}

ID3D12Resource* create_readback_buffer_locked(uint64_t bytes) {
    return create_buffer_for_device(
        g_state.device,
        bytes,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_FLAG_NONE,
        D3D12_RESOURCE_STATE_COPY_DEST);
}

bool ensure_capture_objects_locked(uint64_t required_bytes) {
    if (g_state.capture_cmd_alloc == nullptr) {
        if (FAILED(g_state.device->CreateCommandAllocator(
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                BACKLOT_IID_ID3D12CommandAllocator,
                reinterpret_cast<void**>(&g_state.capture_cmd_alloc)))) {
            return false;
        }
    }
    if (g_state.capture_cmd_list == nullptr) {
        if (FAILED(g_state.device->CreateCommandList(
                0,
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                g_state.capture_cmd_alloc,
                nullptr,
                BACKLOT_IID_ID3D12GraphicsCommandList,
                reinterpret_cast<void**>(&g_state.capture_cmd_list)))) {
            return false;
        }
        g_state.capture_cmd_list->Close();
    }
    if (g_state.capture_readback == nullptr || g_state.capture_readback_bytes < required_bytes) {
        wait_for_fence_value_locked(g_state.capture_fence_value);
        safe_release(g_state.capture_readback);
        g_state.capture_readback_bytes = 0;
        g_state.capture_readback = create_readback_buffer_locked(required_bytes);
        if (g_state.capture_readback == nullptr) {
            return false;
        }
        g_state.capture_readback_bytes = required_bytes;
    }
    return true;
}

} // namespace

extern "C" int backlot_dx12_capture_frame(
    void* swap_chain_raw,
    void* command_queue_raw,
    void* orig_exec_fn_raw,
    uint32_t max_width,
    uint8_t* out_rgb_buf,
    uint32_t out_rgb_capacity,
    uint32_t* out_width,
    uint32_t* out_height) {
    if (swap_chain_raw == nullptr || command_queue_raw == nullptr || orig_exec_fn_raw == nullptr ||
        out_rgb_buf == nullptr || out_width == nullptr || out_height == nullptr) {
        return 0;
    }

    IDXGISwapChain3* sc3 = nullptr;
    ID3D12Device* sc_dev = nullptr;
    DXGI_SWAP_CHAIN_DESC sc_desc;
    if (!validate_swapchain_and_queue(
            swap_chain_raw, command_queue_raw, &sc3, &sc_dev, &sc_desc)) {
        return 0;
    }
    auto* queue = reinterpret_cast<ID3D12CommandQueue*>(command_queue_raw);

    AcquireSRWLockExclusive(&g_lock);
    int result = 0;

    if (ensure_device_objects_locked(sc_dev) &&
        ensure_back_buffers_locked(sc3, sc_desc.BufferCount)) {
        uint32_t bb_idx = sc3->GetCurrentBackBufferIndex();
        if (bb_idx < g_state.buffer_count && g_state.back_buffers[bb_idx] != nullptr) {
            ID3D12Resource* target = g_state.back_buffers[bb_idx];
            D3D12_RESOURCE_DESC src_desc = target->GetDesc();
            uint32_t src_w = static_cast<uint32_t>(src_desc.Width);
            uint32_t src_h = src_desc.Height;
            if (src_w >= 2 && src_h >= 2 && src_desc.SampleDesc.Count == 1 &&
                is_supported_capture_format(src_desc.Format)) {
                uint32_t cap_w = max_width >= 64 ? max_width : src_w;
                uint32_t dst_w = src_w;
                uint32_t dst_h = src_h;
                if (src_w > cap_w) {
                    dst_w = cap_w;
                    dst_h = static_cast<uint32_t>(
                        (static_cast<uint64_t>(src_h) * static_cast<uint64_t>(dst_w)) /
                        static_cast<uint64_t>(src_w));
                }
                // H.264 requires even dimensions >= 2.
                dst_w = (dst_w >= 2) ? (dst_w & ~1u) : 2u;
                dst_h = (dst_h >= 2) ? (dst_h & ~1u) : 2u;
                uint64_t needed_rgb =
                    static_cast<uint64_t>(dst_w) * static_cast<uint64_t>(dst_h) * 3u;

                if (needed_rgb <= static_cast<uint64_t>(out_rgb_capacity)) {
                    D3D12_PLACED_SUBRESOURCE_FOOTPRINT footprint;
                    memset(&footprint, 0, sizeof(footprint));
                    UINT num_rows = 0;
                    UINT64 row_size_bytes = 0;
                    UINT64 total_bytes = 0;
                    g_state.device->GetCopyableFootprints(
                        &src_desc, 0, 1, 0, &footprint, &num_rows, &row_size_bytes, &total_bytes);

                    if (total_bytes > 0 && ensure_capture_objects_locked(total_bytes)) {
                        wait_for_fence_value_locked(g_state.capture_fence_value);
                        if (SUCCEEDED(g_state.capture_cmd_alloc->Reset()) &&
                            SUCCEEDED(g_state.capture_cmd_list->Reset(
                                g_state.capture_cmd_alloc, nullptr))) {
                            D3D12_RESOURCE_BARRIER to_copy;
                            memset(&to_copy, 0, sizeof(to_copy));
                            to_copy.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
                            to_copy.Transition.pResource = target;
                            to_copy.Transition.StateBefore = D3D12_RESOURCE_STATE_PRESENT;
                            to_copy.Transition.StateAfter = D3D12_RESOURCE_STATE_COPY_SOURCE;
                            to_copy.Transition.Subresource =
                                D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
                            g_state.capture_cmd_list->ResourceBarrier(1, &to_copy);

                            D3D12_TEXTURE_COPY_LOCATION dst_loc;
                            memset(&dst_loc, 0, sizeof(dst_loc));
                            dst_loc.pResource = g_state.capture_readback;
                            dst_loc.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
                            dst_loc.PlacedFootprint = footprint;

                            D3D12_TEXTURE_COPY_LOCATION src_loc;
                            memset(&src_loc, 0, sizeof(src_loc));
                            src_loc.pResource = target;
                            src_loc.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
                            src_loc.SubresourceIndex = 0;

                            g_state.capture_cmd_list->CopyTextureRegion(
                                &dst_loc, 0, 0, 0, &src_loc, nullptr);

                            D3D12_RESOURCE_BARRIER to_present;
                            memset(&to_present, 0, sizeof(to_present));
                            to_present.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
                            to_present.Transition.pResource = target;
                            to_present.Transition.StateBefore = D3D12_RESOURCE_STATE_COPY_SOURCE;
                            to_present.Transition.StateAfter = D3D12_RESOURCE_STATE_PRESENT;
                            to_present.Transition.Subresource =
                                D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
                            g_state.capture_cmd_list->ResourceBarrier(1, &to_present);

                            if (SUCCEEDED(g_state.capture_cmd_list->Close())) {
                                ID3D12CommandList* lists[1] = {g_state.capture_cmd_list};
                                auto exec_fn =
                                    reinterpret_cast<FnExecuteCommandLists>(orig_exec_fn_raw);
                                exec_fn(queue, 1, lists);

                                g_state.next_fence_value += 1;
                                uint64_t sig_val = g_state.next_fence_value;
                                if (SUCCEEDED(queue->Signal(g_state.fence, sig_val))) {
                                    g_state.capture_fence_value = sig_val;
                                    wait_for_fence_value_locked(sig_val);

                                    if (g_state.fence->GetCompletedValue() >= sig_val &&
                                        g_state.fence->GetCompletedValue() != UINT64_MAX) {
                                        void* mapped = nullptr;
                                        D3D12_RANGE read_range = {
                                            0, static_cast<SIZE_T>(total_bytes)};
                                        if (SUCCEEDED(g_state.capture_readback->Map(
                                                0, &read_range, &mapped)) &&
                                            mapped != nullptr) {
                                            const uint8_t* src_base =
                                                reinterpret_cast<const uint8_t*>(mapped) +
                                                footprint.Offset;
                                            const size_t pitch =
                                                static_cast<size_t>(footprint.Footprint.RowPitch);
                                            const DXGI_FORMAT fmt = src_desc.Format;
                                            const bool box2x2 =
                                                (src_w >= dst_w * 2u) && (src_h >= dst_h * 2u);

                                            for (uint32_t dy = 0; dy < dst_h; ++dy) {
                                                uint32_t sy0 = static_cast<uint32_t>(
                                                    (static_cast<uint64_t>(dy) * src_h) / dst_h);
                                                if (sy0 >= src_h) sy0 = src_h - 1;
                                                const uint8_t* row0 = src_base + sy0 * pitch;
                                                const uint8_t* row1 =
                                                    box2x2 && (sy0 + 1u < src_h)
                                                        ? (src_base + (sy0 + 1u) * pitch)
                                                        : row0;
                                                uint8_t* dst_row =
                                                    out_rgb_buf +
                                                    static_cast<size_t>(dy) * dst_w * 3u;

                                                for (uint32_t dx = 0; dx < dst_w; ++dx) {
                                                    uint32_t sx0 = static_cast<uint32_t>(
                                                        (static_cast<uint64_t>(dx) * src_w) /
                                                        dst_w);
                                                    if (sx0 >= src_w) sx0 = src_w - 1;
                                                    if (box2x2 && (sx0 + 1u < src_w)) {
                                                        uint8_t r0, g0, b0, r1, g1, b1;
                                                        uint8_t r2, g2, b2, r3, g3, b3;
                                                        read_pixel_rgb24(row0, sx0, fmt, r0, g0, b0);
                                                        read_pixel_rgb24(row0, sx0 + 1u, fmt, r1, g1, b1);
                                                        read_pixel_rgb24(row1, sx0, fmt, r2, g2, b2);
                                                        read_pixel_rgb24(row1, sx0 + 1u, fmt, r3, g3, b3);
                                                        dst_row[dx * 3u + 0u] = static_cast<uint8_t>(
                                                            (static_cast<uint32_t>(r0) + r1 + r2 + r3 + 2u) >> 2);
                                                        dst_row[dx * 3u + 1u] = static_cast<uint8_t>(
                                                            (static_cast<uint32_t>(g0) + g1 + g2 + g3 + 2u) >> 2);
                                                        dst_row[dx * 3u + 2u] = static_cast<uint8_t>(
                                                            (static_cast<uint32_t>(b0) + b1 + b2 + b3 + 2u) >> 2);
                                                    } else {
                                                        uint8_t r = 0, g = 0, b = 0;
                                                        read_pixel_rgb24(row0, sx0, fmt, r, g, b);
                                                        dst_row[dx * 3u + 0u] = r;
                                                        dst_row[dx * 3u + 1u] = g;
                                                        dst_row[dx * 3u + 2u] = b;
                                                    }
                                                }
                                            }

                                            D3D12_RANGE empty_written = {0, 0};
                                            g_state.capture_readback->Unmap(0, &empty_written);
                                            *out_width = dst_w;
                                            *out_height = dst_h;
                                            result = 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    ReleaseSRWLockExclusive(&g_lock);
    sc_dev->Release();
    sc3->Release();
    return result;
}
