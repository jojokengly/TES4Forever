// Runtime verification harness for tools/capture/d3d9_geom (TES4Forever #82).
//
// Exercises the exact production proxy classes (Direct3D9Proxy, DeviceProxy,
// VertexBufferProxy, IndexBufferProxy, VertexDeclProxy, StateBlockProxy) in-memory
// against lightweight fake D3D9 COM objects — no GPU or game installation required.
//
// Proves at runtime:
// 1. Shader bytecode, shader constants (ALL F/I/B words), and texture payloads
//    submitted BOTH before AND during active capture reach the inner device but
//    NEVER appear anywhere under out_dir (with a negative self-test control).
// 2. Fail-closed filters reject disallowed strides, FVF-only draws, non-triangle
//    topologies, multi-stream decls, duplicate decl semantics, out-of-range indices,
//    invalid/repo/junction out_dir, and empty allowed_strides (without deleting trigger).
// 3. Dense and sparse indexed draws persist ONLY exact referenced vertices (compacting
//    sparse draws so interior gap sentinels never reach disk), with signed negative
//    BaseVertexIndex.
// 4. Dynamic buffer rewrites bump generations; D3DLOCK_DISCARD and ProcessVertices
//    invalidate unwritten bytes; shadow memory cap fails closed without throwing.
// 5. Child COM wrappers remain safe if DeviceProxy is released first; StateBlock-only
//    retained resources keep their wrappers/shadows alive across caller Release()+Apply();
//    DrawIndexedPrimitiveUP clears stream 0 and indices; Reset() releases cleanly.
// 6. Failed Present produces incomplete.flag (no done.flag); unique run_* directories.

#define D3D9_GEOM_TESTING
#include "d3d9_geom.cpp"

#include <cassert>
#include <cstring>
#include <fstream>
#include <iostream>
#include <sstream>
#include <vector>

namespace {

#define CHECK(cond)                                                                         \
    do {                                                                                    \
        if (!(cond)) {                                                                      \
            std::fprintf(stderr, "FAIL (%s:%d): %s\n", __FILE__, __LINE__, #cond);          \
            std::exit(1);                                                                   \
        }                                                                                   \
    } while (0)

static std::atomic<uint32_t> g_tmp_seq{1};

// ---------------------------------------------------------------------------
// Minimal fake COM objects implementing D3D9 interfaces in CPU memory
// ---------------------------------------------------------------------------
class FakeVertexShader final : public IDirect3DVertexShader9 {
public:
    explicit FakeVertexShader(std::vector<uint8_t> bytes) : bytes_(std::move(bytes)), refs_(1) {}
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9**) override { return E_NOTIMPL; }
    STDMETHOD(GetFunction)(void* pData, UINT* pSizeOfData) override {
        if (!pSizeOfData) return D3DERR_INVALIDCALL;
        if (!pData) { *pSizeOfData = static_cast<UINT>(bytes_.size()); return S_OK; }
        std::memcpy(pData, bytes_.data(), bytes_.size());
        return S_OK;
    }
private:
    std::vector<uint8_t> bytes_;
    std::atomic<ULONG> refs_;
};

class FakePixelShader final : public IDirect3DPixelShader9 {
public:
    explicit FakePixelShader(std::vector<uint8_t> bytes) : bytes_(std::move(bytes)), refs_(1) {}
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9**) override { return E_NOTIMPL; }
    STDMETHOD(GetFunction)(void* pData, UINT* pSizeOfData) override {
        if (!pSizeOfData) return D3DERR_INVALIDCALL;
        if (!pData) { *pSizeOfData = static_cast<UINT>(bytes_.size()); return S_OK; }
        std::memcpy(pData, bytes_.data(), bytes_.size());
        return S_OK;
    }
private:
    std::vector<uint8_t> bytes_;
    std::atomic<ULONG> refs_;
};

class FakeTexture final : public IDirect3DTexture9 {
public:
    explicit FakeTexture(std::string sentinel) : data_(sentinel.begin(), sentinel.end()), refs_(1) {}
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9**) override { return E_NOTIMPL; }
    STDMETHOD(SetPrivateData)(REFGUID, CONST void*, DWORD, DWORD) override { return S_OK; }
    STDMETHOD(GetPrivateData)(REFGUID, void*, DWORD*) override { return E_NOTIMPL; }
    STDMETHOD(FreePrivateData)(REFGUID) override { return S_OK; }
    STDMETHOD_(DWORD, SetPriority)(DWORD) override { return 0; }
    STDMETHOD_(DWORD, GetPriority)() override { return 0; }
    STDMETHOD_(void, PreLoad)() override {}
    STDMETHOD_(D3DRESOURCETYPE, GetType)() override { return D3DRTYPE_TEXTURE; }
    STDMETHOD_(DWORD, SetLOD)(DWORD) override { return 0; }
    STDMETHOD_(DWORD, GetLOD)() override { return 0; }
    STDMETHOD_(DWORD, GetLevelCount)() override { return 1; }
    STDMETHOD(SetAutoGenFilterType)(D3DTEXTUREFILTERTYPE) override { return S_OK; }
    STDMETHOD_(D3DTEXTUREFILTERTYPE, GetAutoGenFilterType)() override { return D3DTEXF_NONE; }
    STDMETHOD_(void, GenerateMipSubLevels)() override {}
    STDMETHOD(GetLevelDesc)(UINT, D3DSURFACE_DESC*) override { return S_OK; }
    STDMETHOD(GetSurfaceLevel)(UINT, IDirect3DSurface9**) override { return E_NOTIMPL; }
    STDMETHOD(LockRect)(UINT, D3DLOCKED_RECT* pLockedRect, CONST RECT*, DWORD) override {
        if (pLockedRect) {
            pLockedRect->Pitch = static_cast<INT>(data_.size());
            pLockedRect->pBits = data_.data();
        }
        return S_OK;
    }
    STDMETHOD(UnlockRect)(UINT) override { return S_OK; }
    STDMETHOD(AddDirtyRect)(CONST RECT*) override { return S_OK; }
private:
    std::vector<uint8_t> data_;
    std::atomic<ULONG> refs_;
};

class FakeVertexBuffer final : public IDirect3DVertexBuffer9 {
public:
    FakeVertexBuffer(UINT len, DWORD usage, DWORD fvf, D3DPOOL pool, std::atomic<int>* live)
        : bytes_(len, 0), usage_(usage), fvf_(fvf), pool_(pool), refs_(1), live_(live) {
        if (live_) ++(*live_);
    }
    ~FakeVertexBuffer() { if (live_) --(*live_); }
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override { if (ppDevice) *ppDevice = nullptr; return E_NOTIMPL; }
    STDMETHOD(SetPrivateData)(REFGUID, CONST void*, DWORD, DWORD) override { return S_OK; }
    STDMETHOD(GetPrivateData)(REFGUID, void*, DWORD*) override { return E_NOTIMPL; }
    STDMETHOD(FreePrivateData)(REFGUID) override { return S_OK; }
    STDMETHOD_(DWORD, SetPriority)(DWORD) override { return 0; }
    STDMETHOD_(DWORD, GetPriority)() override { return 0; }
    STDMETHOD_(void, PreLoad)() override {}
    STDMETHOD_(D3DRESOURCETYPE, GetType)() override { return D3DRTYPE_VERTEXBUFFER; }
    STDMETHOD(Lock)(UINT OffsetToLock, UINT, void** ppbData, DWORD) override {
        if (!ppbData || OffsetToLock >= bytes_.size()) return D3DERR_INVALIDCALL;
        *ppbData = bytes_.data() + OffsetToLock;
        return S_OK;
    }
    STDMETHOD(Unlock)() override { return S_OK; }
    STDMETHOD(GetDesc)(D3DVERTEXBUFFER_DESC* pDesc) override {
        if (!pDesc) return D3DERR_INVALIDCALL;
        pDesc->Format = D3DFMT_VERTEXDATA;
        pDesc->Type = D3DRTYPE_VERTEXBUFFER;
        pDesc->Usage = usage_;
        pDesc->Pool = pool_;
        pDesc->Size = static_cast<UINT>(bytes_.size());
        pDesc->FVF = fvf_;
        return S_OK;
    }
private:
    std::vector<uint8_t> bytes_;
    DWORD usage_;
    DWORD fvf_;
    D3DPOOL pool_;
    std::atomic<ULONG> refs_;
    std::atomic<int>* live_;
};

class FakeIndexBuffer final : public IDirect3DIndexBuffer9 {
public:
    FakeIndexBuffer(UINT len, DWORD usage, D3DFORMAT fmt, D3DPOOL pool, std::atomic<int>* live)
        : bytes_(len, 0), usage_(usage), fmt_(fmt), pool_(pool), refs_(1), live_(live) {
        if (live_) ++(*live_);
    }
    ~FakeIndexBuffer() { if (live_) --(*live_); }
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override { if (ppDevice) *ppDevice = nullptr; return E_NOTIMPL; }
    STDMETHOD(SetPrivateData)(REFGUID, CONST void*, DWORD, DWORD) override { return S_OK; }
    STDMETHOD(GetPrivateData)(REFGUID, void*, DWORD*) override { return E_NOTIMPL; }
    STDMETHOD(FreePrivateData)(REFGUID) override { return S_OK; }
    STDMETHOD_(DWORD, SetPriority)(DWORD) override { return 0; }
    STDMETHOD_(DWORD, GetPriority)() override { return 0; }
    STDMETHOD_(void, PreLoad)() override {}
    STDMETHOD_(D3DRESOURCETYPE, GetType)() override { return D3DRTYPE_INDEXBUFFER; }
    STDMETHOD(Lock)(UINT OffsetToLock, UINT, void** ppbData, DWORD) override {
        if (!ppbData || OffsetToLock >= bytes_.size()) return D3DERR_INVALIDCALL;
        *ppbData = bytes_.data() + OffsetToLock;
        return S_OK;
    }
    STDMETHOD(Unlock)() override { return S_OK; }
    STDMETHOD(GetDesc)(D3DINDEXBUFFER_DESC* pDesc) override {
        if (!pDesc) return D3DERR_INVALIDCALL;
        pDesc->Format = fmt_;
        pDesc->Type = D3DRTYPE_INDEXBUFFER;
        pDesc->Usage = usage_;
        pDesc->Pool = pool_;
        pDesc->Size = static_cast<UINT>(bytes_.size());
        return S_OK;
    }
private:
    std::vector<uint8_t> bytes_;
    DWORD usage_;
    D3DFORMAT fmt_;
    D3DPOOL pool_;
    std::atomic<ULONG> refs_;
    std::atomic<int>* live_;
};

class FakeVertexDecl final : public IDirect3DVertexDeclaration9 {
public:
    FakeVertexDecl(const D3DVERTEXELEMENT9* elems, std::atomic<int>* live) : refs_(1), live_(live) {
        if (live_) ++(*live_);
        if (elems) {
            for (size_t i = 0; i < 64; ++i) {
                elems_.push_back(elems[i]);
                if (elems[i].Stream == 0xFF || elems[i].Type == D3DDECLTYPE_UNUSED) break;
            }
        }
    }
    ~FakeVertexDecl() { if (live_) --(*live_); }
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override { if (ppDevice) *ppDevice = nullptr; return E_NOTIMPL; }
    STDMETHOD(GetDeclaration)(D3DVERTEXELEMENT9* pElement, UINT* pNumElements) override {
        if (pNumElements) *pNumElements = static_cast<UINT>(elems_.size());
        if (pElement) std::memcpy(pElement, elems_.data(), elems_.size() * sizeof(D3DVERTEXELEMENT9));
        return S_OK;
    }
private:
    std::vector<D3DVERTEXELEMENT9> elems_;
    std::atomic<ULONG> refs_;
    std::atomic<int>* live_;
};

class FakeDevice;

class FakeStateBlock final : public IDirect3DStateBlock9 {
public:
    FakeStateBlock(
        FakeDevice* dev,
        IDirect3DVertexBuffer9* const vbs[16],
        const UINT offs[16],
        const UINT strides[16],
        IDirect3DIndexBuffer9* ib,
        IDirect3DVertexDeclaration9* decl);
    ~FakeStateBlock();
    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override { if (ppDevice) *ppDevice = nullptr; return E_NOTIMPL; }
    STDMETHOD(Capture)() override;
    STDMETHOD(Apply)() override;
private:
    FakeDevice* dev_;
    IDirect3DVertexBuffer9* vbs_[16] = {};
    UINT offs_[16] = {};
    UINT strides_[16] = {};
    IDirect3DIndexBuffer9* ib_;
    IDirect3DVertexDeclaration9* decl_;
    std::atomic<ULONG> refs_;
};

