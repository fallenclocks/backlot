// Included inside the renderer's anonymous namespace. Each frame owns its
// descriptors and resources until its overlay fence retires.
struct PartView {
    const void* vertices;
    const uint32_t* indices;
    const uint8_t* diffuse;
    UINT vertex_count, index_count, width, height, dxgi;
};
struct InspectView {
    uint64_t id;
    float rect[4], yaw;
    UINT count;
    PartView parts[2];
};
static_assert(sizeof(PartView) == 48 && sizeof(InspectView) == 128, "Rust inspection ABI");

struct Inspection {
    uint64_t id;
    UINT width, height;
    DXGI_FORMAT format;
    ID3D12RootSignature* root;
    ID3D12PipelineState* pso;
    ID3D12DescriptorHeap *srv, *dsv;
    ID3D12Resource* depth;
    struct Part {
        ID3D12Resource *vertex, *index, *texture, *staging;
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT footprint;
        UINT vertices, indices;
    } part[2];
    UINT count;
    bool uploaded;

    void clear_mesh() {
        for (auto& p : part) {
            safe_release(p.vertex); safe_release(p.index);
            safe_release(p.texture); safe_release(p.staging);
        }
        id = 0; uploaded = false;
    }
    void clear() {
        clear_mesh();
        safe_release(depth); safe_release(srv); safe_release(dsv);
        safe_release(pso); safe_release(root);
    }
};

static Inspection inspection_slots[kOverlayFrameCount] = {};

static const char inspect_shader[] = R"(
cbuffer View : register(b0) { float angle, sx, sy, encode; }
Texture2D diffuse : register(t0);
SamplerState tex : register(s0);
struct V { float4 p:SV_POSITION; float3 n:NORMAL; float2 uv:TEXCOORD; };
V vs(float3 pos:POSITION, float3 normal:NORMAL, float2 uv:TEXCOORD) {
    float s=sin(angle), c=cos(angle);
    V o;
    o.p=float4((c*pos.x-s*pos.y)*sx, pos.z*sy, .5+.33*(s*pos.x+c*pos.y), 1);
    o.n=float3(c*normal.x-s*normal.y,s*normal.x+c*normal.y,normal.z);
    o.uv=uv;
    return o;
}
float4 ps(V v):SV_TARGET {
    float3 n=v.n*rsqrt(max(dot(v.n,v.n),.00001));
    float light=.42+.58*saturate(dot(n,float3(-.42,-.74,.52)));
    float3 rgb=diffuse.Sample(tex,v.uv).rgb*light;
    return float4(encode>0 ? pow(saturate(rgb),1.0/2.2) : rgb,1);
}
)";