class FakeDevice final : public IDirect3DDevice9 {
public:
    std::atomic<int> live_vbs{0};
    std::atomic<int> live_ibs{0};
    std::atomic<int> live_decls{0};
    int vs_creates = 0, ps_creates = 0, vs_consts = 0, ps_consts = 0, tex_creates = 0, tex_sets = 0;
    bool fail_next_present = false;
    std::string next_tex_sentinel = "SENTINEL_TEXTURE_PRECAPTURE_FORBIDDEN";

    FakeDevice() : refs_(1) {}
    ~FakeDevice() { clear_state(); }

    void apply_snapshot(
        IDirect3DVertexBuffer9* const vbs[16],
        const UINT offs[16],
        const UINT strides[16],
        IDirect3DIndexBuffer9* ib,
        IDirect3DVertexDeclaration9* decl) {
        for (int s = 0; s < 16; ++s) {
            if (vbs[s]) vbs[s]->AddRef();
            if (vbs_[s]) vbs_[s]->Release();
            vbs_[s] = vbs[s];
            vb_offs_[s] = offs[s];
            vb_strides_[s] = strides[s];
        }
        if (ib) ib->AddRef();
        if (ib_) ib_->Release();
        ib_ = ib;
        if (decl) decl->AddRef();
        if (decl_) decl_->Release();
        decl_ = decl;
    }

    void snapshot_into(
        IDirect3DVertexBuffer9* vbs[16],
        UINT offs[16],
        UINT strides[16],
        IDirect3DIndexBuffer9*& ib,
        IDirect3DVertexDeclaration9*& decl) {
        for (int s = 0; s < 16; ++s) {
            if (vbs_[s]) vbs_[s]->AddRef();
            if (vbs[s]) vbs[s]->Release();
            vbs[s] = vbs_[s];
            offs[s] = vb_offs_[s];
            strides[s] = vb_strides_[s];
        }
        if (ib_) ib_->AddRef();
        if (ib) ib->Release();
        ib = ib_;
        if (decl_) decl_->AddRef();
        if (decl) decl->Release();
        decl = decl_;
    }

    STDMETHOD(QueryInterface)(REFIID, void** ppv) override { if (ppv) *ppv = nullptr; return E_NOINTERFACE; }
    STDMETHOD_(ULONG, AddRef)() override { return ++refs_; }
    STDMETHOD_(ULONG, Release)() override { ULONG r = --refs_; if (r == 0) delete this; return r; }
    STDMETHOD(TestCooperativeLevel)() override { return S_OK; }
    STDMETHOD_(UINT, GetAvailableTextureMem)() override { return 0; }
    STDMETHOD(EvictManagedResources)() override { return S_OK; }
    STDMETHOD(GetDirect3D)(IDirect3D9**) override { return E_NOTIMPL; }
    STDMETHOD(GetDeviceCaps)(D3DCAPS9*) override { return S_OK; }
    STDMETHOD(GetDisplayMode)(UINT, D3DDISPLAYMODE*) override { return S_OK; }
    STDMETHOD(GetCreationParameters)(D3DDEVICE_CREATION_PARAMETERS*) override { return S_OK; }
    STDMETHOD(SetCursorProperties)(UINT, UINT, IDirect3DSurface9*) override { return S_OK; }
    STDMETHOD_(void, SetCursorPosition)(int, int, DWORD) override {}
    STDMETHOD_(BOOL, ShowCursor)(BOOL) override { return FALSE; }
    STDMETHOD(CreateAdditionalSwapChain)(D3DPRESENT_PARAMETERS*, IDirect3DSwapChain9**) override { return E_NOTIMPL; }
    STDMETHOD(GetSwapChain)(UINT, IDirect3DSwapChain9**) override { return E_NOTIMPL; }
    STDMETHOD_(UINT, GetNumberOfSwapChains)() override { return 1; }
    STDMETHOD(Reset)(D3DPRESENT_PARAMETERS*) override { clear_state(); return S_OK; }
    STDMETHOD(Present)(CONST RECT*, CONST RECT*, HWND, CONST RGNDATA*) override {
        if (fail_next_present) {
            fail_next_present = false;
            return D3DERR_DEVICELOST;
        }
        return S_OK;
    }
    STDMETHOD(GetBackBuffer)(UINT, UINT, D3DBACKBUFFER_TYPE, IDirect3DSurface9**) override { return E_NOTIMPL; }
    STDMETHOD(GetRasterStatus)(UINT, D3DRASTER_STATUS*) override { return E_NOTIMPL; }
    STDMETHOD(SetDialogBoxMode)(BOOL) override { return S_OK; }
    STDMETHOD_(void, SetGammaRamp)(UINT, DWORD, CONST D3DGAMMARAMP*) override {}
    STDMETHOD_(void, GetGammaRamp)(UINT, D3DGAMMARAMP*) override {}

    STDMETHOD(CreateTexture)(UINT, UINT, UINT, DWORD, D3DFORMAT, D3DPOOL, IDirect3DTexture9** ppTexture, HANDLE*) override {
        ++tex_creates;
        if (ppTexture) *ppTexture = new FakeTexture(next_tex_sentinel);
        return S_OK;
    }
    STDMETHOD(CreateVolumeTexture)(UINT, UINT, UINT, UINT, DWORD, D3DFORMAT, D3DPOOL, IDirect3DVolumeTexture9** pp, HANDLE*) override {
        ++tex_creates;
        if (pp) *pp = nullptr;
        return S_OK;
    }
    STDMETHOD(CreateCubeTexture)(UINT, UINT, DWORD, D3DFORMAT, D3DPOOL, IDirect3DCubeTexture9** pp, HANDLE*) override {
        ++tex_creates;
        if (pp) *pp = nullptr;
        return S_OK;
    }
    STDMETHOD(CreateVertexBuffer)(UINT Length, DWORD Usage, DWORD FVF, D3DPOOL Pool, IDirect3DVertexBuffer9** ppVB, HANDLE*) override {
        if (!ppVB) return D3DERR_INVALIDCALL;
        *ppVB = new FakeVertexBuffer(Length, Usage, FVF, Pool, &live_vbs);
        return S_OK;
    }
    STDMETHOD(CreateIndexBuffer)(UINT Length, DWORD Usage, D3DFORMAT Format, D3DPOOL Pool, IDirect3DIndexBuffer9** ppIB, HANDLE*) override {
        if (!ppIB) return D3DERR_INVALIDCALL;
        *ppIB = new FakeIndexBuffer(Length, Usage, Format, Pool, &live_ibs);
        return S_OK;
    }
    STDMETHOD(CreateRenderTarget)(UINT, UINT, D3DFORMAT, D3DMULTISAMPLE_TYPE, DWORD, BOOL, IDirect3DSurface9**, HANDLE*) override { return E_NOTIMPL; }
    STDMETHOD(CreateDepthStencilSurface)(UINT, UINT, D3DFORMAT, D3DMULTISAMPLE_TYPE, DWORD, BOOL, IDirect3DSurface9**, HANDLE*) override { return E_NOTIMPL; }
    STDMETHOD(UpdateSurface)(IDirect3DSurface9*, CONST RECT*, IDirect3DSurface9*, CONST POINT*) override { return S_OK; }
    STDMETHOD(UpdateTexture)(IDirect3DBaseTexture9*, IDirect3DBaseTexture9*) override { return S_OK; }
    STDMETHOD(GetRenderTargetData)(IDirect3DSurface9*, IDirect3DSurface9*) override { return S_OK; }
    STDMETHOD(GetFrontBufferData)(UINT, IDirect3DSurface9*) override { return S_OK; }
    STDMETHOD(StretchRect)(IDirect3DSurface9*, CONST RECT*, IDirect3DSurface9*, CONST RECT*, D3DTEXTUREFILTERTYPE) override { return S_OK; }
    STDMETHOD(ColorFill)(IDirect3DSurface9*, CONST RECT*, D3DCOLOR) override { return S_OK; }
    STDMETHOD(CreateOffscreenPlainSurface)(UINT, UINT, D3DFORMAT, D3DPOOL, IDirect3DSurface9**, HANDLE*) override { return E_NOTIMPL; }
    STDMETHOD(SetRenderTarget)(DWORD, IDirect3DSurface9*) override { return S_OK; }
    STDMETHOD(GetRenderTarget)(DWORD, IDirect3DSurface9**) override { return E_NOTIMPL; }
    STDMETHOD(SetDepthStencilSurface)(IDirect3DSurface9*) override { return S_OK; }
    STDMETHOD(GetDepthStencilSurface)(IDirect3DSurface9**) override { return E_NOTIMPL; }
    STDMETHOD(BeginScene)() override { return S_OK; }
    STDMETHOD(EndScene)() override { return S_OK; }
    STDMETHOD(Clear)(DWORD, CONST D3DRECT*, DWORD, D3DCOLOR, float, DWORD) override { return S_OK; }
    STDMETHOD(SetTransform)(D3DTRANSFORMSTATETYPE, CONST D3DMATRIX*) override { return S_OK; }
    STDMETHOD(GetTransform)(D3DTRANSFORMSTATETYPE, D3DMATRIX*) override { return S_OK; }
    STDMETHOD(MultiplyTransform)(D3DTRANSFORMSTATETYPE, CONST D3DMATRIX*) override { return S_OK; }
    STDMETHOD(SetViewport)(CONST D3DVIEWPORT9*) override { return S_OK; }
    STDMETHOD(GetViewport)(D3DVIEWPORT9*) override { return S_OK; }
    STDMETHOD(SetMaterial)(CONST D3DMATERIAL9*) override { return S_OK; }
    STDMETHOD(GetMaterial)(D3DMATERIAL9*) override { return S_OK; }
    STDMETHOD(SetLight)(DWORD, CONST D3DLIGHT9*) override { return S_OK; }
    STDMETHOD(GetLight)(DWORD, D3DLIGHT9*) override { return S_OK; }
    STDMETHOD(LightEnable)(DWORD, BOOL) override { return S_OK; }
    STDMETHOD(GetLightEnable)(DWORD, BOOL*) override { return S_OK; }
    STDMETHOD(SetClipPlane)(DWORD, CONST float*) override { return S_OK; }
    STDMETHOD(GetClipPlane)(DWORD, float*) override { return S_OK; }
    STDMETHOD(SetRenderState)(D3DRENDERSTATETYPE, DWORD) override { return S_OK; }
    STDMETHOD(GetRenderState)(D3DRENDERSTATETYPE, DWORD*) override { return S_OK; }

    STDMETHOD(CreateStateBlock)(D3DSTATEBLOCKTYPE, IDirect3DStateBlock9** ppSB) override {
        if (!ppSB) return D3DERR_INVALIDCALL;
        *ppSB = new FakeStateBlock(this, vbs_, vb_offs_, vb_strides_, ib_, decl_);
        return S_OK;
    }
    STDMETHOD(BeginStateBlock)() override {
        recording_ = true;
        for (int s = 0; s < 16; ++s) {
            rec_vbs_[s] = vbs_[s];
            rec_offs_[s] = vb_offs_[s];
            rec_strides_[s] = vb_strides_[s];
        }
        rec_ib_ = ib_; rec_decl_ = decl_;
        return S_OK;
    }
    STDMETHOD(EndStateBlock)(IDirect3DStateBlock9** ppSB) override {
        recording_ = false;
        if (!ppSB) return D3DERR_INVALIDCALL;
        *ppSB = new FakeStateBlock(this, rec_vbs_, rec_offs_, rec_strides_, rec_ib_, rec_decl_);
        return S_OK;
    }

    STDMETHOD(SetClipStatus)(CONST D3DCLIPSTATUS9*) override { return S_OK; }
    STDMETHOD(GetClipStatus)(D3DCLIPSTATUS9*) override { return S_OK; }
    STDMETHOD(GetTexture)(DWORD, IDirect3DBaseTexture9** pp) override { if (pp) *pp = nullptr; return S_OK; }
    STDMETHOD(SetTexture)(DWORD, IDirect3DBaseTexture9*) override { ++tex_sets; return S_OK; }
    STDMETHOD(GetTextureStageState)(DWORD, D3DTEXTURESTAGESTATETYPE, DWORD*) override { return S_OK; }
    STDMETHOD(SetTextureStageState)(DWORD, D3DTEXTURESTAGESTATETYPE, DWORD) override { return S_OK; }
    STDMETHOD(GetSamplerState)(DWORD, D3DSAMPLERSTATETYPE, DWORD*) override { return S_OK; }
    STDMETHOD(SetSamplerState)(DWORD, D3DSAMPLERSTATETYPE, DWORD) override { return S_OK; }
    STDMETHOD(ValidateDevice)(DWORD*) override { return S_OK; }
    STDMETHOD(SetPaletteEntries)(UINT, CONST PALETTEENTRY*) override { return S_OK; }
    STDMETHOD(GetPaletteEntries)(UINT, PALETTEENTRY*) override { return S_OK; }
    STDMETHOD(SetCurrentTexturePalette)(UINT) override { return S_OK; }
    STDMETHOD(GetCurrentTexturePalette)(UINT*) override { return S_OK; }
    STDMETHOD(SetScissorRect)(CONST RECT*) override { return S_OK; }
    STDMETHOD(GetScissorRect)(RECT*) override { return S_OK; }
    STDMETHOD(SetSoftwareVertexProcessing)(BOOL) override { return S_OK; }
    STDMETHOD_(BOOL, GetSoftwareVertexProcessing)() override { return FALSE; }
    STDMETHOD(SetNPatchMode)(float) override { return S_OK; }
    STDMETHOD_(float, GetNPatchMode)() override { return 0.0f; }

    STDMETHOD(DrawPrimitive)(D3DPRIMITIVETYPE, UINT, UINT) override { return S_OK; }
    STDMETHOD(DrawIndexedPrimitive)(D3DPRIMITIVETYPE, INT, UINT, UINT, UINT, UINT) override { return S_OK; }
    STDMETHOD(DrawPrimitiveUP)(D3DPRIMITIVETYPE, UINT, CONST void*, UINT) override {
        if (vbs_[0]) { vbs_[0]->Release(); vbs_[0] = nullptr; }
        vb_offs_[0] = 0; vb_strides_[0] = 0;
        return S_OK;
    }
    STDMETHOD(DrawIndexedPrimitiveUP)(D3DPRIMITIVETYPE, UINT, UINT, UINT, CONST void*, D3DFORMAT, CONST void*, UINT) override {
        if (vbs_[0]) { vbs_[0]->Release(); vbs_[0] = nullptr; }
        vb_offs_[0] = 0; vb_strides_[0] = 0;
        if (ib_) { ib_->Release(); ib_ = nullptr; }
        return S_OK;
    }
    STDMETHOD(ProcessVertices)(UINT, UINT, UINT, IDirect3DVertexBuffer9*, IDirect3DVertexDeclaration9*, DWORD) override { return S_OK; }

    STDMETHOD(CreateVertexDeclaration)(CONST D3DVERTEXELEMENT9* pElems, IDirect3DVertexDeclaration9** ppDecl) override {
        if (!ppDecl) return D3DERR_INVALIDCALL;
        *ppDecl = new FakeVertexDecl(pElems, &live_decls);
        return S_OK;
    }
    STDMETHOD(SetVertexDeclaration)(IDirect3DVertexDeclaration9* pDecl) override {
        if (recording_) { rec_decl_ = pDecl; return S_OK; }
        if (pDecl) pDecl->AddRef();
        if (decl_) decl_->Release();
        decl_ = pDecl;
        return S_OK;
    }
    STDMETHOD(GetVertexDeclaration)(IDirect3DVertexDeclaration9** ppDecl) override {
        if (!ppDecl) return D3DERR_INVALIDCALL;
        if (decl_) decl_->AddRef();
        *ppDecl = decl_;
        return S_OK;
    }
    STDMETHOD(SetFVF)(DWORD FVF) override {
        if (!recording_) {
            fvf_ = FVF;
            if (decl_) { decl_->Release(); decl_ = nullptr; }
        }
        return S_OK;
    }
    STDMETHOD(GetFVF)(DWORD* pFVF) override { if (pFVF) *pFVF = fvf_; return S_OK; }

    STDMETHOD(CreateVertexShader)(CONST DWORD* pFunction, IDirect3DVertexShader9** ppShader) override {
        ++vs_creates;
        std::vector<uint8_t> copy;
        if (pFunction) {
            const auto* p = reinterpret_cast<const uint8_t*>(pFunction);
            copy.assign(p, p + 64);
        }
        if (ppShader) *ppShader = new FakeVertexShader(std::move(copy));
        return S_OK;
    }
    STDMETHOD(SetVertexShader)(IDirect3DVertexShader9*) override { return S_OK; }
    STDMETHOD(GetVertexShader)(IDirect3DVertexShader9** pp) override { if (pp) *pp = nullptr; return S_OK; }
    STDMETHOD(SetVertexShaderConstantF)(UINT, CONST float*, UINT) override { ++vs_consts; return S_OK; }
    STDMETHOD(GetVertexShaderConstantF)(UINT, float*, UINT) override { return S_OK; }
    STDMETHOD(SetVertexShaderConstantI)(UINT, CONST int*, UINT) override { ++vs_consts; return S_OK; }
    STDMETHOD(GetVertexShaderConstantI)(UINT, int*, UINT) override { return S_OK; }
    STDMETHOD(SetVertexShaderConstantB)(UINT, CONST BOOL*, UINT) override { ++vs_consts; return S_OK; }
    STDMETHOD(GetVertexShaderConstantB)(UINT, BOOL*, UINT) override { return S_OK; }

    STDMETHOD(SetStreamSource)(UINT StreamNumber, IDirect3DVertexBuffer9* pStreamData, UINT OffsetInBytes, UINT Stride) override {
        if (StreamNumber < 16) {
            if (recording_) {
                rec_vbs_[StreamNumber] = pStreamData;
                rec_offs_[StreamNumber] = OffsetInBytes;
                rec_strides_[StreamNumber] = Stride;
                return S_OK;
            }
            if (pStreamData) pStreamData->AddRef();
            if (vbs_[StreamNumber]) vbs_[StreamNumber]->Release();
            vbs_[StreamNumber] = pStreamData;
            vb_offs_[StreamNumber] = OffsetInBytes;
            vb_strides_[StreamNumber] = Stride;
        }
        return S_OK;
    }
    STDMETHOD(GetStreamSource)(UINT StreamNumber, IDirect3DVertexBuffer9** ppStreamData, UINT* pOffsetInBytes, UINT* pStride) override {
        if (!ppStreamData) return D3DERR_INVALIDCALL;
        if (StreamNumber < 16) {
            if (vbs_[StreamNumber]) vbs_[StreamNumber]->AddRef();
            *ppStreamData = vbs_[StreamNumber];
            if (pOffsetInBytes) *pOffsetInBytes = vb_offs_[StreamNumber];
            if (pStride) *pStride = vb_strides_[StreamNumber];
            return S_OK;
        }
        *ppStreamData = nullptr;
        return S_OK;
    }
    STDMETHOD(SetStreamSourceFreq)(UINT, UINT) override { return S_OK; }
    STDMETHOD(GetStreamSourceFreq)(UINT, UINT*) override { return S_OK; }
    STDMETHOD(SetIndices)(IDirect3DIndexBuffer9* pIndexData) override {
        if (recording_) { rec_ib_ = pIndexData; return S_OK; }
        if (pIndexData) pIndexData->AddRef();
        if (ib_) ib_->Release();
        ib_ = pIndexData;
        return S_OK;
    }
    STDMETHOD(GetIndices)(IDirect3DIndexBuffer9** ppIndexData) override {
        if (!ppIndexData) return D3DERR_INVALIDCALL;
        if (ib_) ib_->AddRef();
        *ppIndexData = ib_;
        return S_OK;
    }

    STDMETHOD(CreatePixelShader)(CONST DWORD* pFunction, IDirect3DPixelShader9** ppShader) override {
        ++ps_creates;
        std::vector<uint8_t> copy;
        if (pFunction) {
            const auto* p = reinterpret_cast<const uint8_t*>(pFunction);
            copy.assign(p, p + 64);
        }
        if (ppShader) *ppShader = new FakePixelShader(std::move(copy));
        return S_OK;
    }
    STDMETHOD(SetPixelShader)(IDirect3DPixelShader9*) override { return S_OK; }
    STDMETHOD(GetPixelShader)(IDirect3DPixelShader9** pp) override { if (pp) *pp = nullptr; return S_OK; }
    STDMETHOD(SetPixelShaderConstantF)(UINT, CONST float*, UINT) override { ++ps_consts; return S_OK; }
    STDMETHOD(GetPixelShaderConstantF)(UINT, float*, UINT) override { return S_OK; }
    STDMETHOD(SetPixelShaderConstantI)(UINT, CONST int*, UINT) override { ++ps_consts; return S_OK; }
    STDMETHOD(GetPixelShaderConstantI)(UINT, int*, UINT) override { return S_OK; }
    STDMETHOD(SetPixelShaderConstantB)(UINT, CONST BOOL*, UINT) override { ++ps_consts; return S_OK; }
    STDMETHOD(GetPixelShaderConstantB)(UINT, BOOL*, UINT) override { return S_OK; }
    STDMETHOD(DrawRectPatch)(UINT, CONST float*, CONST D3DRECTPATCH_INFO*) override { return S_OK; }
    STDMETHOD(DrawTriPatch)(UINT, CONST float*, CONST D3DTRIPATCH_INFO*) override { return S_OK; }
    STDMETHOD(DeletePatch)(UINT) override { return S_OK; }
    STDMETHOD(CreateQuery)(D3DQUERYTYPE, IDirect3DQuery9**) override { return E_NOTIMPL; }

private:
    void clear_state() {
        for (int s = 0; s < 16; ++s) {
            if (vbs_[s]) { vbs_[s]->Release(); vbs_[s] = nullptr; }
            vb_offs_[s] = 0;
            vb_strides_[s] = 0;
        }
        if (ib_) { ib_->Release(); ib_ = nullptr; }
        if (decl_) { decl_->Release(); decl_ = nullptr; }
        fvf_ = 0;
        recording_ = false;
    }

    IDirect3DVertexBuffer9* vbs_[16] = {};
    UINT vb_offs_[16] = {};
    UINT vb_strides_[16] = {};
    IDirect3DIndexBuffer9* ib_ = nullptr;
    IDirect3DVertexDeclaration9* decl_ = nullptr;
    DWORD fvf_ = 0;
    bool recording_ = false;
    IDirect3DVertexBuffer9* rec_vbs_[16] = {};
    UINT rec_offs_[16] = {};
    UINT rec_strides_[16] = {};
    IDirect3DIndexBuffer9* rec_ib_ = nullptr;
    IDirect3DVertexDeclaration9* rec_decl_ = nullptr;
    std::atomic<ULONG> refs_;
};

FakeStateBlock::FakeStateBlock(
    FakeDevice* dev,
    IDirect3DVertexBuffer9* const vbs[16],
    const UINT offs[16],
    const UINT strides[16],
    IDirect3DIndexBuffer9* ib,
    IDirect3DVertexDeclaration9* decl)
    : dev_(dev), ib_(ib), decl_(decl), refs_(1) {
    if (dev_) dev_->AddRef();
    for (int s = 0; s < 16; ++s) {
        vbs_[s] = vbs[s];
        offs_[s] = offs[s];
        strides_[s] = strides[s];
        if (vbs_[s]) vbs_[s]->AddRef();
    }
    if (ib_) ib_->AddRef();
    if (decl_) decl_->AddRef();
}

FakeStateBlock::~FakeStateBlock() {
    for (int s = 0; s < 16; ++s) {
        if (vbs_[s]) vbs_[s]->Release();
    }
    if (ib_) ib_->Release();
    if (decl_) decl_->Release();
    if (dev_) dev_->Release();
}

HRESULT STDMETHODCALLTYPE FakeStateBlock::Capture() {
    if (dev_) dev_->snapshot_into(vbs_, offs_, strides_, ib_, decl_);
    return S_OK;
}

HRESULT STDMETHODCALLTYPE FakeStateBlock::Apply() {
    if (dev_) dev_->apply_snapshot(vbs_, offs_, strides_, ib_, decl_);
    return S_OK;
}