bool inspect_pipeline(ID3D12Device* dev, Inspection& a) {
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV,1,0,0,0};
    D3D12_ROOT_PARAMETER params[2] = {};
    params[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    params[0].Constants.Num32BitValues = 4;
    params[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    params[1].DescriptorTable = {1,&range};
    params[1].ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    D3D12_STATIC_SAMPLER_DESC sm = {};
    sm.Filter = D3D12_FILTER_MIN_MAG_MIP_LINEAR;
    sm.AddressU = sm.AddressV = sm.AddressW = D3D12_TEXTURE_ADDRESS_MODE_WRAP;
    sm.ComparisonFunc = D3D12_COMPARISON_FUNC_ALWAYS;
    sm.MaxAnisotropy = 1;
    sm.ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    D3D12_ROOT_SIGNATURE_DESC rs = {2,params,1,&sm,D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT};
    if (!serialize_and_create_root_sig_for_device(dev,&rs,&a.root)) return false;
    ID3DBlob *vs=nullptr, *ps=nullptr;
    bool ok = compile_hlsl_shader(inspect_shader,"inspect","vs","vs_5_0",&vs) &&
              compile_hlsl_shader(inspect_shader,"inspect","ps","ps_5_0",&ps);
    if (ok) {
        D3D12_INPUT_ELEMENT_DESC layout[] = {
            {"POSITION",0,DXGI_FORMAT_R32G32B32_FLOAT,0,0,D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,0},
            {"NORMAL",0,DXGI_FORMAT_R32G32B32_FLOAT,0,12,D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,0},
            {"TEXCOORD",0,DXGI_FORMAT_R32G32_FLOAT,0,24,D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,0}
        };
        D3D12_GRAPHICS_PIPELINE_STATE_DESC d = {};
        d.pRootSignature=a.root;
        d.VS={vs->GetBufferPointer(),vs->GetBufferSize()};
        d.PS={ps->GetBufferPointer(),ps->GetBufferSize()};
        d.InputLayout={layout,3};
        d.SampleMask=UINT_MAX;
        d.SampleDesc.Count=1;
        d.RasterizerState.FillMode=D3D12_FILL_MODE_SOLID;
        d.RasterizerState.CullMode=D3D12_CULL_MODE_NONE;
        d.RasterizerState.DepthClipEnable=TRUE;
        d.DepthStencilState.DepthEnable=TRUE;
        d.DepthStencilState.DepthWriteMask=D3D12_DEPTH_WRITE_MASK_ALL;
        d.DepthStencilState.DepthFunc=D3D12_COMPARISON_FUNC_LESS;
        d.DSVFormat=DXGI_FORMAT_D32_FLOAT;
        d.BlendState.RenderTarget[0].RenderTargetWriteMask=D3D12_COLOR_WRITE_ENABLE_ALL;
        d.PrimitiveTopologyType=D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        d.NumRenderTargets=1;
        d.RTVFormats[0]=a.format;
        ok=SUCCEEDED(dev->CreateGraphicsPipelineState(&d,IID_PPV_ARGS(&a.pso)));
    }
    safe_release(vs); safe_release(ps);
    return ok;
}

bool inspect_heap(ID3D12Device* dev, D3D12_DESCRIPTOR_HEAP_TYPE kind, ID3D12DescriptorHeap** dst) {
    D3D12_DESCRIPTOR_HEAP_DESC desc = {};
    desc.Type=kind;
    desc.NumDescriptors=1;
    if (kind==D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) {
        desc.NumDescriptors=2;
        desc.Flags=D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE;
    }
    return SUCCEEDED(dev->CreateDescriptorHeap(&desc,IID_PPV_ARGS(dst)));
}

bool inspect_texture(ID3D12Device* dev, UINT w, UINT h, DXGI_FORMAT fmt, D3D12_RESOURCE_FLAGS flags,
                     D3D12_RESOURCE_STATES state, ID3D12Resource** dst) {
    D3D12_HEAP_PROPERTIES heap = {};
    heap.Type=D3D12_HEAP_TYPE_DEFAULT;
    D3D12_RESOURCE_DESC desc={};
    desc.Dimension=D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    desc.Width=w; desc.Height=h; desc.DepthOrArraySize=1; desc.MipLevels=1;
    desc.Format=fmt; desc.SampleDesc.Count=1; desc.Flags=flags;
    return SUCCEEDED(dev->CreateCommittedResource(&heap,D3D12_HEAP_FLAG_NONE,&desc,state,nullptr,IID_PPV_ARGS(dst)));
}

bool inspect_upload(ID3D12Device* dev, ID3D12Resource*& res, const void* src, UINT bytes, UINT stride, UINT rows) {
    res=create_buffer_for_device(dev,UINT64(stride)*rows,D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_FLAG_NONE,D3D12_RESOURCE_STATE_GENERIC_READ);
    void* ptr=nullptr;
    D3D12_RANGE empty={};
    if (!res || FAILED(res->Map(0,&empty,&ptr))) return false;
    for (UINT i=0;i<rows;i++)
        memcpy((uint8_t*)ptr+i*stride,(const uint8_t*)src+i*bytes,bytes);
    res->Unmap(0,nullptr);
    return true;
}

bool inspect_prepare(ID3D12Device* dev, Inspection& a, const InspectView& view, UINT w, UINT h, DXGI_FORMAT fmt) {
    if (a.uploaded) {
        // Only reached after the owning frame slot's fence has retired.
        for (auto& p : a.part) safe_release(p.staging);
    }
    if (!a.pso || a.format!=fmt) {
        a.clear();
        a.format=fmt;
        if (!inspect_pipeline(dev,a) ||
            !inspect_heap(dev,D3D12_DESCRIPTOR_HEAP_TYPE_DSV,&a.dsv) ||
            !inspect_heap(dev,D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,&a.srv)) {
            a.clear();
            return false;
        }
    }
    if (!a.depth || a.width!=w || a.height!=h) {
        safe_release(a.depth);
        if (!inspect_texture(dev,w,h,DXGI_FORMAT_D32_FLOAT,D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                D3D12_RESOURCE_STATE_DEPTH_WRITE,&a.depth)) return false;
        dev->CreateDepthStencilView(a.depth,nullptr,a.dsv->GetCPUDescriptorHandleForHeapStart());
        a.width=w; a.height=h;
    }
    if (a.id==view.id) return true;
    a.clear_mesh();
    a.count=view.count;
    auto cpu=a.srv->GetCPUDescriptorHandleForHeapStart();
    for (UINT i=0;i<a.count;i++) {
        const auto& src=view.parts[i];
        auto& p=a.part[i];
        p.vertices=src.vertex_count; p.indices=src.index_count;
        for (UINT j=0;j<p.indices;j++) if (src.indices[j]>=p.vertices) return false;
        if (!inspect_upload(dev,p.vertex,src.vertices,p.vertices*32,p.vertices*32,1) ||
            !inspect_upload(dev,p.index,src.indices,p.indices*4,p.indices*4,1) ||
            !inspect_texture(dev,src.width,src.height,DXGI_FORMAT(src.dxgi),D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,&p.texture)) return false;
        auto desc=p.texture->GetDesc();
        UINT rows=0; UINT64 bytes=0;
        dev->GetCopyableFootprints(&desc,0,1,0,&p.footprint,&rows,&bytes,nullptr);
        if (rows!=src.height/4 || bytes!=(src.width/4)*(src.dxgi<=72?8u:16u) ||
            !inspect_upload(dev,p.staging,src.diffuse,UINT(bytes),p.footprint.Footprint.RowPitch,rows)) return false;
        dev->CreateShaderResourceView(p.texture,nullptr,cpu);
        cpu.ptr+=dev->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    }
    a.id=view.id;
    return true;
}

void inspect_transition(ID3D12GraphicsCommandList* cmd, ID3D12Resource* res,
                        D3D12_RESOURCE_STATES from, D3D12_RESOURCE_STATES to) {
    D3D12_RESOURCE_BARRIER b={};
    b.Type=D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    b.Transition={res,0,from,to};
    cmd->ResourceBarrier(1,&b);
}

void inspect_draw(ID3D12Device* dev, ID3D12GraphicsCommandList* cmd, D3D12_CPU_DESCRIPTOR_HANDLE rtv,
                  Inspection& a, const InspectView& view) {
    const float* r=view.rect;
    D3D12_VIEWPORT vp={r[0],r[1],r[2],r[3],0,1};
    D3D12_RECT clip={LONG(r[0]),LONG(r[1]),LONG(r[0]+r[2]),LONG(r[1]+r[3])};
    auto depth=a.dsv->GetCPUDescriptorHandleForHeapStart();
    cmd->OMSetRenderTargets(1,&rtv,FALSE,&depth);
    cmd->ClearDepthStencilView(depth,D3D12_CLEAR_FLAG_DEPTH,1,0,1,&clip);
    cmd->RSSetViewports(1,&vp);
    cmd->RSSetScissorRects(1,&clip);
    cmd->SetDescriptorHeaps(1,&a.srv);
    cmd->SetGraphicsRootSignature(a.root);
    cmd->SetPipelineState(a.pso);
    cmd->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    auto gpu=a.srv->GetGPUDescriptorHandleForHeapStart();
    for (UINT i=0;i<a.count;i++) {
        auto& p=a.part[i];
        if (!a.uploaded) {
            D3D12_TEXTURE_COPY_LOCATION dst={}, src={};
            dst.pResource=p.texture;
            dst.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
            src.pResource=p.staging;
            src.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
            src.PlacedFootprint=p.footprint;
            cmd->CopyTextureRegion(&dst,0,0,0,&src,nullptr);
            inspect_transition(cmd,p.texture,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        }
        const auto format=p.footprint.Footprint.Format;
        const bool srgb=format==DXGI_FORMAT_BC1_UNORM_SRGB || format==DXGI_FORMAT_BC2_UNORM_SRGB ||
            format==DXGI_FORMAT_BC3_UNORM_SRGB || format==DXGI_FORMAT_BC7_UNORM_SRGB;
        float scale=.94f*(r[2]<r[3]?r[2]:r[3]);
        float constants[]={view.yaw,scale/r[2],scale/r[3],srgb?1.f:0.f};
        cmd->SetGraphicsRoot32BitConstants(0,4,constants,0);
        cmd->SetGraphicsRootDescriptorTable(1,gpu);
        D3D12_VERTEX_BUFFER_VIEW vb={p.vertex->GetGPUVirtualAddress(),p.vertices*32,32};
        D3D12_INDEX_BUFFER_VIEW ib={p.index->GetGPUVirtualAddress(),p.indices*4,DXGI_FORMAT_R32_UINT};
        cmd->IASetVertexBuffers(0,1,&vb);
        cmd->IASetIndexBuffer(&ib);
        cmd->DrawIndexedInstanced(p.indices,1,0,0,0);
        gpu.ptr+=dev->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    }
}

// Independent device and command list: no swapchain, game, or shared renderer state.
struct InspectionTest {
    Inspection slot;
    ID3D12Device* device;
    ID3D12CommandQueue* queue;
    ID3D12CommandAllocator* allocator;
    ID3D12GraphicsCommandList* list;
    ID3D12DescriptorHeap* heap;
    ID3D12Resource *target, *readback;
    ID3D12Fence* fence;
    HANDLE event;
    bool submitted;

    bool run(const InspectView& view, UINT size, uint8_t* out) {
        HMODULE dll=GetModuleHandleA("d3d12.dll");
        if (!dll) dll=LoadLibraryA("d3d12.dll");
        if (!dll) return false;
        auto create=reinterpret_cast<FnD3D12CreateDevice>(GetProcAddress(dll,"D3D12CreateDevice"));
        const auto fmt=DXGI_FORMAT_R8G8B8A8_UNORM;
        D3D12_COMMAND_QUEUE_DESC q={};
        if (!create || FAILED(create(nullptr,D3D_FEATURE_LEVEL_11_0,IID_PPV_ARGS(&device))) ||
            FAILED(device->CreateCommandQueue(&q,IID_PPV_ARGS(&queue))) ||
            FAILED(device->CreateCommandAllocator(q.Type,IID_PPV_ARGS(&allocator))) ||
            FAILED(device->CreateCommandList(0,q.Type,allocator,nullptr,IID_PPV_ARGS(&list))) ||
            FAILED(device->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence))) ||
            !inspect_heap(device,D3D12_DESCRIPTOR_HEAP_TYPE_RTV,&heap) ||
            !inspect_texture(device,size,size,fmt,D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                D3D12_RESOURCE_STATE_RENDER_TARGET,&target) ||
            !inspect_prepare(device,slot,view,size,size,fmt)) return false;
        event=CreateEventA(nullptr,FALSE,FALSE,nullptr);
        if (!event) return false;
        auto rtv=heap->GetCPUDescriptorHandleForHeapStart();
        device->CreateRenderTargetView(target,nullptr,rtv);
        float clear[4]={};
        list->ClearRenderTargetView(rtv,clear,0,nullptr);
        inspect_draw(device,list,rtv,slot,view);
        inspect_transition(list,target,D3D12_RESOURCE_STATE_RENDER_TARGET,D3D12_RESOURCE_STATE_COPY_SOURCE);
        D3D12_TEXTURE_COPY_LOCATION src={},dst={};
        src.pResource=target;
        src.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
        dst.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
        auto desc=target->GetDesc();
        UINT64 bytes=0;
        device->GetCopyableFootprints(&desc,0,1,0,&dst.PlacedFootprint,nullptr,nullptr,&bytes);
        readback=create_buffer_for_device(device,bytes,D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_FLAG_NONE,D3D12_RESOURCE_STATE_COPY_DEST);
        if (!readback) return false;
        dst.pResource=readback;
        list->CopyTextureRegion(&dst,0,0,0,&src,nullptr);
        if (FAILED(list->Close())) return false;
        ID3D12CommandList* lists[]={list};
        queue->ExecuteCommandLists(1,lists);
        submitted=true;
        if (FAILED(queue->Signal(fence,1)) || FAILED(fence->SetEventOnCompletion(1,event)) ||
            WaitForSingleObject(event,5000)!=WAIT_OBJECT_0 || fence->GetCompletedValue()!=1) return false;
        submitted=false;
        void* mapped=nullptr;
        if (FAILED(readback->Map(0,nullptr,&mapped))) return false;
        for (UINT row=0;row<size;row++)
            memcpy(out+row*size*4,(uint8_t*)mapped+row*dst.PlacedFootprint.Footprint.RowPitch,size*4);
        D3D12_RANGE empty={};
        readback->Unmap(0,&empty);
        return true;
    }

    void clear() {
        // Never free a live submission if the driver missed the bounded deadline.
        if (submitted && SUCCEEDED(device->GetDeviceRemovedReason())) return;
        slot.clear();
        safe_release(list); safe_release(allocator); safe_release(heap);
        safe_release(target); safe_release(readback); safe_release(queue);
        safe_release(fence); safe_release(device);
        if (event) CloseHandle(event);
    }
};