// ---------------------------------------------------------------------------
// File & ownership-safe temporary directory helpers (R2-10)
// ---------------------------------------------------------------------------
static std::vector<std::string> list_files_recursive(const std::string& dir) {
    std::vector<std::string> out;
    WIN32_FIND_DATAA fd{};
    HANDLE h = FindFirstFileA((dir + "\\*").c_str(), &fd);
    if (h == INVALID_HANDLE_VALUE) return out;
    do {
        if (std::strcmp(fd.cFileName, ".") == 0 || std::strcmp(fd.cFileName, "..") == 0) continue;
        std::string full = dir + "\\" + fd.cFileName;
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) {
            continue;  // Never traverse reparse points
        }
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
            auto sub = list_files_recursive(full);
            out.insert(out.end(), sub.begin(), sub.end());
        } else {
            out.push_back(full);
        }
    } while (FindNextFileA(h, &fd));
    FindClose(h);
    return out;
}

static std::string read_file_bytes(const std::string& path) {
    std::ifstream ifs(path, std::ios::binary);
    std::ostringstream ss;
    ss << ifs.rdbuf();
    return ss.str();
}

static bool contains_bytes(const std::string& haystack, const void* needle, size_t nlen) {
    if (nlen == 0 || haystack.size() < nlen) return false;
    const auto* h = reinterpret_cast<const uint8_t*>(haystack.data());
    const auto* n = reinterpret_cast<const uint8_t*>(needle);
    for (size_t i = 0; i + nlen <= haystack.size(); ++i) {
        if (std::memcmp(h + i, n, nlen) == 0) return true;
    }
    return false;
}

// Reparse-point-safe recursive delete: removes junctions directly without traversing targets.
static void delete_owned_tree(const std::string& dir) {
    DWORD root_attr = GetFileAttributesA(dir.c_str());
    if (root_attr == INVALID_FILE_ATTRIBUTES) return;
    if ((root_attr & FILE_ATTRIBUTE_REPARSE_POINT) != 0) {
        RemoveDirectoryA(dir.c_str());
        return;
    }
    WIN32_FIND_DATAA fd{};
    HANDLE h = FindFirstFileA((dir + "\\*").c_str(), &fd);
    if (h == INVALID_HANDLE_VALUE) return;
    do {
        if (std::strcmp(fd.cFileName, ".") == 0 || std::strcmp(fd.cFileName, "..") == 0) continue;
        std::string full = dir + "\\" + fd.cFileName;
        if ((fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0) {
            RemoveDirectoryA(full.c_str());
        } else if ((fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
            delete_owned_tree(full);
        } else {
            DeleteFileA(full.c_str());
        }
    } while (FindNextFileA(h, &fd));
    FindClose(h);
    RemoveDirectoryA(dir.c_str());
}

// Exclusively create a genuinely unique temporary directory (never deletes pre-existing dirs).
static std::string make_exclusive_temp_dir(const char* tag) {
    char tmp[MAX_PATH] = {};
    DWORD n = GetTempPathA(MAX_PATH, tmp);
    CHECK(n > 0 && n < MAX_PATH);
    std::string base(tmp, n);
    while (!base.empty() && base.back() == '\\') base.pop_back();
    uint64_t tick = GetTickCount64();
    DWORD pid = GetCurrentProcessId();
    for (int attempt = 0; attempt < 256; ++attempt) {
        uint32_t seq = g_tmp_seq.fetch_add(1);
        char name[128];
        std::snprintf(
            name, sizeof(name), "\\d3d9_geom_rt_%s_%lu_%llu_%u",
            tag, static_cast<unsigned long>(pid), static_cast<unsigned long long>(tick), seq);
        std::string candidate = base + name;
        if (CreateDirectoryA(candidate.c_str(), nullptr)) {
            return candidate;
        }
    }
    CHECK(false && "Failed to exclusively create unique temp directory");
    return {};
}

struct LeafVert48 {
    float x, y, z;
    float nx, ny, nz;
    float u, v;
    float p0, p1, p2, p3;
};
static_assert(sizeof(LeafVert48) == 48, "48B leaf vertex");

static const D3DVERTEXELEMENT9 kDecl48[] = {
    {0, 0, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_POSITION, 0},
    {0, 12, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_NORMAL, 0},
    {0, 24, D3DDECLTYPE_FLOAT2, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_TEXCOORD, 0},
    {0, 32, D3DDECLTYPE_FLOAT4, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_TEXCOORD, 1},
    D3DDECL_END()
};

static const D3DVERTEXELEMENT9 kPosOnlyDecl48[] = {
    {0, 0, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_POSITION, 0},
    D3DDECL_END()
};

static const D3DVERTEXELEMENT9 kMultiStreamDecl[] = {
    {0, 0, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_POSITION, 0},
    {1, 0, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_NORMAL, 0},
    D3DDECL_END()
};

static const D3DVERTEXELEMENT9 kDupSemanticDecl[] = {
    {0, 0, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_POSITION, 0},
    {0, 12, D3DDECLTYPE_FLOAT3, D3DDECLMETHOD_DEFAULT, D3DDECLUSAGE_POSITION, 0},
    D3DDECL_END()
};

static void write_leaf_quad(IDirect3DVertexBuffer9* vb, UINT byte_off, float z, DWORD flags) {
    void* ptr = nullptr;
    CHECK(SUCCEEDED(vb->Lock(byte_off, 4 * sizeof(LeafVert48), &ptr, flags)));
    auto* v = static_cast<LeafVert48*>(ptr);
    v[0] = {10.0f, 20.0f, z, 0.0f, 0.0f, 0.75f, 0.0f, 0.0f, 0, 0, 0, 1};
    v[1] = {10.0f, 20.0f, z, 0.0f, 0.0f, 0.75f, 1.0f, 0.0f, 0, 0, 0, 1};
    v[2] = {10.0f, 20.0f, z, 0.0f, 0.0f, 0.75f, 1.0f, 1.0f, 0, 0, 0, 1};
    v[3] = {10.0f, 20.0f, z, 0.0f, 0.0f, 0.75f, 0.0f, 1.0f, 0, 0, 0, 1};
    CHECK(SUCCEEDED(vb->Unlock()));
}

struct SentinelSpec {
    const void* ptr;
    size_t len;
    const char* name;
};

static bool tree_contains_any_sentinel(const std::string& root_dir, const std::vector<SentinelSpec>& sentinels, std::string* hit_out) {
    for (const auto& f : list_files_recursive(root_dir)) {
        std::string content = read_file_bytes(f);
        for (const auto& s : sentinels) {
            if (contains_bytes(content, s.ptr, s.len)) {
                if (hit_out) *hit_out = std::string(s.name) + " in " + f;
                return true;
            }
        }
    }
    return false;
}

// ---------------------------------------------------------------------------
// Test 1: R2-01 + R2-04 In-capture & pre-capture shader/constant/texture
//         sentinel exclusion, sparse draw compaction (interior sentinel),
//         and negative self-test control scanning the ENTIRE out_dir.
// ---------------------------------------------------------------------------
static void test_sentinel_exclusion_sparse_compaction_and_negative_control(const std::string& emit_override) {
    bool owned = emit_override.empty();
    std::string out_dir = owned ? make_exclusive_temp_dir("sentinel") : emit_override;
    CHECK(d3d9_geom::ensure_dir_recursive(out_dir));
    d3d9_geom::g_cfg = d3d9_geom::Config{};
    d3d9_geom::g_cfg.out_dir = out_dir;
    d3d9_geom::g_cfg.capture_frame = 1;
    d3d9_geom::g_cfg.allowed_strides = {48, 72};
    d3d9_geom::g_cfg.min_vertices = 4;
    d3d9_geom::g_cfg.require_decl = true;

    auto* fake = new FakeDevice();
    fake->AddRef();
    auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);

    // Pre-capture forbidden payloads
    const char pre_vs[64] = "SENTINEL_VS_PRECAPTURE_FORBIDDEN_987654321";
    const char pre_ps[64] = "SENTINEL_PS_PRECAPTURE_FORBIDDEN_123456789";
    const float pre_cf[4] = {1337.25f, -9999.5f, 424242.0f, 3.141592f};
    const int pre_ci[4] = {0x1337BEEF, 0x2468ACE0, 0x3579BDF1, -777777};
    const BOOL pre_cb[16] = {1, 0, 1, 1, 0, 0, 1, 0, 1, 1, 1, 0, 0, 1, 0, 1};

    // In-capture (ACTIVE capturing_ == true) distinct forbidden payloads!
    const char act_vs[64] = "SENTINEL_VS_IN_CAPTURE_FORBIDDEN_ALPHA";
    const char act_ps[64] = "SENTINEL_PS_IN_CAPTURE_FORBIDDEN_OMEGA";
    const float act_cf[4] = {91827.125f, -65432.75f, 112233.5f, -77889.25f};
    const int act_ci[4] = {0x55AA33CC, 0x66BB44DD, 0x77CC55EE, 0x11223344};
    const BOOL act_cb[16] = {0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 1, 0, 0, 1, 0};

    IDirect3DVertexShader9* vs0 = nullptr;
    IDirect3DPixelShader9* ps0 = nullptr;
    IDirect3DTexture9* tex0 = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexShader(reinterpret_cast<const DWORD*>(pre_vs), &vs0)));
    CHECK(SUCCEEDED(proxy->CreatePixelShader(reinterpret_cast<const DWORD*>(pre_ps), &ps0)));
    CHECK(SUCCEEDED(proxy->SetVertexShader(vs0)));
    CHECK(SUCCEEDED(proxy->SetPixelShader(ps0)));
    CHECK(SUCCEEDED(proxy->SetVertexShaderConstantF(0, pre_cf, 1)));
    CHECK(SUCCEEDED(proxy->SetVertexShaderConstantI(0, pre_ci, 1)));
    CHECK(SUCCEEDED(proxy->SetVertexShaderConstantB(0, pre_cb, 16)));
    CHECK(SUCCEEDED(proxy->SetPixelShaderConstantF(0, pre_cf, 1)));
    CHECK(SUCCEEDED(proxy->SetPixelShaderConstantI(0, pre_ci, 1)));
    CHECK(SUCCEEDED(proxy->SetPixelShaderConstantB(0, pre_cb, 16)));
    CHECK(SUCCEEDED(proxy->CreateTexture(64, 64, 1, 0, D3DFMT_A8R8G8B8, D3DPOOL_MANAGED, &tex0, nullptr)));
    CHECK(SUCCEEDED(proxy->SetTexture(0, tex0)));

    // Dense leaf VB with forbidden prefix/suffix sentinels surrounding 4 valid vertices at offset 1024.
    IDirect3DVertexBuffer9* vb = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(4096, 0, 0, D3DPOOL_MANAGED, &vb, nullptr)));
    void* p = nullptr;
    CHECK(SUCCEEDED(vb->Lock(0, 4096, &p, 0)));
    std::memset(p, 0, 4096);
    const char prefix_sentinel[] = "UNRELATED_PREFIX_SENTINEL_MUST_NOT_LEAK";
    const char suffix_sentinel[] = "UNRELATED_SUFFIX_SENTINEL_MUST_NOT_LEAK";
    std::memcpy(static_cast<uint8_t*>(p) + 64, prefix_sentinel, sizeof(prefix_sentinel));
    std::memcpy(static_cast<uint8_t*>(p) + 2048, suffix_sentinel, sizeof(suffix_sentinel));
    CHECK(SUCCEEDED(vb->Unlock()));
    write_leaf_quad(vb, 1024, 150.0f, 0);

    // Sparse VB (110 vertices * 48B) with valid triangles at [0..2] and [100..102]
    // and an INTERIOR sentinel at vertex 50 (plus extreme coordinates 99999.0f).
    IDirect3DVertexBuffer9* sparse_vb = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(110 * sizeof(LeafVert48), 0, 0, D3DPOOL_MANAGED, &sparse_vb, nullptr)));
    CHECK(SUCCEEDED(sparse_vb->Lock(0, 110 * sizeof(LeafVert48), &p, 0)));
    std::memset(p, 0, 110 * sizeof(LeafVert48));
    auto* sv = static_cast<LeafVert48*>(p);
    sv[0] = {0.0f, 0.0f, 10.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f, 0, 0, 0, 0};
    sv[1] = {20.0f, 0.0f, 10.0f, 0.0f, 0.0f, 1.0f, 1.0f, 0.0f, 0, 0, 0, 0};
    sv[2] = {0.0f, 20.0f, 10.0f, 0.0f, 0.0f, 1.0f, 0.0f, 1.0f, 0, 0, 0, 0};
    // Interior hole at vertex 50 (MUST NEVER REACH DISK!)
    const char interior_sentinel[] = "UNRELATED_INTERIOR_SENTINEL_MUST_NOT_LEAK";
    sv[50] = {99999.0f, 99999.0f, 99999.0f, 0.0f, 0.0f, -1.0f, 0.0f, 0.0f, 0, 0, 0, 0};
    std::memcpy(reinterpret_cast<uint8_t*>(&sv[51]), interior_sentinel, sizeof(interior_sentinel));
    sv[100] = {0.0f, 0.0f, 50.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f, 0, 0, 0, 0};
    sv[101] = {30.0f, 0.0f, 50.0f, 0.0f, 0.0f, 1.0f, 1.0f, 0.0f, 0, 0, 0, 0};
    sv[102] = {0.0f, 30.0f, 50.0f, 0.0f, 0.0f, 1.0f, 0.0f, 1.0f, 0, 0, 0, 0};
    CHECK(SUCCEEDED(sparse_vb->Unlock()));

    IDirect3DIndexBuffer9* ib = nullptr;
    CHECK(SUCCEEDED(proxy->CreateIndexBuffer(24, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &ib, nullptr)));
    CHECK(SUCCEEDED(ib->Lock(0, 24, &p, 0)));
    uint16_t raw_idx[12] = {99, 99, 10, 11, 12, 10, 12, 13, 99, 99, 99, 99};
    std::memcpy(p, raw_idx, sizeof(raw_idx));
    CHECK(SUCCEEDED(ib->Unlock()));

    IDirect3DIndexBuffer9* sparse_ib = nullptr;
    CHECK(SUCCEEDED(proxy->CreateIndexBuffer(12, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &sparse_ib, nullptr)));
    CHECK(SUCCEEDED(sparse_ib->Lock(0, 12, &p, 0)));
    uint16_t s_idx[6] = {0, 1, 2, 100, 101, 102};
    std::memcpy(p, s_idx, sizeof(s_idx));
    CHECK(SUCCEEDED(sparse_ib->Unlock()));

    // Partial-declaration 48B VB with ONLY POSITION0@0 (12B) declared and a forbidden
    // sentinel occupying bytes 12..47 of EVERY referenced vertex (R3-02).
    const char padding_sentinel[] = "UNDECLARED_PADDING_SENTINEL_XYZ1234";
    static_assert(sizeof(padding_sentinel) == 36, "fills bytes 12..47");
    IDirect3DVertexBuffer9* pad_vb = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(4 * 48, 0, 0, D3DPOOL_MANAGED, &pad_vb, nullptr)));
    CHECK(SUCCEEDED(pad_vb->Lock(0, 4 * 48, &p, 0)));
    for (int i = 0; i < 4; ++i) {
        uint8_t* dst = static_cast<uint8_t*>(p) + i * 48;
        float pos[3] = {static_cast<float>(i) * 5.0f, 1.0f, static_cast<float>(i) * 10.0f};
        std::memcpy(dst, pos, 12);
        std::memcpy(dst + 12, padding_sentinel, 36);
    }
    CHECK(SUCCEEDED(pad_vb->Unlock()));

    IDirect3DVertexDeclaration9* decl = nullptr;
    IDirect3DVertexDeclaration9* pos_only_decl = nullptr;
    IDirect3DVertexDeclaration9* bad_decl = nullptr;
    IDirect3DVertexDeclaration9* dup_decl = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDecl48, &decl)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kPosOnlyDecl48, &pos_only_decl)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kMultiStreamDecl, &bad_decl)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDupSemanticDecl, &dup_decl)));

    // Frame 0 -> Present -> starts capturing frame 1!
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));

    // Submit distinct forbidden shaders, ALL F/I/B constants, and textures DURING ACTIVE CAPTURE!
    IDirect3DVertexShader9* vs1 = nullptr;
    IDirect3DPixelShader9* ps1 = nullptr;
    IDirect3DTexture9* tex1 = nullptr;
    fake->next_tex_sentinel = "SENTINEL_TEXTURE_IN_CAPTURE_FORBIDDEN";
    CHECK(SUCCEEDED(proxy->CreateVertexShader(reinterpret_cast<const DWORD*>(act_vs), &vs1)));
    CHECK(SUCCEEDED(proxy->CreatePixelShader(reinterpret_cast<const DWORD*>(act_ps), &ps1)));
    CHECK(SUCCEEDED(proxy->SetVertexShader(vs1)));
    CHECK(SUCCEEDED(proxy->SetPixelShader(ps1)));
    CHECK(SUCCEEDED(proxy->SetVertexShaderConstantF(0, act_cf, 1)));
    CHECK(SUCCEEDED(proxy->SetVertexShaderConstantI(0, act_ci, 1)));
    CHECK(SUCCEEDED(proxy->SetVertexShaderConstantB(0, act_cb, 16)));
    CHECK(SUCCEEDED(proxy->SetPixelShaderConstantF(0, act_cf, 1)));
    CHECK(SUCCEEDED(proxy->SetPixelShaderConstantI(0, act_ci, 1)));
    CHECK(SUCCEEDED(proxy->SetPixelShaderConstantB(0, act_cb, 16)));
    CHECK(SUCCEEDED(proxy->CreateTexture(32, 32, 1, 0, D3DFMT_A8R8G8B8, D3DPOOL_MANAGED, &tex1, nullptr)));
    CHECK(SUCCEEDED(proxy->SetTexture(0, tex1)));
    CHECK(fake->vs_creates == 2 && fake->ps_creates == 2 && fake->vs_consts == 6 &&
          fake->ps_consts == 6 && fake->tex_creates == 2 && fake->tex_sets == 2);

    // 7 Rejected draws:
    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl)));
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb, 1024, 36)));
    CHECK(SUCCEEDED(proxy->SetIndices(ib)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -10, 10, 4, 2, 2)));  // 1) bad stride

    CHECK(SUCCEEDED(proxy->SetFVF(D3DFVF_XYZ)));
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb, 1024, 48)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -10, 10, 4, 2, 2)));  // 2) FVF-only

    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_LINELIST, -10, 10, 4, 2, 2)));      // 3) bad topology

    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(bad_decl)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -10, 10, 4, 2, 2)));  // 4) multi-stream

    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(dup_decl)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -10, 10, 4, 2, 2)));  // 5) dup semantic

    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -10, 10, 3, 2, 2)));  // 6) idx >= min+num

    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -20, 10, 4, 2, 2)));  // 7) negative resolved idx

    // Accepted Draw #0: dense 48B leaf quad with signed BaseVertexIndex = -10, MinVertexIndex = 10, startIndex = 2
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, -10, 10, 4, 2, 2)));

    // Accepted Draw #1: SPARSE 48B draw using indices {0,1,2, 100,101,102} (interior sentinel at 50/51 MUST NOT LEAK!)
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, sparse_vb, 0, 48)));
    CHECK(SUCCEEDED(proxy->SetIndices(sparse_ib)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, 0, 0, 103, 0, 2)));

    // Accepted Draw #2: partial-declaration 48B draw (POSITION0@0 ONLY; bytes 12..47 MUST be zeroed, sentinel MUST NOT LEAK!)
    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(pos_only_decl)));
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, pad_vb, 0, 48)));
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));

    // Finish frame 1 capture.
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    std::string run_dir = proxy->last_run_dir();
    CHECK(!run_dir.empty());

    // Build complete sentinel table covering ALL pre-capture AND in-capture words/payloads.
    std::vector<SentinelSpec> sentinels = {
        {pre_vs, std::strlen(pre_vs), "pre_vs"},
        {pre_ps, std::strlen(pre_ps), "pre_ps"},
        {act_vs, std::strlen(act_vs), "act_vs"},
        {act_ps, std::strlen(act_ps), "act_ps"},
        {"SENTINEL_TEXTURE_PRECAPTURE_FORBIDDEN", 37, "pre_tex"},
        {"SENTINEL_TEXTURE_IN_CAPTURE_FORBIDDEN", 37, "act_tex"},
        {prefix_sentinel, sizeof(prefix_sentinel) - 1, "prefix_sentinel"},
        {suffix_sentinel, sizeof(suffix_sentinel) - 1, "suffix_sentinel"},
        {interior_sentinel, sizeof(interior_sentinel) - 1, "interior_sentinel"},
        {padding_sentinel, sizeof(padding_sentinel) - 1, "padding_sentinel"},
        {pre_cb, sizeof(pre_cb), "pre_cb"},
        {act_cb, sizeof(act_cb), "act_cb"},
    };
    for (int k = 0; k < 4; ++k) {
        sentinels.push_back({&pre_cf[k], sizeof(float), "pre_cf"});
        sentinels.push_back({&act_cf[k], sizeof(float), "act_cf"});
        sentinels.push_back({&pre_ci[k], sizeof(int), "pre_ci"});
        sentinels.push_back({&act_ci[k], sizeof(int), "act_ci"});
    }

    // Scan ENTIRE out_dir (not just run_dir) and assert ZERO forbidden sentinels exist!
    std::string hit;
    CHECK(!tree_contains_any_sentinel(out_dir, sentinels, &hit));

    // Negative self-test control: prove scanner catches deliberately injected sentinels in a separate temp dir.
    {
        std::string neg_dir = make_exclusive_temp_dir("neg_ctrl");
        for (const auto& s : sentinels) {
            std::string fpath = neg_dir + "\\injected.bin";
            CHECK(d3d9_geom::write_binary_file(fpath, static_cast<const uint8_t*>(s.ptr), s.len));
            std::string neg_hit;
            CHECK(tree_contains_any_sentinel(neg_dir, {s}, &neg_hit));
            DeleteFileA(fpath.c_str());
        }
        delete_owned_tree(neg_dir);
    }

    // Verify exact persisted file sizes:
    // - 192B dense leaf quad (full 48B decl)
    // - 288B compacted sparse mesh (6 verts, interior excluded)
    // - 192B partial-decl mesh (4 verts, ONLY bytes 0..11 copied, bytes 12..47 strictly 0x00!)
    auto files = list_files_recursive(run_dir);
    bool found_done = false, found_leaf_192 = false, found_padded_192 = false, found_288 = false;
    int ib_count = 0;
    for (const auto& f : files) {
        std::string content = read_file_bytes(f);
        if (f.find("done.flag") != std::string::npos) {
            found_done = true;
            CHECK(content == "d3d9_geom/2 ok\n");
        }
        if (f.find("\\vb_") != std::string::npos) {
            if (content.size() == 4 * sizeof(LeafVert48)) {
                float x0 = 0.0f;
                std::memcpy(&x0, content.data(), 4);
                if (x0 == 10.0f) {
                    found_leaf_192 = true;
                } else {
                    // Partial-decl VB: verify POSITION0 matches and bytes 12..47 of every vertex are 0x00!
                    for (int vi = 0; vi < 4; ++vi) {
                        float pos[3] = {};
                        std::memcpy(pos, content.data() + vi * 48, 12);
                        CHECK(pos[0] == static_cast<float>(vi) * 5.0f);
                        CHECK(pos[1] == 1.0f);
                        CHECK(pos[2] == static_cast<float>(vi) * 10.0f);
                        for (int b = 12; b < 48; ++b) {
                            CHECK(static_cast<uint8_t>(content[vi * 48 + b]) == 0u);
                        }
                    }
                    found_padded_192 = true;
                }
            } else if (content.size() == 6 * sizeof(LeafVert48)) {
                found_288 = true;
            } else {
                CHECK(false && "Unexpected VB slice size (interior vertices leaked!)");
            }
        }
        if (f.find("\\ib_") != std::string::npos) {
            ++ib_count;
            CHECK(content.size() == 6 * sizeof(uint16_t));
        }
    }
    CHECK(found_done && found_leaf_192 && found_padded_192 && found_288 && ib_count == 2);
    std::string meta = read_file_bytes(run_dir + "\\meta.json");
    CHECK(meta.find("\"complete\":true") != std::string::npos);
    CHECK(meta.find("\"draws_recorded\":3") != std::string::npos);
    CHECK(meta.find("\"draws_rejected\":7") != std::string::npos);
    std::string draws = read_file_bytes(run_dir + "\\draws.jsonl");
    CHECK(draws.find("\"vb_compacted\":false") != std::string::npos);
    CHECK(draws.find("\"vb_compacted\":true") != std::string::npos);
    CHECK(draws.find("\"ib_remapped\":true") != std::string::npos);

    vs0->Release(); ps0->Release(); tex0->Release();
    vs1->Release(); ps1->Release(); tex1->Release();
    vb->Release(); sparse_vb->Release(); pad_vb->Release(); ib->Release(); sparse_ib->Release();
    decl->Release(); pos_only_decl->Release(); bad_decl->Release(); dup_decl->Release();
    D3DPRESENT_PARAMETERS pp{};
    CHECK(SUCCEEDED(proxy->Reset(&pp)));
    CHECK(fake->live_vbs.load() == 0 && fake->live_ibs.load() == 0 && fake->live_decls.load() == 0);
    proxy->Release();
    fake->Release();
    if (owned) {
        delete_owned_tree(out_dir);
    }
}

// ---------------------------------------------------------------------------
// Test 2: H2 + R2-11 Dynamic buffer generations, D3DLOCK_DISCARD,
//         ProcessVertices invalidation, and 32-bit shadow memory cap.
// ---------------------------------------------------------------------------
static void test_dynamic_generations_discard_and_shadow_budget() {
    std::string out_dir = make_exclusive_temp_dir("dynamic");
    d3d9_geom::g_cfg = d3d9_geom::Config{};
    d3d9_geom::g_cfg.out_dir = out_dir;
    d3d9_geom::g_cfg.capture_frame = 1;
    d3d9_geom::g_cfg.allowed_strides = {48};
    d3d9_geom::g_cfg.require_decl = true;

    auto* fake = new FakeDevice();
    fake->AddRef();
    auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);
    IDirect3DVertexBuffer9* vb = nullptr;
    IDirect3DVertexDeclaration9* decl = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(8 * sizeof(LeafVert48), D3DUSAGE_DYNAMIC, 0, D3DPOOL_DEFAULT, &vb, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDecl48, &decl)));
    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl)));
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb, 0, 48)));

    write_leaf_quad(vb, 0, 100.0f, 0);
    write_leaf_quad(vb, 4 * sizeof(LeafVert48), 100.0f, 0);

    // Oversized VB under a tight shadow budget MUST NOT throw and MUST fail closed during capture!
    d3d9_geom::g_cfg.max_shadow_bytes = d3d9_geom::g_total_shadow_bytes.load() + 64;
    IDirect3DVertexBuffer9* capped_vb = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(4096, 0, 0, D3DPOOL_MANAGED, &capped_vb, nullptr)));
    write_leaf_quad(capped_vb, 0, 500.0f, 0);
    d3d9_geom::g_cfg.max_shadow_bytes = d3d9_geom::kDefaultMaxShadowBytes;

    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // Start frame 1

    // Draw #0: DP TRIANGLESTRIP (2 tris = 4 verts) at gen 2, z = 100.0
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));

    // DISCARD + rewrite ONLY verts 0..3 with z = 250.0 (verts 4..7 invalidated!)
    write_leaf_quad(vb, 0, 250.0f, D3DLOCK_DISCARD);
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));  // Draw #1: ACCEPTED (z=250.0)
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 4, 2)));  // REJECTED (invalidated)

    // ProcessVertices invalidates destination VB -> REJECTED!
    CHECK(SUCCEEDED(proxy->ProcessVertices(0, 0, 4, vb, decl, 0)));
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));  // REJECTED (ProcessVertices)

    // Untracked over-budget VB -> REJECTED!
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, capped_vb, 0, 48)));
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));  // REJECTED (over shadow budget)

    // R3-07: Separate transient scratch budget caps Unlock staging AND aggregate indexed-draw scratch!
    IDirect3DVertexBuffer9* scratch_vb = nullptr;
    IDirect3DIndexBuffer9* scratch_ib = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(4 * sizeof(LeafVert48), 0, 0, D3DPOOL_MANAGED, &scratch_vb, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateIndexBuffer(24, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &scratch_ib, nullptr)));
    // Populate under normal scratch cap first.
    write_leaf_quad(scratch_vb, 0, 400.0f, 0);
    void* sp = nullptr;
    CHECK(SUCCEEDED(scratch_ib->Lock(0, 24, &sp, 0)));
    uint16_t sidx[12] = {0, 1, 2, 0, 2, 3, 0, 1, 2, 0, 2, 3};
    std::memcpy(sp, sidx, sizeof(sidx));
    CHECK(SUCCEEDED(scratch_ib->Unlock()));

    // Tighten max_scratch_bytes = 256 -> indexed draw needs 12*(8+8+4)+192 = 432B > 256B -> REJECTED!
    d3d9_geom::g_cfg.max_scratch_bytes = 256;
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, scratch_vb, 0, 48)));
    CHECK(SUCCEEDED(proxy->SetIndices(scratch_ib)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, 0, 0, 4, 0, 4)));  // REJECTED (over scratch cap)

    // Unlock staging > max_scratch_bytes (192B > 128B) -> invalidates scratch_vb cleanly without allocating!
    d3d9_geom::g_cfg.max_scratch_bytes = 128;
    write_leaf_quad(scratch_vb, 0, 450.0f, 0);
    d3d9_geom::g_cfg.max_scratch_bytes = d3d9_geom::kDefaultMaxScratchBytes;
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));  // REJECTED (invalidated by oversized Unlock)

    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // Stop frame 1
    std::string run_dir = proxy->last_run_dir();
    std::string meta = read_file_bytes(run_dir + "\\meta.json");
    CHECK(meta.find("\"draws_recorded\":2") != std::string::npos);
    CHECK(meta.find("\"draws_rejected\":5") != std::string::npos);
    CHECK(meta.find("\"vbs_written\":2") != std::string::npos);

    bool saw_100 = false, saw_250 = false;
    for (const auto& f : list_files_recursive(run_dir)) {
        if (f.find("\\vb_") != std::string::npos) {
            std::string raw = read_file_bytes(f);
            CHECK(raw.size() == 4 * sizeof(LeafVert48));
            LeafVert48 v0{};
            std::memcpy(&v0, raw.data(), sizeof(v0));
            if (v0.z == 100.0f) saw_100 = true;
            if (v0.z == 250.0f) saw_250 = true;
        }
    }
    CHECK(saw_100 && saw_250);

    vb->Release(); capped_vb->Release(); scratch_vb->Release(); scratch_ib->Release(); decl->Release();
    D3DPRESENT_PARAMETERS pp{};
    CHECK(SUCCEEDED(proxy->Reset(&pp)));
    CHECK(fake->live_vbs.load() == 0 && fake->live_ibs.load() == 0 && fake->live_decls.load() == 0);
    CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
    proxy->Release();
    fake->Release();
    delete_owned_tree(out_dir);
}

// ---------------------------------------------------------------------------
// Test 3: R2-03 COM lifetime (device-before-child release + StateBlock-only
//         retained resources surviving caller Release + Apply + UP resets).
// ---------------------------------------------------------------------------
static void test_com_ownership_stateblock_and_device_before_child_release() {
    std::string out_dir = make_exclusive_temp_dir("com_state");
    d3d9_geom::g_cfg = d3d9_geom::Config{};
    d3d9_geom::g_cfg.out_dir = out_dir;
    d3d9_geom::g_cfg.capture_frame = 1;
    d3d9_geom::g_cfg.allowed_strides = {48};
    d3d9_geom::g_cfg.require_decl = true;

    auto* fake = new FakeDevice();
    fake->AddRef();
    auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);

    IDirect3DVertexBuffer9* vb1 = nullptr;
    IDirect3DVertexBuffer9* vb_sb_only = nullptr;
    IDirect3DVertexBuffer9* vb_s1_a = nullptr;
    IDirect3DVertexBuffer9* vb_s1_b = nullptr;
    IDirect3DIndexBuffer9* ib = nullptr;
    IDirect3DVertexDeclaration9* decl = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(4 * sizeof(LeafVert48), 0, 0, D3DPOOL_MANAGED, &vb1, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(4 * sizeof(LeafVert48), 0, 0, D3DPOOL_MANAGED, &vb_sb_only, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(256, 0, 0, D3DPOOL_MANAGED, &vb_s1_a, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(256, 0, 0, D3DPOOL_MANAGED, &vb_s1_b, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateIndexBuffer(12, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &ib, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDecl48, &decl)));

    write_leaf_quad(vb1, 0, 111.0f, 0);
    write_leaf_quad(vb_sb_only, 0, 333.0f, 0);
    void* p = nullptr;
    CHECK(SUCCEEDED(ib->Lock(0, 12, &p, 0)));
    uint16_t idx[6] = {0, 1, 2, 0, 2, 3};
    std::memcpy(p, idx, sizeof(idx));
    CHECK(SUCCEEDED(ib->Unlock()));

    // Bind vb1 on stream 0 and vb_s1_a on stream 1, then drop caller refs — device retains them cleanly.
    IDirect3DVertexBuffer9* expected_s1_a = vb_s1_a;
    IDirect3DVertexBuffer9* expected_s1_b = vb_s1_b;
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb1, 0, 48)));
    CHECK(SUCCEEDED(proxy->SetStreamSource(1, vb_s1_a, 16, 32)));
    CHECK(SUCCEEDED(proxy->SetIndices(ib)));
    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl)));
    vb1->Release();
    vb_s1_a->Release();
    ib->Release();
    decl->Release();

    // Record a StateBlock referencing vb_sb_only (stream 0) AND vb_s1_b (stream 1), then drop caller's LAST refs!
    // StateBlockProxy MUST keep BOTH wrappers alive and reconcile BOTH streams on Apply() (R3-05)!
    IDirect3DStateBlock9* sb = nullptr;
    CHECK(SUCCEEDED(proxy->BeginStateBlock()));
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb_sb_only, 0, 48)));
    CHECK(SUCCEEDED(proxy->SetStreamSource(1, vb_s1_b, 64, 40)));
    CHECK(SUCCEEDED(proxy->EndStateBlock(&sb)));
    CHECK(sb != nullptr);
    vb_sb_only->Release();
    vb_s1_b->Release();
    CHECK(fake->live_vbs.load() == 4);

    // Before Apply(), stream 1 getter returns vb_s1_a (offset 16, stride 32).
    {
        IDirect3DVertexBuffer9* got_s1 = nullptr;
        UINT got_off = 0, got_stride = 0;
        CHECK(SUCCEEDED(proxy->GetStreamSource(1, &got_s1, &got_off, &got_stride)));
        CHECK(got_s1 == expected_s1_a && got_off == 16 && got_stride == 32);
        got_s1->Release();
    }

    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // Start frame 1

    // Draw #0 before Apply(): captures vb1 (z = 111.0).
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, 0, 0, 4, 0, 2)));

    // Apply StateBlock -> reconciles stream 0 (vb_sb_only) AND stream 1 (vb_s1_b, off=64, stride=40)!
    CHECK(SUCCEEDED(sb->Apply()));
    {
        IDirect3DVertexBuffer9* got_s1 = nullptr;
        UINT got_off = 0, got_stride = 0;
        CHECK(SUCCEEDED(proxy->GetStreamSource(1, &got_s1, &got_off, &got_stride)));
        CHECK(got_s1 == expected_s1_b && got_off == 64 && got_stride == 40);
        got_s1->Release();
    }
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, 0, 0, 4, 0, 2)));

    // DrawIndexedPrimitiveUP resets stream 0 and indices -> subsequent DIP rejected.
    LeafVert48 dummy_up[3]{};
    uint16_t dummy_idx[3] = {0, 1, 2};
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitiveUP(D3DPT_TRIANGLELIST, 0, 3, 1, dummy_idx, D3DFMT_INDEX16, dummy_up, 48)));
    CHECK(SUCCEEDED(proxy->DrawIndexedPrimitive(D3DPT_TRIANGLELIST, 0, 0, 4, 0, 2)));

    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // Stop frame 1
    std::string run_dir = proxy->last_run_dir();
    std::string meta = read_file_bytes(run_dir + "\\meta.json");
    CHECK(meta.find("\"draws_recorded\":2") != std::string::npos);
    CHECK(meta.find("\"draws_rejected\":1") != std::string::npos);

    bool saw_111 = false, saw_333 = false;
    for (const auto& f : list_files_recursive(run_dir)) {
        if (f.find("\\vb_") != std::string::npos) {
            std::string raw = read_file_bytes(f);
            LeafVert48 v0{};
            std::memcpy(&v0, raw.data(), sizeof(v0));
            if (v0.z == 111.0f) saw_111 = true;
            if (v0.z == 333.0f) saw_333 = true;
        }
    }
    CHECK(saw_111 && saw_333);

    // Also test child outliving DeviceProxy (R2-03): create fresh child refs, Release proxy FIRST!
    IDirect3DVertexBuffer9* surv_vb = nullptr;
    IDirect3DIndexBuffer9* surv_ib = nullptr;
    IDirect3DVertexDeclaration9* surv_decl = nullptr;
    IDirect3DStateBlock9* surv_sb = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(64, 0, 0, D3DPOOL_MANAGED, &surv_vb, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateIndexBuffer(16, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &surv_ib, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDecl48, &surv_decl)));
    CHECK(SUCCEEDED(proxy->CreateStateBlock(D3DSBT_ALL, &surv_sb)));

    sb->Release();
    D3DPRESENT_PARAMETERS pp{};
    CHECK(SUCCEEDED(proxy->Reset(&pp)));
    // Destroy DeviceProxy while surv_vb / surv_ib / surv_decl / surv_sb are still alive!
    proxy->Release();

    // Calling GetDevice / Apply / Capture on surviving children MUST NOT crash or use-after-free!
    IDirect3DDevice9* dev_out = nullptr;
    CHECK(FAILED(surv_vb->GetDevice(&dev_out)) && dev_out == nullptr);
    CHECK(FAILED(surv_ib->GetDevice(&dev_out)) && dev_out == nullptr);
    CHECK(FAILED(surv_decl->GetDevice(&dev_out)) && dev_out == nullptr);
    CHECK(FAILED(surv_sb->GetDevice(&dev_out)) && dev_out == nullptr);
    CHECK(SUCCEEDED(surv_sb->Capture()));
    CHECK(SUCCEEDED(surv_sb->Apply()));

    surv_sb->Release();
    surv_decl->Release();
    surv_ib->Release();
    surv_vb->Release();
    CHECK(fake->live_vbs.load() == 0 && fake->live_ibs.load() == 0 && fake->live_decls.load() == 0);
    CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
    fake->Release();
    delete_owned_tree(out_dir);
}

// ---------------------------------------------------------------------------
// Test 4: R2-02 + R2-08 Fail-closed config, repo/junction exclusion, trigger
//         preservation on invalid config, failed Present -> incomplete.flag,
//         and unique run_* directories.
// ---------------------------------------------------------------------------
static void test_fail_closed_paths_repo_junction_and_failed_present() {
    SetEnvironmentVariableA("TES4_D3D9_GEOM_OUT", nullptr);
    SetEnvironmentVariableA("TES4_D3D9_GEOM_ALLOWED_STRIDES", nullptr);
    SetEnvironmentVariableA("TES4_D3D9_GEOM_REQUIRE_DECL", nullptr);
    d3d9_geom::load_config();
    CHECK(d3d9_geom::g_cfg.out_dir.empty());
    CHECK(d3d9_geom::g_cfg.allowed_strides.empty());
    CHECK(d3d9_geom::g_cfg.require_decl);

    SetEnvironmentVariableA("TES4_D3D9_GEOM_ALLOWED_STRIDES", "48,72");
    d3d9_geom::load_config();
    CHECK(d3d9_geom::g_cfg.allowed_strides.size() == 2);
    SetEnvironmentVariableA("TES4_D3D9_GEOM_ALLOWED_STRIDES", nullptr);

    // Basic invalid paths
    CHECK(!d3d9_geom::validate_out_dir(""));
    CHECK(!d3d9_geom::validate_out_dir("relative\\dir"));
    CHECK(!d3d9_geom::validate_out_dir("C:\\"));
    CHECK(!d3d9_geom::validate_out_dir("C:\\temp\\..\\escape"));
    CHECK(!d3d9_geom::validate_out_dir("C:\\temp\\.\\sub"));
    std::string exe_dir = d3d9_geom::module_dir(nullptr);
    CHECK(!exe_dir.empty());
    CHECK(!d3d9_geom::validate_out_dir(exe_dir));
    CHECK(!d3d9_geom::validate_out_dir(exe_dir + "\\sub"));

    // Repository exclusion (.git marker AND junction alias pointing into repo!)
    std::string sandbox = make_exclusive_temp_dir("repo_check");
    std::string fake_repo = sandbox + "\\my_repo";
    std::string fake_repo_sub = fake_repo + "\\nested\\out";
    CHECK(d3d9_geom::ensure_dir_recursive(fake_repo + "\\.git"));
    CHECK(d3d9_geom::ensure_dir_recursive(fake_repo_sub));
    CHECK(!d3d9_geom::validate_out_dir(fake_repo));
    CHECK(!d3d9_geom::validate_out_dir(fake_repo_sub));
    CHECK(!d3d9_geom::validate_out_dir(fake_repo + "\\brand_new_child"));

    // Junction pointing into fake_repo MUST be created and rejected by canonical path check!
    std::string junc_path = sandbox + "\\alias_to_repo";
    std::string mk_cmd = "cmd /c mklink /J \"" + junc_path + "\" \"" + fake_repo + "\" >nul 2>nul";
    CHECK(std::system(mk_cmd.c_str()) == 0);
    CHECK(!d3d9_geom::validate_out_dir(junc_path));
    CHECK(!d3d9_geom::validate_out_dir(junc_path + "\\nested\\out"));
    // Also verify delete_owned_tree removes the junction WITHOUT touching target contents!
    delete_owned_tree(junc_path);
    CHECK(d3d9_geom::path_exists(fake_repo + "\\.git"));
    std::printf("JUNCTION_REPARSE_CHECK=EXECUTED\n");

    // Empty allowed_strides OR require_decl=false MUST refuse to start AND preserve capture.trigger!
    std::string out_dir = make_exclusive_temp_dir("empty_strides");
    d3d9_geom::g_cfg = d3d9_geom::Config{};
    d3d9_geom::g_cfg.out_dir = out_dir;
    d3d9_geom::g_cfg.capture_frame = 0;
    d3d9_geom::g_cfg.allowed_strides = {};
    auto* fake = new FakeDevice();
    auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);
    std::string trig = out_dir + "\\capture.trigger";
    CHECK(d3d9_geom::write_text_file(trig, "1\n"));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    CHECK(d3d9_geom::path_exists(trig));          // Trigger NOT consumed on empty strides!
    CHECK(proxy->last_run_dir().empty());         // NO run directory created!

    // require_decl=false must ALSO fail closed (consistent with analyze_geom requiring decl)!
    d3d9_geom::g_cfg.allowed_strides = {48};
    d3d9_geom::g_cfg.require_decl = false;
    CHECK(!d3d9_geom::validate_capture_config());
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    CHECK(d3d9_geom::path_exists(trig));
    CHECK(proxy->last_run_dir().empty());
    d3d9_geom::g_cfg.require_decl = true;

    // Valid allowed_strides -> two triggers create two DISTINCT complete run_* dirs.
    d3d9_geom::g_cfg.allowed_strides = {48};
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    std::string run1 = proxy->last_run_dir();
    CHECK(!run1.empty() && d3d9_geom::path_exists(run1 + "\\done.flag"));

    CHECK(d3d9_geom::write_text_file(trig, "1\n"));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
    std::string run2 = proxy->last_run_dir();
    CHECK(!run2.empty() && run1 != run2 && d3d9_geom::path_exists(run2 + "\\done.flag"));

    // Failed Present (D3DERR_DEVICELOST) during active capture -> incomplete.flag, NO done.flag!
    CHECK(d3d9_geom::write_text_file(trig, "1\n"));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // starts capture
    fake->fail_next_present = true;
    CHECK(FAILED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));     // fails Present -> abort capture!
    std::string run3 = proxy->last_run_dir();
    CHECK(!run3.empty() && run3 != run2);
    CHECK(d3d9_geom::path_exists(run3 + "\\incomplete.flag"));
    CHECK(!d3d9_geom::path_exists(run3 + "\\done.flag"));
    std::string m3 = read_file_bytes(run3 + "\\meta.json");
    CHECK(m3.find("\"complete\":false") != std::string::npos);

    proxy->Release();
    delete_owned_tree(out_dir);
    delete_owned_tree(sandbox);
}

// ---------------------------------------------------------------------------
// Test 5: R4-01 Dense stride-dependent masking identity collision test
//         Same VB, same gen, same POSITION0@0 decl, same offset 0, same 288B
//         output length drawn at BOTH stride=48 (6 verts) and stride=72 (4 verts)
//         MUST emit two distinct files with distinct masked bytes!
// ---------------------------------------------------------------------------
static void test_dense_stride_dedup_collision(const std::string& emit_override) {
    bool owned = emit_override.empty();
    std::string out_dir = owned ? make_exclusive_temp_dir("stride_dedup") : emit_override;
    CHECK(d3d9_geom::ensure_dir_recursive(out_dir));
    d3d9_geom::g_cfg = d3d9_geom::Config{};
    d3d9_geom::g_cfg.out_dir = out_dir;
    d3d9_geom::g_cfg.capture_frame = 1;
    d3d9_geom::g_cfg.allowed_strides = {48, 72};
    d3d9_geom::g_cfg.min_vertices = 4;
    d3d9_geom::g_cfg.require_decl = true;

    auto* fake = new FakeDevice();
    fake->AddRef();
    auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);

    IDirect3DVertexBuffer9* shared_vb = nullptr;
    IDirect3DVertexDeclaration9* pos_decl = nullptr;
    CHECK(SUCCEEDED(proxy->CreateVertexBuffer(288, 0, 0, D3DPOOL_MANAGED, &shared_vb, nullptr)));
    CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kPosOnlyDecl48, &pos_decl)));

    // Fill every 4B slot with nonzero padding bytes first, then place distinct POSITION0
    // triplets at BOTH 48-byte offsets (0,48,96,144,192,240 -> z=0..50) AND 72-byte
    // offsets (0,72,144,216 -> z=100..400). Note offset 0 and 144 are shared while
    // offsets 48, 96, 192, 240 are padding in stride=72 and offsets 72, 216 are padding in stride=48!
    void* p = nullptr;
    CHECK(SUCCEEDED(shared_vb->Lock(0, 288, &p, 0)));
    std::memset(p, 0x5A, 288);
    auto* raw = static_cast<uint8_t*>(p);
    // Write 48B vertices 0..5 (z = 0, 10, 20, 30, 40, 50)
    for (int i = 0; i < 6; ++i) {
        float pos[3] = {static_cast<float>(i) * 4.0f, 1.0f, static_cast<float>(i) * 10.0f};
        std::memcpy(raw + i * 48, pos, 12);
    }
    // Write 72B non-overlapping vertices 1 (offset 72) and 3 (offset 216) with z=200 and z=300!
    // (72B vertex 0 is at offset 0 with z=0, vertex 2 is at offset 144 with z=30 -> height_z = 300.0!)
    float pos72_1[3] = {77.0f, 2.0f, 200.0f};
    float pos72_3[3] = {99.0f, 2.0f, 300.0f};
    std::memcpy(raw + 72, pos72_1, 12);
    std::memcpy(raw + 216, pos72_3, 12);
    CHECK(SUCCEEDED(shared_vb->Unlock()));

    CHECK(SUCCEEDED(proxy->SetVertexDeclaration(pos_decl)));
    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // Start frame 1

    // Draw A: stride 48, 6 vertices (4 strip tris) -> 288 bytes
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, shared_vb, 0, 48)));
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 4)));

    // Draw B: SAME VB, SAME gen, SAME decl, SAME offset 0, stride 72, 4 vertices (2 strip tris) -> 288 bytes!
    CHECK(SUCCEEDED(proxy->SetStreamSource(0, shared_vb, 0, 72)));
    CHECK(SUCCEEDED(proxy->DrawPrimitive(D3DPT_TRIANGLESTRIP, 0, 2)));

    CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));  // Stop frame 1

    std::string run_dir = proxy->last_run_dir();
    CHECK(!run_dir.empty());
    std::string meta = read_file_bytes(run_dir + "\\meta.json");
    CHECK(meta.find("\"complete\":true") != std::string::npos);
    CHECK(meta.find("\"draws_recorded\":2") != std::string::npos);
    CHECK(meta.find("\"vbs_written\":2") != std::string::npos);

    bool checked_s48 = false, checked_s72 = false;
    for (const auto& f : list_files_recursive(run_dir)) {
        if (f.find("_s48_") != std::string::npos) {
            std::string b = read_file_bytes(f);
            CHECK(b.size() == 288);
            for (int i = 0; i < 6; ++i) {
                float pos[3] = {};
                std::memcpy(pos, b.data() + i * 48, 12);
                CHECK(pos[0] == static_cast<float>(i) * 4.0f && pos[2] == static_cast<float>(i) * 10.0f);
                for (int k = 12; k < 48; ++k) {
                    CHECK(static_cast<uint8_t>(b[i * 48 + k]) == 0u);
                }
            }
            checked_s48 = true;
        } else if (f.find("_s72_") != std::string::npos) {
            std::string b = read_file_bytes(f);
            CHECK(b.size() == 288);
            const float expected_z[4] = {0.0f, 200.0f, 30.0f, 300.0f};
            for (int i = 0; i < 4; ++i) {
                float pos[3] = {};
                std::memcpy(pos, b.data() + i * 72, 12);
                CHECK(pos[2] == expected_z[i]);
                for (int k = 12; k < 72; ++k) {
                    CHECK(static_cast<uint8_t>(b[i * 72 + k]) == 0u);
                }
            }
            checked_s72 = true;
        }
    }
    CHECK(checked_s48 && checked_s72);

    shared_vb->Release();
    pos_decl->Release();
    D3DPRESENT_PARAMETERS pp{};
    CHECK(SUCCEEDED(proxy->Reset(&pp)));
    CHECK(fake->live_vbs.load() == 0 && fake->live_decls.load() == 0);
    CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
    proxy->Release();
    fake->Release();
    if (owned) {
        delete_owned_tree(out_dir);
    }
}

// ---------------------------------------------------------------------------
// Test 6: R4-02 + R4-03 Deterministic allocation-failure rollback, StateBlock
//         allocation compromise, and 32-bit BufferShadow::init() wraparound.
// ---------------------------------------------------------------------------
static void test_allocation_failure_and_32bit_shadow_overflow() {
    // R4-03: 0xF0000000 + 0x1E000000 = 0x10E000000 would wrap 32-bit size_t to 224 MiB (< 256 MiB)!
    {
        d3d9_geom::g_cfg = d3d9_geom::Config{};
        d3d9_geom::BufferShadow huge;
        huge.init(999, 0xF0000000u, 0, 0, D3DFMT_UNKNOWN, D3DPOOL_MANAGED);
        CHECK(!huge.tracked);
        CHECK(huge.accounted_bytes == 0);
        CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
    }

    // R4-02 Part A: Transactional map registration rolls back forward map on 2nd-insert throw!
    {
        auto* fake = new FakeDevice();
        fake->AddRef();
        auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);

        d3d9_geom::g_test_fail_second_map_insert.store(1);
        IDirect3DVertexBuffer9* vb = nullptr;
        CHECK(SUCCEEDED(proxy->CreateVertexBuffer(1024, 0, 0, D3DPOOL_MANAGED, &vb, nullptr)) && vb != nullptr);
        {
            std::lock_guard<std::mutex> lk(d3d9_geom::g_proxy_mtx);
            CHECK(d3d9_geom::g_vb_proxies.empty() && d3d9_geom::g_real_to_vb.empty());
        }
        CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
        vb->Release();

        d3d9_geom::g_test_fail_second_map_insert.store(1);
        IDirect3DIndexBuffer9* ib = nullptr;
        CHECK(SUCCEEDED(proxy->CreateIndexBuffer(128, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &ib, nullptr)) && ib != nullptr);
        {
            std::lock_guard<std::mutex> lk(d3d9_geom::g_proxy_mtx);
            CHECK(d3d9_geom::g_ib_proxies.empty() && d3d9_geom::g_real_to_ib.empty());
        }
        CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
        ib->Release();

        d3d9_geom::g_test_fail_second_map_insert.store(1);
        IDirect3DVertexDeclaration9* decl = nullptr;
        CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDecl48, &decl)) && decl != nullptr);
        {
            std::lock_guard<std::mutex> lk(d3d9_geom::g_proxy_mtx);
            CHECK(d3d9_geom::g_decl_proxies.empty() && d3d9_geom::g_real_to_decl.empty());
        }
        decl->Release();

        CHECK(fake->live_vbs.load() == 0 && fake->live_ibs.load() == 0 && fake->live_decls.load() == 0);
        proxy->Release();
        fake->Release();
    }

    // R4-02 Part B + R5-01: StateBlockProxy alloc failure aborts active capture, disables future
    // captures on that device, AND bypasses stale cached getters so GetStreamSource/GetIndices/
    // GetVertexDeclaration report the exact real bindings restored by raw StateBlock::Apply().
    for (int mode = 0; mode < 2; ++mode) {
        std::string out_dir = make_exclusive_temp_dir(mode == 0 ? "sb_create_oom" : "sb_end_oom");
        d3d9_geom::g_cfg = d3d9_geom::Config{};
        d3d9_geom::g_cfg.out_dir = out_dir;
        d3d9_geom::g_cfg.capture_frame = 1;
        d3d9_geom::g_cfg.allowed_strides = {48};
        d3d9_geom::g_cfg.require_decl = true;

        auto* fake = new FakeDevice();
        fake->AddRef();
        auto* proxy = new d3d9_geom::DeviceProxy(fake, nullptr);

        // Two distinct resource sets (A vs B) to prove raw Apply() restores A transparently.
        IDirect3DVertexBuffer9 *vb_a = nullptr, *vb_b = nullptr;
        IDirect3DIndexBuffer9 *ib_a = nullptr, *ib_b = nullptr;
        IDirect3DVertexDeclaration9 *decl_a = nullptr, *decl_b = nullptr;
        CHECK(SUCCEEDED(proxy->CreateVertexBuffer(256, 0, 0, D3DPOOL_MANAGED, &vb_a, nullptr)));
        CHECK(SUCCEEDED(proxy->CreateVertexBuffer(256, 0, 0, D3DPOOL_MANAGED, &vb_b, nullptr)));
        CHECK(SUCCEEDED(proxy->CreateIndexBuffer(32, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &ib_a, nullptr)));
        CHECK(SUCCEEDED(proxy->CreateIndexBuffer(32, 0, D3DFMT_INDEX16, D3DPOOL_MANAGED, &ib_b, nullptr)));
        CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kDecl48, &decl_a)));
        CHECK(SUCCEEDED(proxy->CreateVertexDeclaration(kPosOnlyDecl48, &decl_b)));

        // Start frame 1 capture cleanly.
        CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
        std::string run1 = proxy->last_run_dir();
        CHECK(!run1.empty());

        IDirect3DStateBlock9* sb = nullptr;
        if (mode == 0) {
            CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb_a, 16, 48)));
            CHECK(SUCCEEDED(proxy->SetIndices(ib_a)));
            CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl_a)));
            d3d9_geom::g_test_fail_stateblock_alloc.store(1);
            CHECK(SUCCEEDED(proxy->CreateStateBlock(D3DSBT_ALL, &sb)) && sb != nullptr);
        } else {
            CHECK(SUCCEEDED(proxy->BeginStateBlock()));
            CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb_a, 16, 48)));
            CHECK(SUCCEEDED(proxy->SetIndices(ib_a)));
            CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl_a)));
            d3d9_geom::g_test_fail_stateblock_alloc.store(1);
            CHECK(SUCCEEDED(proxy->EndStateBlock(&sb)) && sb != nullptr);
        }

        // Bind distinct resource set B through proxy, verify getters report B before Apply().
        CHECK(SUCCEEDED(proxy->SetStreamSource(0, vb_b, 64, 72)));
        CHECK(SUCCEEDED(proxy->SetIndices(ib_b)));
        CHECK(SUCCEEDED(proxy->SetVertexDeclaration(decl_b)));
        {
            IDirect3DVertexBuffer9* gvb = nullptr;
            IDirect3DIndexBuffer9* gib = nullptr;
            IDirect3DVertexDeclaration9* gdecl = nullptr;
            UINT goff = 0, gstride = 0;
            CHECK(SUCCEEDED(proxy->GetStreamSource(0, &gvb, &goff, &gstride)));
            CHECK(SUCCEEDED(proxy->GetIndices(&gib)));
            CHECK(SUCCEEDED(proxy->GetVertexDeclaration(&gdecl)));
            CHECK(gvb == vb_b && goff == 64 && gstride == 72 && gib == ib_b && gdecl == decl_b);
            gvb->Release(); gib->Release(); gdecl->Release();
        }

        // Apply raw unwrapped StateBlock -> restores set A on real device without reconciliation!
        CHECK(SUCCEEDED(sb->Apply()));
        sb->Release();

        // R5-01: All three getters MUST now report exact restored set A (wrapper identity, offset, stride)!
        {
            IDirect3DVertexBuffer9* gvb = nullptr;
            IDirect3DIndexBuffer9* gib = nullptr;
            IDirect3DVertexDeclaration9* gdecl = nullptr;
            UINT goff = 0, gstride = 0;
            CHECK(SUCCEEDED(proxy->GetStreamSource(0, &gvb, &goff, &gstride)));
            CHECK(SUCCEEDED(proxy->GetIndices(&gib)));
            CHECK(SUCCEEDED(proxy->GetVertexDeclaration(&gdecl)));
            CHECK(gvb == vb_a && goff == 16 && gstride == 48 && gib == ib_a && gdecl == decl_a);
            gvb->Release(); gib->Release(); gdecl->Release();
        }

        // Active capture MUST be aborted immediately (incomplete.flag, NO done.flag, complete:false)!
        CHECK(d3d9_geom::path_exists(run1 + "\\incomplete.flag"));
        CHECK(!d3d9_geom::path_exists(run1 + "\\done.flag"));
        std::string m1 = read_file_bytes(run1 + "\\meta.json");
        CHECK(m1.find("\"complete\":false") != std::string::npos);

        // Subsequent capture trigger MUST be refused (trigger preserved, no new run dir)!
        std::string trig = out_dir + "\\capture.trigger";
        CHECK(d3d9_geom::write_text_file(trig, "1\n"));
        CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
        CHECK(SUCCEEDED(proxy->Present(nullptr, nullptr, nullptr, nullptr)));
        CHECK(d3d9_geom::path_exists(trig));
        CHECK(proxy->last_run_dir() == run1);

        vb_a->Release(); vb_b->Release();
        ib_a->Release(); ib_b->Release();
        decl_a->Release(); decl_b->Release();
        D3DPRESENT_PARAMETERS pp{};
        CHECK(SUCCEEDED(proxy->Reset(&pp)));
        CHECK(fake->live_vbs.load() == 0 && fake->live_ibs.load() == 0 && fake->live_decls.load() == 0);
        CHECK(d3d9_geom::g_total_shadow_bytes.load() == 0);
        proxy->Release();
        fake->Release();
        delete_owned_tree(out_dir);
    }
}

}  // namespace

int main(int argc, char** argv) {
    std::string emit_dir;
    std::string emit_stride_dir;
    for (int i = 1; i + 1 < argc; ++i) {
        if (std::strcmp(argv[i], "--emit-dir") == 0) {
            emit_dir = argv[i + 1];
        } else if (std::strcmp(argv[i], "--emit-stride-dir") == 0) {
            emit_stride_dir = argv[i + 1];
        }
    }
    if (!emit_stride_dir.empty()) {
        test_dense_stride_dedup_collision(emit_stride_dir);
        std::printf("ALL d3d9_geom stride emit tests PASSED.\n");
        return 0;
    }
    test_sentinel_exclusion_sparse_compaction_and_negative_control(emit_dir);
    if (emit_dir.empty()) {
        test_dynamic_generations_discard_and_shadow_budget();
        test_com_ownership_stateblock_and_device_before_child_release();
        test_fail_closed_paths_repo_junction_and_failed_present();
        test_dense_stride_dedup_collision("");
        test_allocation_failure_and_32bit_shadow_overflow();
    }
    std::printf("ALL d3d9_geom runtime tests PASSED.\n");
    return 0;
}
