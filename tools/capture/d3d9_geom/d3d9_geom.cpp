// d3d9_geom: in-process filtered Direct3D 9 geometry-only capture proxy DLL
// for black-box SpeedTree (.spt) observation in unmodified Oblivion (TES4Forever #80, #82).
//
// Clean-room boundary (enforced in-process BEFORE any byte reaches disk):
// - Wraps ONLY public Direct3D 9 COM interfaces (IDirect3D9, IDirect3DDevice9,
//   IDirect3DVertexBuffer9, IDirect3DIndexBuffer9, IDirect3DVertexDeclaration9,
//   IDirect3DStateBlock9).
// - Records ONLY exact referenced vertex/index bytes (compacting sparse draws so
//   unreferenced interior vertices never reach disk), validated vertex declaration
//   elements (D3DVERTEXELEMENT9), and draw parameters for draws that pass the
//   fail-closed in-process filter.
// - NEVER reads, copies, logs, disassembles, or writes shader bytecode, shader
//   constants, or textures: every shader, constant, and texture method on
//   IDirect3DDevice9 is a 1-line pass-through directly to the system d3d9.dll.
// - Performs ZERO disassembly, ZERO unpacking, ZERO hooks into game or SpeedTree
//   functions, and ZERO memory reads outside D3D9 vertex/index buffers locked by
//   the application through the public Direct3D 9 interface.
//
// Licensed under GPL-3.0-or-later with the additional permission in LICENSE-EXCEPTION.txt.

#define _CRT_SECURE_NO_WARNINGS
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <initguid.h>
#include <d3d9.h>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <new>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace d3d9_geom {

static constexpr size_t kDefaultMaxShadowBytes = 256ull * 1024ull * 1024ull;   // 256 MiB 32-bit shadow cap
static constexpr size_t kDefaultMaxScratchBytes = 32ull * 1024ull * 1024ull;   // 32 MiB transient scratch cap

// ---------------------------------------------------------------------------
// Configuration (read from d3d9_geom.ini beside the DLL, overridden by env vars)
// Fails closed: out_dir and allowed_strides MUST be explicitly configured,
// allowed_prim_types must contain only permitted triangle topologies (defaults
// to 4,5,6), and a validated stream-0 declaration (require_decl=1) is mandatory.
// ---------------------------------------------------------------------------
struct Config {
    std::string out_dir;                         // Required absolute private path outside game/DLL/repo
    uint32_t capture_frame = 0;                  // 0 = trigger via F11 or <out_dir>\capture.trigger
    uint32_t auto_exit_frame = 0;                // 0 = stay running; >0 = ExitProcess(0) after capture
    std::vector<uint32_t> allowed_strides;       // Empty = fail closed (capture refuses to start)
    std::vector<uint32_t> allowed_prim_types = {4, 5, 6};  // TRIANGLELIST, TRIANGLESTRIP, TRIANGLEFAN
    uint32_t min_vertices = 0;                   // Minimum unique referenced vertices per draw
    bool require_decl = true;                    // Mandatory fail-closed stream-0 declaration check
    size_t max_shadow_bytes = kDefaultMaxShadowBytes;
    size_t max_scratch_bytes = kDefaultMaxScratchBytes;
};

static bool checked_mul_u64(uint64_t a, uint64_t b, uint64_t* out) noexcept {
    if (!out) return false;
    if (a != 0 && b > (std::numeric_limits<uint64_t>::max)() / a) return false;
    *out = a * b;
    return true;
}

static bool checked_add_u64(uint64_t a, uint64_t b, uint64_t* out) noexcept {
    if (!out) return false;
    if (b > (std::numeric_limits<uint64_t>::max)() - a) return false;
    *out = a + b;
    return true;
}

static bool fits_size_t(uint64_t v) noexcept {
    return v <= static_cast<uint64_t>((std::numeric_limits<size_t>::max)());
}

static Config g_cfg;
static HMODULE g_real_d3d9 = nullptr;
static HMODULE g_self_module = nullptr;
static std::atomic<uint32_t> g_next_id{1};
static std::atomic<uint32_t> g_run_seq{1};
static std::atomic<size_t> g_total_shadow_bytes{0};

static std::string get_env_str(const char* name) {
    char buf[1024];
    DWORD n = GetEnvironmentVariableA(name, buf, static_cast<DWORD>(sizeof(buf)));
    if (n > 0 && n < sizeof(buf)) {
        return std::string(buf, n);
    }
    return {};
}

static std::vector<uint32_t> parse_u32_list(const std::string& raw) {
    std::vector<uint32_t> out;
    size_t i = 0;
    while (i < raw.size()) {
        while (i < raw.size() && (raw[i] == ',' || raw[i] == ' ' || raw[i] == '\t')) ++i;
        if (i >= raw.size()) break;
        char* end = nullptr;
        unsigned long v = std::strtoul(raw.c_str() + i, &end, 10);
        if (end == raw.c_str() + i) break;
        if (v > 0 && v <= 0xFFFFu) {
            out.push_back(static_cast<uint32_t>(v));
        }
        i = static_cast<size_t>(end - raw.c_str());
    }
    return out;
}

static std::string strip_extended_prefix(const std::string& p) {
    if (p.size() >= 8 && p.compare(0, 8, "\\\\?\\UNC\\") == 0) {
        return "\\\\" + p.substr(8);
    }
    if (p.size() >= 4 && p.compare(0, 4, "\\\\?\\") == 0) {
        return p.substr(4);
    }
    return p;
}

static std::string normalize_lower_path(const std::string& p) {
    std::string s = strip_extended_prefix(p);
    std::string out;
    out.reserve(s.size());
    for (char c : s) {
        char n = (c == '/') ? '\\' : static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
        if (n == '\\' && !out.empty() && out.back() == '\\' && out.size() > 1) {
            continue;
        }
        out.push_back(n);
    }
    while (out.size() > 3 && out.back() == '\\') {
        out.pop_back();
    }
    return out;
}

static bool path_is_within(const std::string& child, const std::string& parent) {
    if (parent.empty() || child.size() < parent.size()) return false;
    if (child.compare(0, parent.size(), parent) != 0) return false;
    return child.size() == parent.size() || child[parent.size()] == '\\';
}

static bool resolve_existing_final_path(const std::string& path, std::string* out_final) {
    HANDLE h = CreateFileA(
        path.c_str(),
        0,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        nullptr);
    if (h == INVALID_HANDLE_VALUE) {
        return false;
    }
    char buf[2048] = {};
    DWORD n = GetFinalPathNameByHandleA(h, buf, static_cast<DWORD>(sizeof(buf)), FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    CloseHandle(h);
    if (n == 0 || n >= sizeof(buf)) {
        return false;
    }
    *out_final = normalize_lower_path(std::string(buf, n));
    return true;
}

// Resolve canonical path by resolving the deepest existing ancestor via
// GetFinalPathNameByHandleA (following junctions/symlinks/subst drives) and
// reattaching any non-existing tail segments. Returns false if resolution fails.
static bool canonicalize_path(const std::string& raw, std::string* out_canon) {
    char full_buf[2048] = {};
    DWORD fn = GetFullPathNameA(raw.c_str(), static_cast<DWORD>(sizeof(full_buf)), full_buf, nullptr);
    if (fn == 0 || fn >= sizeof(full_buf)) return false;
    std::string full = normalize_lower_path(std::string(full_buf, fn));
    if (full.size() < 4 || std::isalpha(static_cast<unsigned char>(full[0])) == 0 ||
        full[1] != ':' || full[2] != '\\') {
        return false;
    }

    std::string cur = full;
    std::vector<std::string> tail;
    while (true) {
        DWORD attr = GetFileAttributesA(cur.c_str());
        if (attr != INVALID_FILE_ATTRIBUTES) {
            std::string resolved;
            if (!resolve_existing_final_path(cur, &resolved)) {
                return false;
            }
            for (auto it = tail.rbegin(); it != tail.rend(); ++it) {
                if (!resolved.empty() && resolved.back() != '\\') resolved.push_back('\\');
                resolved += *it;
            }
            *out_canon = normalize_lower_path(resolved);
            return true;
        }
        if (cur.size() <= 3) {
            return false;
        }
        size_t slash = cur.find_last_of('\\');
        if (slash == std::string::npos || slash < 2) {
            return false;
        }
        tail.push_back(cur.substr(slash + 1));
        cur.resize(slash <= 2 ? 3 : slash);
    }
}

static bool has_path_traversal_segment(const std::string& raw) {
    size_t i = 0;
    while (i < raw.size()) {
        while (i < raw.size() && (raw[i] == '\\' || raw[i] == '/')) ++i;
        size_t start = i;
        while (i < raw.size() && raw[i] != '\\' && raw[i] != '/') ++i;
        size_t len = i - start;
        if (len == 2 && raw[start] == '.' && raw[start + 1] == '.') return true;
        if (len == 1 && raw[start] == '.') return true;
    }
    return false;
}

static bool path_exists(const std::string& p) {
    return GetFileAttributesA(p.c_str()) != INVALID_FILE_ATTRIBUTES;
}

// Return true if `norm_path` or any ancestor directory is a Git repository/worktree
// or a copy of this repository's source tree (even without .git).
static bool is_inside_repository(const std::string& norm_path) {
    std::string cur = norm_path;
    while (cur.size() >= 3) {
        std::string base = (cur.size() == 3 && cur[2] == '\\') ? cur.substr(0, 2) : cur;
        if (path_exists(base + "\\.git")) {
            return true;
        }
        if (path_exists(base + "\\tools\\capture\\d3d9_geom\\d3d9_geom.cpp") ||
            (path_exists(base + "\\Cargo.toml") &&
             (path_exists(base + "\\crates") || path_exists(base + "\\engine")))) {
            return true;
        }
        if (cur.size() <= 3) break;
        size_t slash = cur.find_last_of('\\');
        if (slash == std::string::npos || slash < 2) break;
        cur.resize(slash <= 2 ? 3 : slash);
    }
    return false;
}

static std::string module_dir(HMODULE mod) {
    char buf[MAX_PATH] = {};
    if (GetModuleFileNameA(mod, buf, MAX_PATH) == 0) return {};
    std::string p(buf);
    size_t slash = p.find_last_of("\\/");
    if (slash == std::string::npos) return {};
    p.resize(slash);
    std::string canon;
    if (canonicalize_path(p, &canon)) {
        return canon;
    }
    return normalize_lower_path(p);
}

static std::string module_dir_lexical(HMODULE mod) {
    char buf[MAX_PATH] = {};
    if (GetModuleFileNameA(mod, buf, MAX_PATH) == 0) return {};
    std::string p(buf);
    size_t slash = p.find_last_of("\\/");
    if (slash == std::string::npos) return {};
    p.resize(slash);
    return normalize_lower_path(p);
}

static bool validate_out_dir(const std::string& raw, std::string* clean_out = nullptr) {
    if (raw.size() < 4) return false;
    for (unsigned char c : raw) {
        if (c < 0x20) return false;
    }
    // Require an explicit absolute Windows drive path (e.g. X:\...) with no traversal or UNC/extended prefix.
    bool is_drive = std::isalpha(static_cast<unsigned char>(raw[0])) != 0 &&
                    raw[1] == ':' && (raw[2] == '\\' || raw[2] == '/');
    if (!is_drive) return false;
    if (has_path_traversal_segment(raw)) return false;

    std::string lex = normalize_lower_path(raw);
    if (lex.size() <= 3) return false;  // Refuse drive root like C:\

    // Canonicalize via deepest existing ancestor (resolves junctions, symlinks, subst).
    std::string canon;
    if (!canonicalize_path(raw, &canon)) return false;
    if (canon.size() <= 3) return false;

    // If the target path already exists, refuse if it is a file or reparse point.
    DWORD existing_attr = GetFileAttributesA(raw.c_str());
    if (existing_attr != INVALID_FILE_ATTRIBUTES) {
        if ((existing_attr & FILE_ATTRIBUTE_DIRECTORY) == 0) return false;
        if ((existing_attr & FILE_ATTRIBUTE_REPARSE_POINT) != 0) return false;
    }

    // Fail closed if lexical OR canonical path is inside host exe dir, proxy DLL dir, or any repository.
    std::string exe_canon = module_dir(nullptr);
    std::string exe_lex = module_dir_lexical(nullptr);
    if (!exe_canon.empty() && (path_is_within(canon, exe_canon) || path_is_within(lex, exe_canon))) return false;
    if (!exe_lex.empty() && (path_is_within(canon, exe_lex) || path_is_within(lex, exe_lex))) return false;

    if (g_self_module) {
        std::string dll_canon = module_dir(g_self_module);
        std::string dll_lex = module_dir_lexical(g_self_module);
        if (!dll_canon.empty() && (path_is_within(canon, dll_canon) || path_is_within(lex, dll_canon))) return false;
        if (!dll_lex.empty() && (path_is_within(canon, dll_lex) || path_is_within(lex, dll_lex))) return false;
    }

    if (is_inside_repository(lex) || is_inside_repository(canon)) {
        return false;
    }

    if (clean_out) {
        std::string trimmed = raw;
        while (trimmed.size() > 3 && (trimmed.back() == '\\' || trimmed.back() == '/')) {
            trimmed.pop_back();
        }
        *clean_out = trimmed;
    }
    return true;
}

static bool validate_capture_config(std::string* clean_out = nullptr) {
    if (!g_cfg.require_decl) return false;
    if (g_cfg.allowed_strides.empty()) return false;
    if (g_cfg.allowed_prim_types.empty()) return false;
    for (uint32_t pt : g_cfg.allowed_prim_types) {
        if (pt != D3DPT_TRIANGLELIST && pt != D3DPT_TRIANGLESTRIP && pt != D3DPT_TRIANGLEFAN) {
            return false;
        }
    }
    return validate_out_dir(g_cfg.out_dir, clean_out);
}

static void load_config() {
    g_cfg = Config{};
    char dll_path[MAX_PATH] = {};
    if (g_self_module && GetModuleFileNameA(g_self_module, dll_path, MAX_PATH) > 0) {
        std::string ini(dll_path);
        size_t slash = ini.find_last_of("\\/");
        if (slash != std::string::npos) {
            ini.resize(slash + 1);
            ini += "d3d9_geom.ini";
            char buf[512] = {};
            if (GetPrivateProfileStringA("d3d9_geom", "out_dir", "", buf, sizeof(buf), ini.c_str()) > 0) {
                g_cfg.out_dir = buf;
            }
            if (GetPrivateProfileStringA("d3d9_geom", "allowed_strides", "", buf, sizeof(buf), ini.c_str()) > 0) {
                g_cfg.allowed_strides = parse_u32_list(buf);
            }
            if (GetPrivateProfileStringA("d3d9_geom", "allowed_prim_types", "", buf, sizeof(buf), ini.c_str()) > 0) {
                g_cfg.allowed_prim_types = parse_u32_list(buf);
            }
            g_cfg.capture_frame = GetPrivateProfileIntA("d3d9_geom", "capture_frame", 0, ini.c_str());
            g_cfg.auto_exit_frame = GetPrivateProfileIntA("d3d9_geom", "auto_exit_frame", 0, ini.c_str());
            g_cfg.min_vertices = GetPrivateProfileIntA("d3d9_geom", "min_vertices", 0, ini.c_str());
            g_cfg.require_decl = GetPrivateProfileIntA("d3d9_geom", "require_decl", 1, ini.c_str()) != 0;
            UINT max_mb = GetPrivateProfileIntA("d3d9_geom", "max_shadow_mb", 0, ini.c_str());
            if (max_mb > 0 && max_mb <= 1024) {
                g_cfg.max_shadow_bytes = static_cast<size_t>(max_mb) * 1024ull * 1024ull;
            }
            UINT scratch_mb = GetPrivateProfileIntA("d3d9_geom", "max_scratch_mb", 0, ini.c_str());
            if (scratch_mb > 0 && scratch_mb <= 256) {
                g_cfg.max_scratch_bytes = static_cast<size_t>(scratch_mb) * 1024ull * 1024ull;
            }
        }
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_OUT"); !v.empty()) g_cfg.out_dir = v;
    if (auto v = get_env_str("TES4_D3D9_GEOM_ALLOWED_STRIDES"); !v.empty()) {
        g_cfg.allowed_strides = parse_u32_list(v);
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_ALLOWED_PRIM_TYPES"); !v.empty()) {
        g_cfg.allowed_prim_types = parse_u32_list(v);
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_FRAME"); !v.empty()) {
        g_cfg.capture_frame = static_cast<uint32_t>(std::strtoul(v.c_str(), nullptr, 10));
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_AUTO_EXIT_FRAME"); !v.empty()) {
        g_cfg.auto_exit_frame = static_cast<uint32_t>(std::strtoul(v.c_str(), nullptr, 10));
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_MIN_VERTICES"); !v.empty()) {
        g_cfg.min_vertices = static_cast<uint32_t>(std::strtoul(v.c_str(), nullptr, 10));
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_REQUIRE_DECL"); !v.empty()) {
        g_cfg.require_decl = (std::atoi(v.c_str()) != 0);
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_MAX_SHADOW_MB"); !v.empty()) {
        unsigned long mb = std::strtoul(v.c_str(), nullptr, 10);
        if (mb > 0 && mb <= 1024) {
            g_cfg.max_shadow_bytes = static_cast<size_t>(mb) * 1024ull * 1024ull;
        }
    }
    if (auto v = get_env_str("TES4_D3D9_GEOM_MAX_SCRATCH_MB"); !v.empty()) {
        unsigned long mb = std::strtoul(v.c_str(), nullptr, 10);
        if (mb > 0 && mb <= 256) {
            g_cfg.max_scratch_bytes = static_cast<size_t>(mb) * 1024ull * 1024ull;
        }
    }
}

#ifndef D3D9_GEOM_TESTING
static bool ensure_real_d3d9() {
    if (g_real_d3d9) return true;
    wchar_t sys_dir[MAX_PATH] = {};
    UINT len = GetSystemDirectoryW(sys_dir, MAX_PATH);
    if (len == 0 || len >= MAX_PATH - 16) return false;
    std::wstring path(sys_dir, len);
    path += L"\\d3d9.dll";
    g_real_d3d9 = LoadLibraryW(path.c_str());
    return g_real_d3d9 != nullptr;
}
#endif

static bool ensure_dir_recursive(const std::string& path) {
    if (path.empty()) return false;
    for (size_t i = 0; i < path.size(); ++i) {
        if ((path[i] == '\\' || path[i] == '/') && i > 2) {
            std::string sub = path.substr(0, i);
            CreateDirectoryA(sub.c_str(), nullptr);
        }
    }
    if (CreateDirectoryA(path.c_str(), nullptr)) return true;
    return GetLastError() == ERROR_ALREADY_EXISTS;
}

static bool write_binary_file(const std::string& path, const uint8_t* data, size_t size) {
    FILE* f = std::fopen(path.c_str(), "wb");
    if (!f) return false;
    bool ok = true;
    if (size > 0) {
        if (!data || std::fwrite(data, 1, size, f) != size) {
            ok = false;
        }
    }
    if (std::fflush(f) != 0 || std::ferror(f) != 0) {
        ok = false;
    }
    if (std::fclose(f) != 0) {
        ok = false;
    }
    return ok;
}

static bool write_text_file(const std::string& path, const std::string& text) {
    return write_binary_file(path, reinterpret_cast<const uint8_t*>(text.data()), text.size());
}

static uint32_t decl_type_byte_size(BYTE type) {
    switch (type) {
        case D3DDECLTYPE_FLOAT1: return 4;
        case D3DDECLTYPE_FLOAT2: return 8;
        case D3DDECLTYPE_FLOAT3: return 12;
        case D3DDECLTYPE_FLOAT4: return 16;
        case D3DDECLTYPE_D3DCOLOR: return 4;
        case D3DDECLTYPE_UBYTE4: return 4;
        case D3DDECLTYPE_SHORT2: return 4;
        case D3DDECLTYPE_SHORT4: return 8;
        case D3DDECLTYPE_UBYTE4N: return 4;
        case D3DDECLTYPE_SHORT2N: return 4;
        case D3DDECLTYPE_SHORT4N: return 8;
        case D3DDECLTYPE_USHORT2N: return 4;
        case D3DDECLTYPE_USHORT4N: return 8;
        case D3DDECLTYPE_UDEC3: return 4;
        case D3DDECLTYPE_DEC3N: return 4;
        case D3DDECLTYPE_FLOAT16_2: return 4;
        case D3DDECLTYPE_FLOAT16_4: return 8;
        default: return 0;
    }
}

struct DeclByteRange {
    uint32_t offset = 0;
    uint32_t size = 0;
};

static bool validate_stream0_declaration(
    const std::vector<D3DVERTEXELEMENT9>& elems,
    uint32_t stride,
    DeclByteRange* out_ranges = nullptr,
    size_t* out_range_count = nullptr,
    size_t max_ranges = 0) {
    if (stride < 12 || (stride % 4) != 0) return false;
    bool has_pos = false;
    size_t count = 0;
    std::unordered_set<uint16_t> seen_semantics;
    for (const auto& e : elems) {
        if (e.Stream == 0xFF || e.Type == D3DDECLTYPE_UNUSED) break;
        if (e.Stream != 0) return false;                  // Reject multi-stream draws (fail closed)
        if (e.Method != D3DDECLMETHOD_DEFAULT) return false;
        uint32_t sz = decl_type_byte_size(e.Type);
        if (sz == 0) return false;
        if (static_cast<uint32_t>(e.Offset) + sz > stride) return false;
        uint16_t sem_key = static_cast<uint16_t>((static_cast<uint16_t>(e.Usage) << 8) | e.UsageIndex);
        if (!seen_semantics.insert(sem_key).second) return false;  // Reject duplicate semantics
        if (e.Usage == D3DDECLUSAGE_POSITION && e.UsageIndex == 0) {
            if ((e.Type != D3DDECLTYPE_FLOAT3 && e.Type != D3DDECLTYPE_FLOAT4) || (e.Offset % 4) != 0) {
                return false;
            }
            has_pos = true;
        }
        if (out_ranges && count < max_ranges) {
            out_ranges[count] = DeclByteRange{e.Offset, sz};
        } else if (out_ranges) {
            return false;
        }
        ++count;
    }
    if (out_range_count) *out_range_count = count;
    return count > 0 && has_pos;
}

static bool prim_vertex_count(D3DPRIMITIVETYPE ptype, UINT prim_count, uint64_t* out_count) {
    if (prim_count == 0 || !out_count) return false;
    switch (ptype) {
        case D3DPT_TRIANGLELIST:
            *out_count = static_cast<uint64_t>(prim_count) * 3ull;
            return true;
        case D3DPT_TRIANGLESTRIP:
        case D3DPT_TRIANGLEFAN:
            *out_count = static_cast<uint64_t>(prim_count) + 2ull;
            return true;
        default:
            return false;
    }
}

// ---------------------------------------------------------------------------
// Bounded-memory geometry-only buffer shadow (1-bit-per-byte validity bitmap,
// zero full-buffer snapshot copies on Lock/Unlock, exception-safe COM boundary).
// ---------------------------------------------------------------------------
struct PendingLock {
    uint32_t offset = 0;
    uint32_t size = 0;
    void* ptr = nullptr;
    bool readonly = false;
    bool discard = false;
};

struct BufferShadow {
    uint32_t id = 0;
    uint32_t length = 0;
    DWORD usage = 0;
    DWORD fvf = 0;
    D3DFORMAT format = D3DFMT_UNKNOWN;
    D3DPOOL pool = D3DPOOL_DEFAULT;

    std::mutex mtx;
    uint64_t generation = 0;
    bool tracked = false;
    size_t accounted_bytes = 0;
    std::vector<uint8_t> bytes;
    std::vector<uint8_t> valid_bits;   // 1 bit per byte (8x smaller than byte mask)
    std::vector<PendingLock> locks;

    ~BufferShadow() {
        release_budget();
    }

    void release_budget() noexcept {
        if (accounted_bytes > 0) {
            g_total_shadow_bytes.fetch_sub(accounted_bytes, std::memory_order_relaxed);
            accounted_bytes = 0;
        }
        tracked = false;
    }

    void init(uint32_t id_in, uint32_t len, DWORD u, DWORD f, D3DFORMAT fmt, D3DPOOL p) noexcept {
        id = id_in;
        length = len;
        usage = u;
        fvf = f;
        format = fmt;
        pool = p;

        uint64_t len64 = static_cast<uint64_t>(len);
        uint64_t bitmap_bytes64 = (len64 + 7ull) / 8ull;
        uint64_t need64 = 0;
        uint64_t limit64 = static_cast<uint64_t>(g_cfg.max_shadow_bytes);
        if (len == 0 ||
            !checked_add_u64(len64, bitmap_bytes64, &need64) ||
            !fits_size_t(len64) || !fits_size_t(bitmap_bytes64) || !fits_size_t(need64) ||
            need64 > limit64 ||
            len64 > bytes.max_size() || bitmap_bytes64 > valid_bits.max_size()) {
            tracked = false;
            return;
        }
        size_t need = static_cast<size_t>(need64);
        size_t limit = g_cfg.max_shadow_bytes;
        size_t cur = g_total_shadow_bytes.load(std::memory_order_relaxed);
        while (true) {
            if (cur > limit || need > limit - cur) {
                tracked = false;
                return;
            }
            if (g_total_shadow_bytes.compare_exchange_weak(
                    cur, cur + need, std::memory_order_acq_rel, std::memory_order_relaxed)) {
                break;
            }
        }
        try {
            bytes.assign(static_cast<size_t>(len64), 0);
            valid_bits.assign(static_cast<size_t>(bitmap_bytes64), 0);
            accounted_bytes = need;
            tracked = true;
        } catch (...) {
            bytes.clear();
            bytes.shrink_to_fit();
            valid_bits.clear();
            valid_bits.shrink_to_fit();
            g_total_shadow_bytes.fetch_sub(need, std::memory_order_relaxed);
            accounted_bytes = 0;
            tracked = false;
        }
    }

    void clear_valid_locked() noexcept {
        std::fill(valid_bits.begin(), valid_bits.end(), static_cast<uint8_t>(0));
    }

    void set_valid_range_locked(size_t offset, size_t len) noexcept {
        if (len == 0 || offset > bytes.size() || len > bytes.size() - offset) return;
        size_t end = offset + len;
        size_t i = offset;
        while (i < end && (i & 7u) != 0) {
            valid_bits[i >> 3] |= static_cast<uint8_t>(1u << (i & 7u));
            ++i;
        }
        size_t full_end = end & ~static_cast<size_t>(7u);
        if (i < full_end) {
            std::memset(valid_bits.data() + (i >> 3), 0xFF, (full_end - i) >> 3);
            i = full_end;
        }
        while (i < end) {
            valid_bits[i >> 3] |= static_cast<uint8_t>(1u << (i & 7u));
            ++i;
        }
    }

    bool range_is_valid_locked(size_t offset, size_t len) const noexcept {
        if (!tracked || len == 0 || offset > bytes.size() || len > bytes.size() - offset) return false;
        size_t end = offset + len;
        size_t i = offset;
        while (i < end && (i & 7u) != 0) {
            if ((valid_bits[i >> 3] & static_cast<uint8_t>(1u << (i & 7u))) == 0) return false;
            ++i;
        }
        size_t full_end = end & ~static_cast<size_t>(7u);
        while (i < full_end) {
            if (valid_bits[i >> 3] != 0xFFu) return false;
            i += 8;
        }
        while (i < end) {
            if ((valid_bits[i >> 3] & static_cast<uint8_t>(1u << (i & 7u))) == 0) return false;
            ++i;
        }
        return true;
    }

    void invalidate_all() noexcept {
        std::lock_guard<std::mutex> lk(mtx);
        if (!tracked) return;
        clear_valid_locked();
        generation += 1;
    }
};

struct DeclShadow {
    uint32_t id = 0;
    std::vector<D3DVERTEXELEMENT9> elements;
};

class Direct3D9Proxy;
class DeviceProxy;
class VertexBufferProxy;
class IndexBufferProxy;
class VertexDeclProxy;
class StateBlockProxy;

// Cycle-free weak lifetime control block shared by DeviceProxy and its child wrappers.
// Prevents dangling DeviceProxy* access if an application releases DeviceProxy before
// releasing a VertexBuffer, IndexBuffer, VertexDeclaration, or StateBlock.
struct DeviceLifetime {
    std::mutex mtx;
    DeviceProxy* dev = nullptr;

    DeviceProxy* lock_addref();
    void detach() {
        std::lock_guard<std::mutex> lk(mtx);
        dev = nullptr;
    }
};

static std::mutex g_proxy_mtx;
static std::unordered_map<IDirect3DVertexBuffer9*, VertexBufferProxy*> g_vb_proxies;
static std::unordered_map<IDirect3DVertexBuffer9*, VertexBufferProxy*> g_real_to_vb;
static std::unordered_map<IDirect3DIndexBuffer9*, IndexBufferProxy*> g_ib_proxies;
static std::unordered_map<IDirect3DIndexBuffer9*, IndexBufferProxy*> g_real_to_ib;
static std::unordered_map<IDirect3DVertexDeclaration9*, VertexDeclProxy*> g_decl_proxies;
static std::unordered_map<IDirect3DVertexDeclaration9*, VertexDeclProxy*> g_real_to_decl;

#ifdef D3D9_GEOM_TESTING
static std::atomic<int> g_test_fail_second_map_insert{0};
static std::atomic<int> g_test_fail_stateblock_alloc{0};
#endif

// Transactional forward + reverse proxy map registration: if inserting into the
// reverse map throws, rolls back the forward entry so no dangling pointer survives.
template <typename Key, typename Proxy>
static void register_proxy_pair(
    std::unordered_map<Key*, Proxy*>& fwd,
    std::unordered_map<Key*, Proxy*>& rev,
    Proxy* proxy,
    Key* real) {
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto [it_fwd, inserted_fwd] = fwd.emplace(proxy, proxy);
    try {
#ifdef D3D9_GEOM_TESTING
        int expected = g_test_fail_second_map_insert.load(std::memory_order_relaxed);
        while (expected > 0) {
            if (g_test_fail_second_map_insert.compare_exchange_weak(
                    expected, expected - 1, std::memory_order_acq_rel, std::memory_order_relaxed)) {
                throw std::bad_alloc();
            }
        }
#endif
        rev.insert_or_assign(real, proxy);
    } catch (...) {
        if (inserted_fwd) {
            fwd.erase(it_fwd);
        }
        throw;
    }
}

template <typename Proxy>
static bool try_addref_proxy(Proxy* p) {
    return p && p->try_addref();
}

// ---------------------------------------------------------------------------
// IDirect3DVertexDeclaration9 proxy
// ---------------------------------------------------------------------------
class VertexDeclProxy final : public IDirect3DVertexDeclaration9 {
public:
    VertexDeclProxy(
        IDirect3DVertexDeclaration9* real,
        std::shared_ptr<DeviceLifetime> dev_life,
        const D3DVERTEXELEMENT9* elems)
        : real_(real), dev_life_(std::move(dev_life)), refs_(1) {
        shadow_ = std::make_shared<DeclShadow>();
        shadow_->id = g_next_id.fetch_add(1);
        if (elems) {
            for (size_t i = 0; i < 64; ++i) {
                shadow_->elements.push_back(elems[i]);
                if (elems[i].Stream == 0xFF || elems[i].Type == D3DDECLTYPE_UNUSED) {
                    break;
                }
            }
        }
        register_proxy_pair(g_decl_proxies, g_real_to_decl, this, real_);
    }

    ~VertexDeclProxy() {
        std::lock_guard<std::mutex> lk(g_proxy_mtx);
        g_decl_proxies.erase(this);
        auto it = g_real_to_decl.find(real_);
        if (it != g_real_to_decl.end() && it->second == this) {
            g_real_to_decl.erase(it);
        }
    }

    IDirect3DVertexDeclaration9* real() const { return real_; }
    std::shared_ptr<DeclShadow> shadow() const { return shadow_; }

    bool try_addref() {
        ULONG cur = refs_.load(std::memory_order_relaxed);
        while (cur > 0) {
            if (refs_.compare_exchange_weak(cur, cur + 1, std::memory_order_acq_rel)) {
                real_->AddRef();
                return true;
            }
        }
        return false;
    }

    STDMETHOD(QueryInterface)(REFIID riid, void** ppvObj) override {
        if (!ppvObj) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IDirect3DVertexDeclaration9) {
            AddRef();
            *ppvObj = this;
            return S_OK;
        }
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() override {
        real_->AddRef();
        return ++refs_;
    }
    STDMETHOD_(ULONG, Release)() override {
        ULONG r = --refs_;
        if (r == 0) {
            auto* real = real_;
            delete this;
            real->Release();
            return 0;
        }
        real_->Release();
        return r;
    }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override;
    STDMETHOD(GetDeclaration)(D3DVERTEXELEMENT9* pElement, UINT* pNumElements) override {
        return real_->GetDeclaration(pElement, pNumElements);
    }

private:
    IDirect3DVertexDeclaration9* real_;
    std::shared_ptr<DeviceLifetime> dev_life_;
    std::atomic<ULONG> refs_;
    std::shared_ptr<DeclShadow> shadow_;
};

// ---------------------------------------------------------------------------
// IDirect3DVertexBuffer9 proxy (tracks Lock/Unlock vertex bytes + generations)
// ---------------------------------------------------------------------------
class VertexBufferProxy final : public IDirect3DVertexBuffer9 {
public:
    VertexBufferProxy(
        IDirect3DVertexBuffer9* real,
        std::shared_ptr<DeviceLifetime> dev_life,
        UINT len,
        DWORD usage,
        DWORD fvf,
        D3DPOOL pool)
        : real_(real), dev_life_(std::move(dev_life)), refs_(1) {
        shadow_ = std::make_shared<BufferShadow>();
        shadow_->init(g_next_id.fetch_add(1), len, usage, fvf, D3DFMT_UNKNOWN, pool);
        register_proxy_pair(g_vb_proxies, g_real_to_vb, this, real_);
    }

    ~VertexBufferProxy() {
        std::lock_guard<std::mutex> lk(g_proxy_mtx);
        g_vb_proxies.erase(this);
        auto it = g_real_to_vb.find(real_);
        if (it != g_real_to_vb.end() && it->second == this) {
            g_real_to_vb.erase(it);
        }
    }

    IDirect3DVertexBuffer9* real() const { return real_; }
    std::shared_ptr<BufferShadow> shadow() const { return shadow_; }

    bool try_addref() {
        ULONG cur = refs_.load(std::memory_order_relaxed);
        while (cur > 0) {
            if (refs_.compare_exchange_weak(cur, cur + 1, std::memory_order_acq_rel)) {
                real_->AddRef();
                return true;
            }
        }
        return false;
    }

    STDMETHOD(QueryInterface)(REFIID riid, void** ppvObj) override {
        if (!ppvObj) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IDirect3DResource9 || riid == IID_IDirect3DVertexBuffer9) {
            AddRef();
            *ppvObj = this;
            return S_OK;
        }
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() override {
        real_->AddRef();
        return ++refs_;
    }
    STDMETHOD_(ULONG, Release)() override {
        ULONG r = --refs_;
        if (r == 0) {
            auto* real = real_;
            delete this;
            real->Release();
            return 0;
        }
        real_->Release();
        return r;
    }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override;
    STDMETHOD(SetPrivateData)(REFGUID refguid, CONST void* pData, DWORD SizeOfData, DWORD Flags) override {
        return real_->SetPrivateData(refguid, pData, SizeOfData, Flags);
    }
    STDMETHOD(GetPrivateData)(REFGUID refguid, void* pData, DWORD* pSizeOfData) override {
        return real_->GetPrivateData(refguid, pData, pSizeOfData);
    }
    STDMETHOD(FreePrivateData)(REFGUID refguid) override { return real_->FreePrivateData(refguid); }
    STDMETHOD_(DWORD, SetPriority)(DWORD PriorityNew) override { return real_->SetPriority(PriorityNew); }
    STDMETHOD_(DWORD, GetPriority)() override { return real_->GetPriority(); }
    STDMETHOD_(void, PreLoad)() override { real_->PreLoad(); }
    STDMETHOD_(D3DRESOURCETYPE, GetType)() override { return real_->GetType(); }

    STDMETHOD(Lock)(UINT OffsetToLock, UINT SizeToLock, void** ppbData, DWORD Flags) override {
        HRESULT hr = real_->Lock(OffsetToLock, SizeToLock, ppbData, Flags);
        if (SUCCEEDED(hr) && ppbData && *ppbData) {
            try {
                std::lock_guard<std::mutex> lk(shadow_->mtx);
                if (shadow_->tracked) {
                    PendingLock pl;
                    pl.offset = OffsetToLock;
                    pl.size = (SizeToLock == 0 && OffsetToLock < shadow_->length) ? (shadow_->length - OffsetToLock) : SizeToLock;
                    pl.ptr = *ppbData;
                    pl.readonly = (Flags & D3DLOCK_READONLY) != 0;
                    pl.discard = (Flags & D3DLOCK_DISCARD) != 0;
                    shadow_->locks.push_back(pl);
                }
            } catch (...) {
                std::lock_guard<std::mutex> lk(shadow_->mtx);
                shadow_->clear_valid_locked();
            }
        }
        return hr;
    }

    STDMETHOD(Unlock)() override {
        PendingLock pl;
        bool has_lock = false;
        std::vector<uint8_t> staged;
        bool stage_failed = false;
        {
            std::lock_guard<std::mutex> lk(shadow_->mtx);
            if (!shadow_->locks.empty()) {
                pl = shadow_->locks.back();
                shadow_->locks.pop_back();
                has_lock = true;
                if (shadow_->tracked && !pl.readonly && pl.ptr && pl.offset < shadow_->bytes.size()) {
                    size_t n = pl.size;
                    if (n > shadow_->bytes.size() - pl.offset) {
                        n = shadow_->bytes.size() - pl.offset;
                    }
                    if (n > g_cfg.max_scratch_bytes) {
                        stage_failed = true;
                    } else if (n > 0) {
                        try {
                            staged.resize(n);
                            std::memcpy(staged.data(), pl.ptr, n);
                        } catch (...) {
                            staged.clear();
                            stage_failed = true;
                        }
                    }
                }
            }
        }
        HRESULT hr = real_->Unlock();
        if (SUCCEEDED(hr) && has_lock && !pl.readonly) {
            std::lock_guard<std::mutex> lk(shadow_->mtx);
            if (shadow_->tracked) {
                if (stage_failed) {
                    shadow_->clear_valid_locked();
                } else {
                    if (pl.discard) {
                        shadow_->clear_valid_locked();
                    }
                    if (!staged.empty() && pl.offset + staged.size() <= shadow_->bytes.size()) {
                        std::memcpy(shadow_->bytes.data() + pl.offset, staged.data(), staged.size());
                        shadow_->set_valid_range_locked(pl.offset, staged.size());
                    }
                }
                shadow_->generation += 1;
            }
        }
        return hr;
    }

    STDMETHOD(GetDesc)(D3DVERTEXBUFFER_DESC* pDesc) override { return real_->GetDesc(pDesc); }

private:
    IDirect3DVertexBuffer9* real_;
    std::shared_ptr<DeviceLifetime> dev_life_;
    std::atomic<ULONG> refs_;
    std::shared_ptr<BufferShadow> shadow_;
};

// ---------------------------------------------------------------------------
// IDirect3DIndexBuffer9 proxy (tracks Lock/Unlock index bytes + generations)
// ---------------------------------------------------------------------------
class IndexBufferProxy final : public IDirect3DIndexBuffer9 {
public:
    IndexBufferProxy(
        IDirect3DIndexBuffer9* real,
        std::shared_ptr<DeviceLifetime> dev_life,
        UINT len,
        DWORD usage,
        D3DFORMAT fmt,
        D3DPOOL pool)
        : real_(real), dev_life_(std::move(dev_life)), refs_(1) {
        shadow_ = std::make_shared<BufferShadow>();
        shadow_->init(g_next_id.fetch_add(1), len, usage, 0, fmt, pool);
        register_proxy_pair(g_ib_proxies, g_real_to_ib, this, real_);
    }

    ~IndexBufferProxy() {
        std::lock_guard<std::mutex> lk(g_proxy_mtx);
        g_ib_proxies.erase(this);
        auto it = g_real_to_ib.find(real_);
        if (it != g_real_to_ib.end() && it->second == this) {
            g_real_to_ib.erase(it);
        }
    }

    IDirect3DIndexBuffer9* real() const { return real_; }
    std::shared_ptr<BufferShadow> shadow() const { return shadow_; }

    bool try_addref() {
        ULONG cur = refs_.load(std::memory_order_relaxed);
        while (cur > 0) {
            if (refs_.compare_exchange_weak(cur, cur + 1, std::memory_order_acq_rel)) {
                real_->AddRef();
                return true;
            }
        }
        return false;
    }

    STDMETHOD(QueryInterface)(REFIID riid, void** ppvObj) override {
        if (!ppvObj) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IDirect3DResource9 || riid == IID_IDirect3DIndexBuffer9) {
            AddRef();
            *ppvObj = this;
            return S_OK;
        }
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() override {
        real_->AddRef();
        return ++refs_;
    }
    STDMETHOD_(ULONG, Release)() override {
        ULONG r = --refs_;
        if (r == 0) {
            auto* real = real_;
            delete this;
            real->Release();
            return 0;
        }
        real_->Release();
        return r;
    }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override;
    STDMETHOD(SetPrivateData)(REFGUID refguid, CONST void* pData, DWORD SizeOfData, DWORD Flags) override {
        return real_->SetPrivateData(refguid, pData, SizeOfData, Flags);
    }
    STDMETHOD(GetPrivateData)(REFGUID refguid, void* pData, DWORD* pSizeOfData) override {
        return real_->GetPrivateData(refguid, pData, pSizeOfData);
    }
    STDMETHOD(FreePrivateData)(REFGUID refguid) override { return real_->FreePrivateData(refguid); }
    STDMETHOD_(DWORD, SetPriority)(DWORD PriorityNew) override { return real_->SetPriority(PriorityNew); }
    STDMETHOD_(DWORD, GetPriority)() override { return real_->GetPriority(); }
    STDMETHOD_(void, PreLoad)() override { real_->PreLoad(); }
    STDMETHOD_(D3DRESOURCETYPE, GetType)() override { return real_->GetType(); }

    STDMETHOD(Lock)(UINT OffsetToLock, UINT SizeToLock, void** ppbData, DWORD Flags) override {
        HRESULT hr = real_->Lock(OffsetToLock, SizeToLock, ppbData, Flags);
        if (SUCCEEDED(hr) && ppbData && *ppbData) {
            try {
                std::lock_guard<std::mutex> lk(shadow_->mtx);
                if (shadow_->tracked) {
                    PendingLock pl;
                    pl.offset = OffsetToLock;
                    pl.size = (SizeToLock == 0 && OffsetToLock < shadow_->length) ? (shadow_->length - OffsetToLock) : SizeToLock;
                    pl.ptr = *ppbData;
                    pl.readonly = (Flags & D3DLOCK_READONLY) != 0;
                    pl.discard = (Flags & D3DLOCK_DISCARD) != 0;
                    shadow_->locks.push_back(pl);
                }
            } catch (...) {
                std::lock_guard<std::mutex> lk(shadow_->mtx);
                shadow_->clear_valid_locked();
            }
        }
        return hr;
    }

    STDMETHOD(Unlock)() override {
        PendingLock pl;
        bool has_lock = false;
        std::vector<uint8_t> staged;
        bool stage_failed = false;
        {
            std::lock_guard<std::mutex> lk(shadow_->mtx);
            if (!shadow_->locks.empty()) {
                pl = shadow_->locks.back();
                shadow_->locks.pop_back();
                has_lock = true;
                if (shadow_->tracked && !pl.readonly && pl.ptr && pl.offset < shadow_->bytes.size()) {
                    size_t n = pl.size;
                    if (n > shadow_->bytes.size() - pl.offset) {
                        n = shadow_->bytes.size() - pl.offset;
                    }
                    if (n > g_cfg.max_scratch_bytes) {
                        stage_failed = true;
                    } else if (n > 0) {
                        try {
                            staged.resize(n);
                            std::memcpy(staged.data(), pl.ptr, n);
                        } catch (...) {
                            staged.clear();
                            stage_failed = true;
                        }
                    }
                }
            }
        }
        HRESULT hr = real_->Unlock();
        if (SUCCEEDED(hr) && has_lock && !pl.readonly) {
            std::lock_guard<std::mutex> lk(shadow_->mtx);
            if (shadow_->tracked) {
                if (stage_failed) {
                    shadow_->clear_valid_locked();
                } else {
                    if (pl.discard) {
                        shadow_->clear_valid_locked();
                    }
                    if (!staged.empty() && pl.offset + staged.size() <= shadow_->bytes.size()) {
                        std::memcpy(shadow_->bytes.data() + pl.offset, staged.data(), staged.size());
                        shadow_->set_valid_range_locked(pl.offset, staged.size());
                    }
                }
                shadow_->generation += 1;
            }
        }
        return hr;
    }

    STDMETHOD(GetDesc)(D3DINDEXBUFFER_DESC* pDesc) override { return real_->GetDesc(pDesc); }

private:
    IDirect3DIndexBuffer9* real_;
    std::shared_ptr<DeviceLifetime> dev_life_;
    std::atomic<ULONG> refs_;
    std::shared_ptr<BufferShadow> shadow_;
};

// Retained geometry wrapper references held by a StateBlockProxy so that
// wrappers (and their BufferShadow/DeclShadow identity) stay alive even if
// the application unbinds and releases its own references before Apply().
struct RetainedStateBlockRefs {
    bool tracks_all_geometry = false;
    bool has_vb[16] = {};
    VertexBufferProxy* vbs[16] = {};
    bool has_ib = false;
    IndexBufferProxy* ib = nullptr;
    bool has_decl = false;
    VertexDeclProxy* decl = nullptr;

    void clear_and_release() noexcept {
        for (int i = 0; i < 16; ++i) {
            if (vbs[i]) {
                vbs[i]->Release();
                vbs[i] = nullptr;
            }
            has_vb[i] = false;
        }
        if (ib) {
            ib->Release();
            ib = nullptr;
        }
        has_ib = false;
        if (decl) {
            decl->Release();
            decl = nullptr;
        }
        has_decl = false;
    }
};

// ---------------------------------------------------------------------------
// IDirect3DStateBlock9 proxy (retains geometry wrappers + reconciles on Apply)
// ---------------------------------------------------------------------------
class StateBlockProxy final : public IDirect3DStateBlock9 {
public:
    StateBlockProxy(
        IDirect3DStateBlock9* real,
        std::shared_ptr<DeviceLifetime> dev_life,
        RetainedStateBlockRefs retained)
        : real_(real), dev_life_(std::move(dev_life)), refs_(1), retained_(retained) {}

    ~StateBlockProxy() {
        retained_.clear_and_release();
    }

    STDMETHOD(QueryInterface)(REFIID riid, void** ppvObj) override {
        if (!ppvObj) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IDirect3DStateBlock9) {
            AddRef();
            *ppvObj = this;
            return S_OK;
        }
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() override {
        real_->AddRef();
        return ++refs_;
    }
    STDMETHOD_(ULONG, Release)() override {
        ULONG r = --refs_;
        if (r == 0) {
            auto* real = real_;
            delete this;
            real->Release();
            return 0;
        }
        real_->Release();
        return r;
    }
    STDMETHOD(GetDevice)(IDirect3DDevice9** ppDevice) override;
    STDMETHOD(Capture)() override;
    STDMETHOD(Apply)() override;

private:
    IDirect3DStateBlock9* real_;
    std::shared_ptr<DeviceLifetime> dev_life_;
    std::atomic<ULONG> refs_;
    std::mutex sb_mtx_;
    RetainedStateBlockRefs retained_;
};

static IDirect3DVertexBuffer9* unwrap_vb(
    IDirect3DVertexBuffer9* p,
    VertexBufferProxy** out_proxy = nullptr,
    std::shared_ptr<BufferShadow>* out_shadow = nullptr) {
    if (!p) return nullptr;
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto it = g_vb_proxies.find(p);
    if (it != g_vb_proxies.end()) {
        if (out_proxy) *out_proxy = it->second;
        if (out_shadow) *out_shadow = it->second->shadow();
        return it->second->real();
    }
    auto rit = g_real_to_vb.find(p);
    if (rit != g_real_to_vb.end()) {
        if (out_proxy) *out_proxy = rit->second;
        if (out_shadow) *out_shadow = rit->second->shadow();
        return p;
    }
    return p;
}

static IDirect3DIndexBuffer9* unwrap_ib(
    IDirect3DIndexBuffer9* p,
    IndexBufferProxy** out_proxy = nullptr,
    std::shared_ptr<BufferShadow>* out_shadow = nullptr) {
    if (!p) return nullptr;
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto it = g_ib_proxies.find(p);
    if (it != g_ib_proxies.end()) {
        if (out_proxy) *out_proxy = it->second;
        if (out_shadow) *out_shadow = it->second->shadow();
        return it->second->real();
    }
    auto rit = g_real_to_ib.find(p);
    if (rit != g_real_to_ib.end()) {
        if (out_proxy) *out_proxy = rit->second;
        if (out_shadow) *out_shadow = rit->second->shadow();
        return p;
    }
    return p;
}

static IDirect3DVertexDeclaration9* unwrap_decl(
    IDirect3DVertexDeclaration9* p,
    VertexDeclProxy** out_proxy = nullptr,
    std::shared_ptr<DeclShadow>* out_shadow = nullptr) {
    if (!p) return nullptr;
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto it = g_decl_proxies.find(p);
    if (it != g_decl_proxies.end()) {
        if (out_proxy) *out_proxy = it->second;
        if (out_shadow) *out_shadow = it->second->shadow();
        return it->second->real();
    }
    auto rit = g_real_to_decl.find(p);
    if (rit != g_real_to_decl.end()) {
        if (out_proxy) *out_proxy = rit->second;
        if (out_shadow) *out_shadow = rit->second->shadow();
        return p;
    }
    return p;
}

static VertexBufferProxy* lookup_vb_from_real_addref(IDirect3DVertexBuffer9* real_vb) {
    if (!real_vb) return nullptr;
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto it = g_real_to_vb.find(real_vb);
    if (it != g_real_to_vb.end() && try_addref_proxy(it->second)) {
        return it->second;
    }
    return nullptr;
}

static IndexBufferProxy* lookup_ib_from_real_addref(IDirect3DIndexBuffer9* real_ib) {
    if (!real_ib) return nullptr;
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto it = g_real_to_ib.find(real_ib);
    if (it != g_real_to_ib.end() && try_addref_proxy(it->second)) {
        return it->second;
    }
    return nullptr;
}

static VertexDeclProxy* lookup_decl_from_real_addref(IDirect3DVertexDeclaration9* real_decl) {
    if (!real_decl) return nullptr;
    std::lock_guard<std::mutex> lk(g_proxy_mtx);
    auto it = g_real_to_decl.find(real_decl);
    if (it != g_real_to_decl.end() && try_addref_proxy(it->second)) {
        return it->second;
    }
    return nullptr;
}

// ---------------------------------------------------------------------------
// IDirect3DDevice9 proxy (geometry-only capture; shaders/constants/textures
// are verbatim 1-line pass-throughs that never copy or write a single byte).
// ---------------------------------------------------------------------------
class DeviceProxy final : public IDirect3DDevice9 {
public:
    DeviceProxy(IDirect3DDevice9* real, Direct3D9Proxy* d3d);
    ~DeviceProxy();

    bool try_addref() {
        ULONG cur = refs_.load(std::memory_order_relaxed);
        while (cur > 0) {
            if (refs_.compare_exchange_weak(cur, cur + 1, std::memory_order_acq_rel)) {
                real_->AddRef();
                return true;
            }
        }
        return false;
    }

    STDMETHOD(QueryInterface)(REFIID riid, void** ppvObj) override {
        if (!ppvObj) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IDirect3DDevice9) {
            AddRef();
            *ppvObj = this;
            return S_OK;
        }
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() override {
        real_->AddRef();
        return ++refs_;
    }
    STDMETHOD_(ULONG, Release)() override {
        ULONG r = --refs_;
        if (r == 0) {
            auto* real = real_;
            delete this;
            real->Release();
            return 0;
        }
        real_->Release();
        return r;
    }

    // Core device & swap-chain pass-throughs
    STDMETHOD(TestCooperativeLevel)() override { return real_->TestCooperativeLevel(); }
    STDMETHOD_(UINT, GetAvailableTextureMem)() override { return real_->GetAvailableTextureMem(); }
    STDMETHOD(EvictManagedResources)() override { return real_->EvictManagedResources(); }
    STDMETHOD(GetDirect3D)(IDirect3D9** ppD3D9) override;
    STDMETHOD(GetDeviceCaps)(D3DCAPS9* pCaps) override { return real_->GetDeviceCaps(pCaps); }
    STDMETHOD(GetDisplayMode)(UINT iSwapChain, D3DDISPLAYMODE* pMode) override { return real_->GetDisplayMode(iSwapChain, pMode); }
    STDMETHOD(GetCreationParameters)(D3DDEVICE_CREATION_PARAMETERS* pParameters) override { return real_->GetCreationParameters(pParameters); }
    STDMETHOD(SetCursorProperties)(UINT XHotSpot, UINT YHotSpot, IDirect3DSurface9* pCursorBitmap) override { return real_->SetCursorProperties(XHotSpot, YHotSpot, pCursorBitmap); }
    STDMETHOD_(void, SetCursorPosition)(int X, int Y, DWORD Flags) override { real_->SetCursorPosition(X, Y, Flags); }
    STDMETHOD_(BOOL, ShowCursor)(BOOL bShow) override { return real_->ShowCursor(bShow); }
    STDMETHOD(CreateAdditionalSwapChain)(D3DPRESENT_PARAMETERS* pPresentationParameters, IDirect3DSwapChain9** pSwapChain) override { return real_->CreateAdditionalSwapChain(pPresentationParameters, pSwapChain); }
    STDMETHOD(GetSwapChain)(UINT iSwapChain, IDirect3DSwapChain9** pSwapChain) override { return real_->GetSwapChain(iSwapChain, pSwapChain); }
    STDMETHOD_(UINT, GetNumberOfSwapChains)() override { return real_->GetNumberOfSwapChains(); }

    STDMETHOD(Reset)(D3DPRESENT_PARAMETERS* pPresentationParameters) override {
        clear_all_bindings(false);
        return real_->Reset(pPresentationParameters);
    }

    STDMETHOD(Present)(CONST RECT* pSourceRect, CONST RECT* pDestRect, HWND hDestWindowOverride, CONST RGNDATA* pDirtyRegion) override {
        HRESULT hr = real_->Present(pSourceRect, pDestRect, hDestWindowOverride, pDirtyRegion);
        bool present_ok = SUCCEEDED(hr);
        bool should_exit = false;
        try {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (capturing_) {
                stop_capture_locked(present_ok);
                if (present_ok && g_cfg.auto_exit_frame > 0 && frame_ >= g_cfg.auto_exit_frame && captured_any_) {
                    should_exit = true;
                }
            }
            if (present_ok) {
                frame_ += 1;
            }
            if (!capturing_ && !tracking_compromised_ && present_ok) {
                // Validate FULL capture config (out_dir outside game/DLL/repo, non-empty strides,
                // triangle-only prim_types, mandatory require_decl) BEFORE consuming trigger or creating dir.
                std::string clean_out;
                if (validate_capture_config(&clean_out)) {
                    bool trigger = false;
                    if (g_cfg.capture_frame > 0 && frame_ == g_cfg.capture_frame) {
                        trigger = true;
                    }
                    std::string trig_file = clean_out + "\\capture.trigger";
                    if (!trigger && GetFileAttributesA(trig_file.c_str()) != INVALID_FILE_ATTRIBUTES) {
                        DeleteFileA(trig_file.c_str());
                        trigger = true;
                    }
#ifndef D3D9_GEOM_TESTING
                    if (!trigger && (GetAsyncKeyState(VK_F11) & 1) != 0) {
                        trigger = true;
                    }
#endif
                    if (trigger) {
                        start_capture_locked(clean_out);
                    }
                }
                if (g_cfg.auto_exit_frame > 0 && frame_ >= g_cfg.auto_exit_frame && captured_any_) {
                    should_exit = true;
                }
            }
        } catch (...) {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (capturing_) {
                capture_io_error_ = true;
                stop_capture_locked(false);
            }
        }
#ifndef D3D9_GEOM_TESTING
        if (should_exit) {
            ExitProcess(0);
        }
#else
        (void)should_exit;
#endif
        return hr;
    }

    STDMETHOD(GetBackBuffer)(UINT iSwapChain, UINT iBackBuffer, D3DBACKBUFFER_TYPE Type, IDirect3DSurface9** ppBackBuffer) override { return real_->GetBackBuffer(iSwapChain, iBackBuffer, Type, ppBackBuffer); }
    STDMETHOD(GetRasterStatus)(UINT iSwapChain, D3DRASTER_STATUS* pRasterStatus) override { return real_->GetRasterStatus(iSwapChain, pRasterStatus); }
    STDMETHOD(SetDialogBoxMode)(BOOL bEnableDialogs) override { return real_->SetDialogBoxMode(bEnableDialogs); }
    STDMETHOD_(void, SetGammaRamp)(UINT iSwapChain, DWORD Flags, CONST D3DGAMMARAMP* pRamp) override { real_->SetGammaRamp(iSwapChain, Flags, pRamp); }
    STDMETHOD_(void, GetGammaRamp)(UINT iSwapChain, D3DGAMMARAMP* pRamp) override { real_->GetGammaRamp(iSwapChain, pRamp); }

    // Textures: strict 1-line pass-throughs (NEVER intercepted, copied, or written)
    STDMETHOD(CreateTexture)(UINT Width, UINT Height, UINT Levels, DWORD Usage, D3DFORMAT Format, D3DPOOL Pool, IDirect3DTexture9** ppTexture, HANDLE* pSharedHandle) override { return real_->CreateTexture(Width, Height, Levels, Usage, Format, Pool, ppTexture, pSharedHandle); }
    STDMETHOD(CreateVolumeTexture)(UINT Width, UINT Height, UINT Depth, UINT Levels, DWORD Usage, D3DFORMAT Format, D3DPOOL Pool, IDirect3DVolumeTexture9** ppVolumeTexture, HANDLE* pSharedHandle) override { return real_->CreateVolumeTexture(Width, Height, Depth, Levels, Usage, Format, Pool, ppVolumeTexture, pSharedHandle); }
    STDMETHOD(CreateCubeTexture)(UINT EdgeLength, UINT Levels, DWORD Usage, D3DFORMAT Format, D3DPOOL Pool, IDirect3DCubeTexture9** ppCubeTexture, HANDLE* pSharedHandle) override { return real_->CreateCubeTexture(EdgeLength, Levels, Usage, Format, Pool, ppCubeTexture, pSharedHandle); }

    // Geometry buffers: wrapped to shadow CPU vertex/index bytes handed to D3D9
    STDMETHOD(CreateVertexBuffer)(UINT Length, DWORD Usage, DWORD FVF, D3DPOOL Pool, IDirect3DVertexBuffer9** ppVertexBuffer, HANDLE* pSharedHandle) override {
        IDirect3DVertexBuffer9* inner = nullptr;
        HRESULT hr = real_->CreateVertexBuffer(Length, Usage, FVF, Pool, &inner, pSharedHandle);
        if (SUCCEEDED(hr) && inner && ppVertexBuffer) {
            try {
                *ppVertexBuffer = new VertexBufferProxy(inner, lifetime_, Length, Usage, FVF, Pool);
            } catch (...) {
                *ppVertexBuffer = inner;
            }
        } else if (ppVertexBuffer) {
            *ppVertexBuffer = inner;
        }
        return hr;
    }

    STDMETHOD(CreateIndexBuffer)(UINT Length, DWORD Usage, D3DFORMAT Format, D3DPOOL Pool, IDirect3DIndexBuffer9** ppIndexBuffer, HANDLE* pSharedHandle) override {
        IDirect3DIndexBuffer9* inner = nullptr;
        HRESULT hr = real_->CreateIndexBuffer(Length, Usage, Format, Pool, &inner, pSharedHandle);
        if (SUCCEEDED(hr) && inner && ppIndexBuffer) {
            try {
                *ppIndexBuffer = new IndexBufferProxy(inner, lifetime_, Length, Usage, Format, Pool);
            } catch (...) {
                *ppIndexBuffer = inner;
            }
        } else if (ppIndexBuffer) {
            *ppIndexBuffer = inner;
        }
        return hr;
    }

    // Surfaces, render targets, state, transforms, lighting: strict pass-throughs
    STDMETHOD(CreateRenderTarget)(UINT Width, UINT Height, D3DFORMAT Format, D3DMULTISAMPLE_TYPE MultiSample, DWORD MultisampleQuality, BOOL Lockable, IDirect3DSurface9** ppSurface, HANDLE* pSharedHandle) override { return real_->CreateRenderTarget(Width, Height, Format, MultiSample, MultisampleQuality, Lockable, ppSurface, pSharedHandle); }
    STDMETHOD(CreateDepthStencilSurface)(UINT Width, UINT Height, D3DFORMAT Format, D3DMULTISAMPLE_TYPE MultiSample, DWORD MultisampleQuality, BOOL Discard, IDirect3DSurface9** ppSurface, HANDLE* pSharedHandle) override { return real_->CreateDepthStencilSurface(Width, Height, Format, MultiSample, MultisampleQuality, Discard, ppSurface, pSharedHandle); }
    STDMETHOD(UpdateSurface)(IDirect3DSurface9* pSourceSurface, CONST RECT* pSourceRect, IDirect3DSurface9* pDestinationSurface, CONST POINT* pDestPoint) override { return real_->UpdateSurface(pSourceSurface, pSourceRect, pDestinationSurface, pDestPoint); }
    STDMETHOD(UpdateTexture)(IDirect3DBaseTexture9* pSourceTexture, IDirect3DBaseTexture9* pDestinationTexture) override { return real_->UpdateTexture(pSourceTexture, pDestinationTexture); }
    STDMETHOD(GetRenderTargetData)(IDirect3DSurface9* pRenderTarget, IDirect3DSurface9* pDestSurface) override { return real_->GetRenderTargetData(pRenderTarget, pDestSurface); }
    STDMETHOD(GetFrontBufferData)(UINT iSwapChain, IDirect3DSurface9* pDestSurface) override { return real_->GetFrontBufferData(iSwapChain, pDestSurface); }
    STDMETHOD(StretchRect)(IDirect3DSurface9* pSourceSurface, CONST RECT* pSourceRect, IDirect3DSurface9* pDestSurface, CONST RECT* pDestRect, D3DTEXTUREFILTERTYPE Filter) override { return real_->StretchRect(pSourceSurface, pSourceRect, pDestSurface, pDestRect, Filter); }
    STDMETHOD(ColorFill)(IDirect3DSurface9* pSurface, CONST RECT* pRect, D3DCOLOR color) override { return real_->ColorFill(pSurface, pRect, color); }
    STDMETHOD(CreateOffscreenPlainSurface)(UINT Width, UINT Height, D3DFORMAT Format, D3DPOOL Pool, IDirect3DSurface9** ppSurface, HANDLE* pSharedHandle) override { return real_->CreateOffscreenPlainSurface(Width, Height, Format, Pool, ppSurface, pSharedHandle); }
    STDMETHOD(SetRenderTarget)(DWORD RenderTargetIndex, IDirect3DSurface9* pRenderTarget) override { return real_->SetRenderTarget(RenderTargetIndex, pRenderTarget); }
    STDMETHOD(GetRenderTarget)(DWORD RenderTargetIndex, IDirect3DSurface9** ppRenderTarget) override { return real_->GetRenderTarget(RenderTargetIndex, ppRenderTarget); }
    STDMETHOD(SetDepthStencilSurface)(IDirect3DSurface9* pNewZStencil) override { return real_->SetDepthStencilSurface(pNewZStencil); }
    STDMETHOD(GetDepthStencilSurface)(IDirect3DSurface9** ppZStencilSurface) override { return real_->GetDepthStencilSurface(ppZStencilSurface); }
    STDMETHOD(BeginScene)() override { return real_->BeginScene(); }
    STDMETHOD(EndScene)() override { return real_->EndScene(); }
    STDMETHOD(Clear)(DWORD Count, CONST D3DRECT* pRects, DWORD Flags, D3DCOLOR Color, float Z, DWORD Stencil) override { return real_->Clear(Count, pRects, Flags, Color, Z, Stencil); }
    STDMETHOD(SetTransform)(D3DTRANSFORMSTATETYPE State, CONST D3DMATRIX* pMatrix) override { return real_->SetTransform(State, pMatrix); }
    STDMETHOD(GetTransform)(D3DTRANSFORMSTATETYPE State, D3DMATRIX* pMatrix) override { return real_->GetTransform(State, pMatrix); }
    STDMETHOD(MultiplyTransform)(D3DTRANSFORMSTATETYPE State, CONST D3DMATRIX* pMatrix) override { return real_->MultiplyTransform(State, pMatrix); }
    STDMETHOD(SetViewport)(CONST D3DVIEWPORT9* pViewport) override { return real_->SetViewport(pViewport); }
    STDMETHOD(GetViewport)(D3DVIEWPORT9* pViewport) override { return real_->GetViewport(pViewport); }
    STDMETHOD(SetMaterial)(CONST D3DMATERIAL9* pMaterial) override { return real_->SetMaterial(pMaterial); }
    STDMETHOD(GetMaterial)(D3DMATERIAL9* pMaterial) override { return real_->GetMaterial(pMaterial); }
    STDMETHOD(SetLight)(DWORD Index, CONST D3DLIGHT9* pLight) override { return real_->SetLight(Index, pLight); }
    STDMETHOD(GetLight)(DWORD Index, D3DLIGHT9* pLight) override { return real_->GetLight(Index, pLight); }
    STDMETHOD(LightEnable)(DWORD Index, BOOL Enable) override { return real_->LightEnable(Index, Enable); }
    STDMETHOD(GetLightEnable)(DWORD Index, BOOL* pEnable) override { return real_->GetLightEnable(Index, pEnable); }
    STDMETHOD(SetClipPlane)(DWORD Index, CONST float* pPlane) override { return real_->SetClipPlane(Index, pPlane); }
    STDMETHOD(GetClipPlane)(DWORD Index, float* pPlane) override { return real_->GetClipPlane(Index, pPlane); }
    STDMETHOD(SetRenderState)(D3DRENDERSTATETYPE State, DWORD Value) override { return real_->SetRenderState(State, Value); }
    STDMETHOD(GetRenderState)(D3DRENDERSTATETYPE State, DWORD* pValue) override { return real_->GetRenderState(State, pValue); }

    STDMETHOD(CreateStateBlock)(D3DSTATEBLOCKTYPE Type, IDirect3DStateBlock9** ppSB) override {
        IDirect3DStateBlock9* inner = nullptr;
        HRESULT hr = real_->CreateStateBlock(Type, &inner);
        if (SUCCEEDED(hr) && inner && ppSB) {
            RetainedStateBlockRefs retained;
            if (Type == D3DSBT_ALL || Type == D3DSBT_VERTEXSTATE) {
                retained = snapshot_bound_wrappers_addref(true);
            }
            try {
#ifdef D3D9_GEOM_TESTING
                int expected = g_test_fail_stateblock_alloc.load(std::memory_order_relaxed);
                while (expected > 0) {
                    if (g_test_fail_stateblock_alloc.compare_exchange_weak(
                            expected, expected - 1, std::memory_order_acq_rel, std::memory_order_relaxed)) {
                        throw std::bad_alloc();
                    }
                }
#endif
                *ppSB = new StateBlockProxy(inner, lifetime_, retained);
            } catch (...) {
                retained.clear_and_release();
                mark_tracking_compromised();
                *ppSB = inner;
            }
        } else if (ppSB) {
            *ppSB = inner;
        }
        return hr;
    }

    STDMETHOD(BeginStateBlock)() override {
        HRESULT hr = real_->BeginStateBlock();
        if (SUCCEEDED(hr)) {
            RetainedStateBlockRefs old_rec;
            {
                std::lock_guard<std::mutex> lk(state_mtx_);
                old_rec = pending_sb_refs_;
                pending_sb_refs_ = RetainedStateBlockRefs{};
                recording_state_block_ = true;
            }
            old_rec.clear_and_release();
        }
        return hr;
    }

    STDMETHOD(EndStateBlock)(IDirect3DStateBlock9** ppSB) override {
        IDirect3DStateBlock9* inner = nullptr;
        HRESULT hr = real_->EndStateBlock(&inner);
        RetainedStateBlockRefs recorded;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            recording_state_block_ = false;
            recorded = pending_sb_refs_;
            pending_sb_refs_ = RetainedStateBlockRefs{};
        }
        if (SUCCEEDED(hr) && inner && ppSB) {
            try {
#ifdef D3D9_GEOM_TESTING
                int expected = g_test_fail_stateblock_alloc.load(std::memory_order_relaxed);
                while (expected > 0) {
                    if (g_test_fail_stateblock_alloc.compare_exchange_weak(
                            expected, expected - 1, std::memory_order_acq_rel, std::memory_order_relaxed)) {
                        throw std::bad_alloc();
                    }
                }
#endif
                *ppSB = new StateBlockProxy(inner, lifetime_, recorded);
            } catch (...) {
                recorded.clear_and_release();
                mark_tracking_compromised();
                *ppSB = inner;
            }
        } else {
            recorded.clear_and_release();
            if (ppSB) *ppSB = inner;
        }
        return hr;
    }

    STDMETHOD(SetClipStatus)(CONST D3DCLIPSTATUS9* pClipStatus) override { return real_->SetClipStatus(pClipStatus); }
    STDMETHOD(GetClipStatus)(D3DCLIPSTATUS9* pClipStatus) override { return real_->GetClipStatus(pClipStatus); }
    STDMETHOD(GetTexture)(DWORD Stage, IDirect3DBaseTexture9** ppTexture) override { return real_->GetTexture(Stage, ppTexture); }
    STDMETHOD(SetTexture)(DWORD Stage, IDirect3DBaseTexture9* pTexture) override { return real_->SetTexture(Stage, pTexture); }
    STDMETHOD(GetTextureStageState)(DWORD Stage, D3DTEXTURESTAGESTATETYPE Type, DWORD* pValue) override { return real_->GetTextureStageState(Stage, Type, pValue); }
    STDMETHOD(SetTextureStageState)(DWORD Stage, D3DTEXTURESTAGESTATETYPE Type, DWORD Value) override { return real_->SetTextureStageState(Stage, Type, Value); }
    STDMETHOD(GetSamplerState)(DWORD Sampler, D3DSAMPLERSTATETYPE Type, DWORD* pValue) override { return real_->GetSamplerState(Sampler, Type, pValue); }
    STDMETHOD(SetSamplerState)(DWORD Sampler, D3DSAMPLERSTATETYPE Type, DWORD Value) override { return real_->SetSamplerState(Sampler, Type, Value); }
    STDMETHOD(ValidateDevice)(DWORD* pNumPasses) override { return real_->ValidateDevice(pNumPasses); }
    STDMETHOD(SetPaletteEntries)(UINT PaletteNumber, CONST PALETTEENTRY* pEntries) override { return real_->SetPaletteEntries(PaletteNumber, pEntries); }
    STDMETHOD(GetPaletteEntries)(UINT PaletteNumber, PALETTEENTRY* pEntries) override { return real_->GetPaletteEntries(PaletteNumber, pEntries); }
    STDMETHOD(SetCurrentTexturePalette)(UINT PaletteNumber) override { return real_->SetCurrentTexturePalette(PaletteNumber); }
    STDMETHOD(GetCurrentTexturePalette)(UINT* PaletteNumber) override { return real_->GetCurrentTexturePalette(PaletteNumber); }
    STDMETHOD(SetScissorRect)(CONST RECT* pRect) override { return real_->SetScissorRect(pRect); }
    STDMETHOD(GetScissorRect)(RECT* pRect) override { return real_->GetScissorRect(pRect); }
    STDMETHOD(SetSoftwareVertexProcessing)(BOOL bSoftware) override { return real_->SetSoftwareVertexProcessing(bSoftware); }
    STDMETHOD_(BOOL, GetSoftwareVertexProcessing)() override { return real_->GetSoftwareVertexProcessing(); }
    STDMETHOD(SetNPatchMode)(float nSegments) override { return real_->SetNPatchMode(nSegments); }
    STDMETHOD_(float, GetNPatchMode)() override { return real_->GetNPatchMode(); }

    // Draw calls: record validated geometry subranges ONLY AFTER the real draw succeeds.
    STDMETHOD(DrawPrimitive)(D3DPRIMITIVETYPE PrimitiveType, UINT StartVertex, UINT PrimitiveCount) override {
        HRESULT hr = real_->DrawPrimitive(PrimitiveType, StartVertex, PrimitiveCount);
        if (SUCCEEDED(hr)) {
            record_draw(false, PrimitiveType, static_cast<INT>(StartVertex), 0, 0, 0, PrimitiveCount);
        }
        return hr;
    }

    STDMETHOD(DrawIndexedPrimitive)(D3DPRIMITIVETYPE PrimitiveType, INT BaseVertexIndex, UINT MinVertexIndex, UINT NumVertices, UINT startIndex, UINT primCount) override {
        HRESULT hr = real_->DrawIndexedPrimitive(PrimitiveType, BaseVertexIndex, MinVertexIndex, NumVertices, startIndex, primCount);
        if (SUCCEEDED(hr)) {
            record_draw(true, PrimitiveType, BaseVertexIndex, MinVertexIndex, NumVertices, startIndex, primCount);
        }
        return hr;
    }

    // Per Microsoft D3D9 docs, DrawPrimitiveUP clears stream 0; DrawIndexedPrimitiveUP
    // clears both stream 0 and indices. Mirror both resets so stale bindings never survive.
    STDMETHOD(DrawPrimitiveUP)(D3DPRIMITIVETYPE PrimitiveType, UINT PrimitiveCount, CONST void* pVertexStreamZeroData, UINT VertexStreamZeroStride) override {
        HRESULT hr = real_->DrawPrimitiveUP(PrimitiveType, PrimitiveCount, pVertexStreamZeroData, VertexStreamZeroStride);
        clear_stream0_and_indices(false);
        return hr;
    }

    STDMETHOD(DrawIndexedPrimitiveUP)(D3DPRIMITIVETYPE PrimitiveType, UINT MinVertexIndex, UINT NumVertices, UINT PrimitiveCount, CONST void* pIndexData, D3DFORMAT IndexDataFormat, CONST void* pVertexStreamZeroData, UINT VertexStreamZeroStride) override {
        HRESULT hr = real_->DrawIndexedPrimitiveUP(PrimitiveType, MinVertexIndex, NumVertices, PrimitiveCount, pIndexData, IndexDataFormat, pVertexStreamZeroData, VertexStreamZeroStride);
        clear_stream0_and_indices(true);
        return hr;
    }

    // GPU-side vertex output cannot be shadowed from CPU locks; invalidate dest shadow so
    // later draws fail closed instead of persisting stale pre-ProcessVertices bytes.
    STDMETHOD(ProcessVertices)(UINT SrcStartIndex, UINT DestIndex, UINT VertexCount, IDirect3DVertexBuffer9* pDestBuffer, IDirect3DVertexDeclaration9* pVertexDecl, DWORD Flags) override {
        std::shared_ptr<BufferShadow> dest_shadow;
        IDirect3DVertexBuffer9* inner_dest = unwrap_vb(pDestBuffer, nullptr, &dest_shadow);
        HRESULT hr = real_->ProcessVertices(SrcStartIndex, DestIndex, VertexCount, inner_dest, unwrap_decl(pVertexDecl), Flags);
        if (SUCCEEDED(hr) && dest_shadow) {
            dest_shadow->invalidate_all();
        }
        return hr;
    }

    // Vertex declaration & FVF tracking (device owns a COM ref on the bound wrapper)
    STDMETHOD(CreateVertexDeclaration)(CONST D3DVERTEXELEMENT9* pVertexElements, IDirect3DVertexDeclaration9** ppDecl) override {
        IDirect3DVertexDeclaration9* inner = nullptr;
        HRESULT hr = real_->CreateVertexDeclaration(pVertexElements, &inner);
        if (SUCCEEDED(hr) && inner && ppDecl) {
            try {
                *ppDecl = new VertexDeclProxy(inner, lifetime_, pVertexElements);
            } catch (...) {
                *ppDecl = inner;
            }
        } else if (ppDecl) {
            *ppDecl = inner;
        }
        return hr;
    }

    STDMETHOD(SetVertexDeclaration)(IDirect3DVertexDeclaration9* pDecl) override {
        VertexDeclProxy* proxy = nullptr;
        std::shared_ptr<DeclShadow> sh;
        IDirect3DVertexDeclaration9* inner = unwrap_decl(pDecl, &proxy, &sh);
        HRESULT hr = real_->SetVertexDeclaration(inner);
        if (SUCCEEDED(hr)) {
            VertexDeclProxy* old_proxy = nullptr;
            {
                std::lock_guard<std::mutex> lk(state_mtx_);
                if (recording_state_block_) {
                    if (proxy) proxy->AddRef();
                    old_proxy = pending_sb_refs_.decl;
                    pending_sb_refs_.decl = proxy;
                    pending_sb_refs_.has_decl = true;
                } else {
                    if (proxy) proxy->AddRef();
                    old_proxy = decl_proxy_;
                    decl_proxy_ = proxy;
                    decl_ = sh;
                }
            }
            if (old_proxy) old_proxy->Release();
        }
        return hr;
    }

    STDMETHOD(GetVertexDeclaration)(IDirect3DVertexDeclaration9** ppDecl) override {
        if (!ppDecl) return D3DERR_INVALIDCALL;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (!tracking_compromised_ && decl_proxy_) {
                decl_proxy_->AddRef();
                *ppDecl = decl_proxy_;
                return S_OK;
            }
        }
        IDirect3DVertexDeclaration9* real_decl = nullptr;
        HRESULT hr = real_->GetVertexDeclaration(&real_decl);
        if (SUCCEEDED(hr) && real_decl) {
            if (VertexDeclProxy* p = lookup_decl_from_real_addref(real_decl)) {
                real_decl->Release();
                *ppDecl = p;
                return S_OK;
            }
        }
        *ppDecl = real_decl;
        return hr;
    }

    STDMETHOD(SetFVF)(DWORD FVF) override {
        HRESULT hr = real_->SetFVF(FVF);
        if (SUCCEEDED(hr)) {
            VertexDeclProxy* old_proxy = nullptr;
            {
                std::lock_guard<std::mutex> lk(state_mtx_);
                if (recording_state_block_) {
                    old_proxy = pending_sb_refs_.decl;
                    pending_sb_refs_.decl = nullptr;
                    pending_sb_refs_.has_decl = true;
                } else {
                    fvf_ = FVF;
                    old_proxy = decl_proxy_;
                    decl_proxy_ = nullptr;
                    decl_ = nullptr;
                }
            }
            if (old_proxy) old_proxy->Release();
        }
        return hr;
    }

    STDMETHOD(GetFVF)(DWORD* pFVF) override { return real_->GetFVF(pFVF); }

    // Vertex shaders & constants: strict 1-line pass-throughs (NEVER captured or written)
    STDMETHOD(CreateVertexShader)(CONST DWORD* pFunction, IDirect3DVertexShader9** ppShader) override { return real_->CreateVertexShader(pFunction, ppShader); }
    STDMETHOD(SetVertexShader)(IDirect3DVertexShader9* pShader) override { return real_->SetVertexShader(pShader); }
    STDMETHOD(GetVertexShader)(IDirect3DVertexShader9** ppShader) override { return real_->GetVertexShader(ppShader); }
    STDMETHOD(SetVertexShaderConstantF)(UINT StartRegister, CONST float* pConstantData, UINT Vector4fCount) override { return real_->SetVertexShaderConstantF(StartRegister, pConstantData, Vector4fCount); }
    STDMETHOD(GetVertexShaderConstantF)(UINT StartRegister, float* pConstantData, UINT Vector4fCount) override { return real_->GetVertexShaderConstantF(StartRegister, pConstantData, Vector4fCount); }
    STDMETHOD(SetVertexShaderConstantI)(UINT StartRegister, CONST int* pConstantData, UINT Vector4iCount) override { return real_->SetVertexShaderConstantI(StartRegister, pConstantData, Vector4iCount); }
    STDMETHOD(GetVertexShaderConstantI)(UINT StartRegister, int* pConstantData, UINT Vector4iCount) override { return real_->GetVertexShaderConstantI(StartRegister, pConstantData, Vector4iCount); }
    STDMETHOD(SetVertexShaderConstantB)(UINT StartRegister, CONST BOOL* pConstantData, UINT BoolCount) override { return real_->SetVertexShaderConstantB(StartRegister, pConstantData, BoolCount); }
    STDMETHOD(GetVertexShaderConstantB)(UINT StartRegister, BOOL* pConstantData, UINT BoolCount) override { return real_->GetVertexShaderConstantB(StartRegister, pConstantData, BoolCount); }

    // Stream source & index buffer tracking (device owns a COM ref on bound wrappers)
    STDMETHOD(SetStreamSource)(UINT StreamNumber, IDirect3DVertexBuffer9* pStreamData, UINT OffsetInBytes, UINT Stride) override {
        VertexBufferProxy* proxy = nullptr;
        std::shared_ptr<BufferShadow> sh;
        IDirect3DVertexBuffer9* inner = unwrap_vb(pStreamData, &proxy, &sh);
        HRESULT hr = real_->SetStreamSource(StreamNumber, inner, OffsetInBytes, Stride);
        if (SUCCEEDED(hr) && StreamNumber < 16) {
            VertexBufferProxy* old_proxy = nullptr;
            {
                std::lock_guard<std::mutex> lk(state_mtx_);
                if (recording_state_block_) {
                    if (proxy) proxy->AddRef();
                    old_proxy = pending_sb_refs_.vbs[StreamNumber];
                    pending_sb_refs_.vbs[StreamNumber] = proxy;
                    pending_sb_refs_.has_vb[StreamNumber] = true;
                } else {
                    if (proxy) proxy->AddRef();
                    old_proxy = streams_[StreamNumber].proxy;
                    streams_[StreamNumber].proxy = proxy;
                    streams_[StreamNumber].vb = sh;
                    streams_[StreamNumber].offset = OffsetInBytes;
                    streams_[StreamNumber].stride = Stride;
                }
            }
            if (old_proxy) old_proxy->Release();
        }
        return hr;
    }

    STDMETHOD(GetStreamSource)(UINT StreamNumber, IDirect3DVertexBuffer9** ppStreamData, UINT* pOffsetInBytes, UINT* pStride) override {
        if (!ppStreamData) return D3DERR_INVALIDCALL;
        if (StreamNumber < 16) {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (!tracking_compromised_ && streams_[StreamNumber].proxy) {
                streams_[StreamNumber].proxy->AddRef();
                *ppStreamData = streams_[StreamNumber].proxy;
                if (pOffsetInBytes) *pOffsetInBytes = streams_[StreamNumber].offset;
                if (pStride) *pStride = streams_[StreamNumber].stride;
                return S_OK;
            }
        }
        IDirect3DVertexBuffer9* real_vb = nullptr;
        HRESULT hr = real_->GetStreamSource(StreamNumber, &real_vb, pOffsetInBytes, pStride);
        if (SUCCEEDED(hr) && real_vb) {
            if (VertexBufferProxy* p = lookup_vb_from_real_addref(real_vb)) {
                real_vb->Release();
                *ppStreamData = p;
                return S_OK;
            }
        }
        *ppStreamData = real_vb;
        return hr;
    }

    STDMETHOD(SetStreamSourceFreq)(UINT StreamNumber, UINT Setting) override { return real_->SetStreamSourceFreq(StreamNumber, Setting); }
    STDMETHOD(GetStreamSourceFreq)(UINT StreamNumber, UINT* pSetting) override { return real_->GetStreamSourceFreq(StreamNumber, pSetting); }

    STDMETHOD(SetIndices)(IDirect3DIndexBuffer9* pIndexData) override {
        IndexBufferProxy* proxy = nullptr;
        std::shared_ptr<BufferShadow> sh;
        IDirect3DIndexBuffer9* inner = unwrap_ib(pIndexData, &proxy, &sh);
        HRESULT hr = real_->SetIndices(inner);
        if (SUCCEEDED(hr)) {
            IndexBufferProxy* old_proxy = nullptr;
            {
                std::lock_guard<std::mutex> lk(state_mtx_);
                if (recording_state_block_) {
                    if (proxy) proxy->AddRef();
                    old_proxy = pending_sb_refs_.ib;
                    pending_sb_refs_.ib = proxy;
                    pending_sb_refs_.has_ib = true;
                } else {
                    if (proxy) proxy->AddRef();
                    old_proxy = ib_proxy_;
                    ib_proxy_ = proxy;
                    ib_ = sh;
                }
            }
            if (old_proxy) old_proxy->Release();
        }
        return hr;
    }

    STDMETHOD(GetIndices)(IDirect3DIndexBuffer9** ppIndexData) override {
        if (!ppIndexData) return D3DERR_INVALIDCALL;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (!tracking_compromised_ && ib_proxy_) {
                ib_proxy_->AddRef();
                *ppIndexData = ib_proxy_;
                return S_OK;
            }
        }
        IDirect3DIndexBuffer9* real_ib = nullptr;
        HRESULT hr = real_->GetIndices(&real_ib);
        if (SUCCEEDED(hr) && real_ib) {
            if (IndexBufferProxy* p = lookup_ib_from_real_addref(real_ib)) {
                real_ib->Release();
                *ppIndexData = p;
                return S_OK;
            }
        }
        *ppIndexData = real_ib;
        return hr;
    }

    // Pixel shaders & constants: strict 1-line pass-throughs (NEVER captured or written)
    STDMETHOD(CreatePixelShader)(CONST DWORD* pFunction, IDirect3DPixelShader9** ppShader) override { return real_->CreatePixelShader(pFunction, ppShader); }
    STDMETHOD(SetPixelShader)(IDirect3DPixelShader9* pShader) override { return real_->SetPixelShader(pShader); }
    STDMETHOD(GetPixelShader)(IDirect3DPixelShader9** ppShader) override { return real_->GetPixelShader(ppShader); }
    STDMETHOD(SetPixelShaderConstantF)(UINT StartRegister, CONST float* pConstantData, UINT Vector4fCount) override { return real_->SetPixelShaderConstantF(StartRegister, pConstantData, Vector4fCount); }
    STDMETHOD(GetPixelShaderConstantF)(UINT StartRegister, float* pConstantData, UINT Vector4fCount) override { return real_->GetPixelShaderConstantF(StartRegister, pConstantData, Vector4fCount); }
    STDMETHOD(SetPixelShaderConstantI)(UINT StartRegister, CONST int* pConstantData, UINT Vector4iCount) override { return real_->SetPixelShaderConstantI(StartRegister, pConstantData, Vector4iCount); }
    STDMETHOD(GetPixelShaderConstantI)(UINT StartRegister, int* pConstantData, UINT Vector4iCount) override { return real_->GetPixelShaderConstantI(StartRegister, pConstantData, Vector4iCount); }
    STDMETHOD(SetPixelShaderConstantB)(UINT StartRegister, CONST BOOL* pConstantData, UINT BoolCount) override { return real_->SetPixelShaderConstantB(StartRegister, pConstantData, BoolCount); }
    STDMETHOD(GetPixelShaderConstantB)(UINT StartRegister, BOOL* pConstantData, UINT BoolCount) override { return real_->GetPixelShaderConstantB(StartRegister, pConstantData, BoolCount); }

    STDMETHOD(DrawRectPatch)(UINT Handle, CONST float* pNumSegs, CONST D3DRECTPATCH_INFO* pRectPatchInfo) override { return real_->DrawRectPatch(Handle, pNumSegs, pRectPatchInfo); }
    STDMETHOD(DrawTriPatch)(UINT Handle, CONST float* pNumSegs, CONST D3DTRIPATCH_INFO* pTriPatchInfo) override { return real_->DrawTriPatch(Handle, pNumSegs, pTriPatchInfo); }
    STDMETHOD(DeletePatch)(UINT Handle) override { return real_->DeletePatch(Handle); }
    STDMETHOD(CreateQuery)(D3DQUERYTYPE Type, IDirect3DQuery9** ppQuery) override { return real_->CreateQuery(Type, ppQuery); }

    RetainedStateBlockRefs snapshot_bound_wrappers_addref(bool tracks_all) {
        RetainedStateBlockRefs snap;
        snap.tracks_all_geometry = tracks_all;
        std::lock_guard<std::mutex> lk(state_mtx_);
        for (int i = 0; i < 16; ++i) {
            if (streams_[i].proxy) {
                streams_[i].proxy->AddRef();
                snap.vbs[i] = streams_[i].proxy;
                snap.has_vb[i] = true;
            }
        }
        if (ib_proxy_) {
            ib_proxy_->AddRef();
            snap.ib = ib_proxy_;
            snap.has_ib = true;
        }
        if (decl_proxy_) {
            decl_proxy_->AddRef();
            snap.decl = decl_proxy_;
            snap.has_decl = true;
        }
        return snap;
    }

    void refresh_state_block_retained(RetainedStateBlockRefs& dst) {
        RetainedStateBlockRefs old_refs;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            for (int i = 0; i < 16; ++i) {
                if (dst.tracks_all_geometry || dst.has_vb[i]) {
                    old_refs.vbs[i] = dst.vbs[i];
                    dst.vbs[i] = streams_[i].proxy;
                    if (dst.vbs[i]) dst.vbs[i]->AddRef();
                }
            }
            if (dst.tracks_all_geometry || dst.has_ib) {
                old_refs.ib = dst.ib;
                dst.ib = ib_proxy_;
                if (dst.ib) dst.ib->AddRef();
            }
            if (dst.tracks_all_geometry || dst.has_decl) {
                old_refs.decl = dst.decl;
                dst.decl = decl_proxy_;
                if (dst.decl) dst.decl->AddRef();
            }
        }
        old_refs.clear_and_release();
    }

    // Reconcile ALL tracked geometry bindings (streams 0..15, IB, decl, FVF) with real_
    // after a state block is applied (allocation-free).
    void reconcile_bindings_from_real() noexcept {
        VertexBufferProxy* new_vbs[16] = {};
        UINT new_offs[16] = {};
        UINT new_strides[16] = {};
        for (UINT s = 0; s < 16; ++s) {
            IDirect3DVertexBuffer9* real_vb = nullptr;
            UINT off = 0, stride = 0;
            if (SUCCEEDED(real_->GetStreamSource(s, &real_vb, &off, &stride)) && real_vb) {
                new_vbs[s] = lookup_vb_from_real_addref(real_vb);
                real_vb->Release();
                if (new_vbs[s]) {
                    new_offs[s] = off;
                    new_strides[s] = stride;
                }
            }
        }
        IDirect3DIndexBuffer9* real_ib = nullptr;
        IndexBufferProxy* new_ib_proxy = nullptr;
        if (SUCCEEDED(real_->GetIndices(&real_ib)) && real_ib) {
            new_ib_proxy = lookup_ib_from_real_addref(real_ib);
            real_ib->Release();
        }
        IDirect3DVertexDeclaration9* real_decl = nullptr;
        VertexDeclProxy* new_decl_proxy = nullptr;
        if (SUCCEEDED(real_->GetVertexDeclaration(&real_decl)) && real_decl) {
            new_decl_proxy = lookup_decl_from_real_addref(real_decl);
            real_decl->Release();
        }
        DWORD new_fvf = 0;
        (void)real_->GetFVF(&new_fvf);

        VertexBufferProxy* old_vbs[16] = {};
        IndexBufferProxy* old_ib = nullptr;
        VertexDeclProxy* old_decl = nullptr;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            for (UINT s = 0; s < 16; ++s) {
                old_vbs[s] = streams_[s].proxy;
                streams_[s].proxy = new_vbs[s];
                streams_[s].vb = new_vbs[s] ? new_vbs[s]->shadow() : nullptr;
                streams_[s].offset = new_vbs[s] ? new_offs[s] : 0;
                streams_[s].stride = new_vbs[s] ? new_strides[s] : 0;
            }

            old_ib = ib_proxy_;
            ib_proxy_ = new_ib_proxy;
            ib_ = new_ib_proxy ? new_ib_proxy->shadow() : nullptr;

            old_decl = decl_proxy_;
            decl_proxy_ = new_decl_proxy;
            decl_ = new_decl_proxy ? new_decl_proxy->shadow() : nullptr;
            fvf_ = new_fvf;
        }
        for (UINT s = 0; s < 16; ++s) {
            if (old_vbs[s]) old_vbs[s]->Release();
        }
        if (old_ib) old_ib->Release();
        if (old_decl) old_decl->Release();
    }

    std::string last_run_dir() {
        std::lock_guard<std::mutex> lk(state_mtx_);
        return last_run_dir_;
    }

private:
    struct StreamBinding {
        std::shared_ptr<BufferShadow> vb;
        VertexBufferProxy* proxy = nullptr;
        uint32_t offset = 0;
        uint32_t stride = 0;
    };

    void clear_stream0_and_indices(bool clear_indices) {
        VertexBufferProxy* old_vb = nullptr;
        IndexBufferProxy* old_ib = nullptr;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (!recording_state_block_) {
                old_vb = streams_[0].proxy;
                streams_[0] = StreamBinding{};
                if (clear_indices) {
                    old_ib = ib_proxy_;
                    ib_proxy_ = nullptr;
                    ib_ = nullptr;
                }
            }
        }
        if (old_vb) old_vb->Release();
        if (old_ib) old_ib->Release();
    }

    void clear_all_bindings(bool mark_complete) noexcept {
        VertexBufferProxy* old_vbs[16] = {};
        IndexBufferProxy* old_ib = nullptr;
        VertexDeclProxy* old_decl = nullptr;
        RetainedStateBlockRefs old_rec;
        {
            std::lock_guard<std::mutex> lk(state_mtx_);
            stop_capture_locked(mark_complete);
            for (int i = 0; i < 16; ++i) {
                old_vbs[i] = streams_[i].proxy;
                streams_[i] = StreamBinding{};
            }
            old_ib = ib_proxy_;
            ib_proxy_ = nullptr;
            ib_ = nullptr;
            old_decl = decl_proxy_;
            decl_proxy_ = nullptr;
            decl_ = nullptr;
            fvf_ = 0;
            recording_state_block_ = false;
            old_rec = pending_sb_refs_;
            pending_sb_refs_ = RetainedStateBlockRefs{};
        }
        for (int i = 0; i < 16; ++i) {
            if (old_vbs[i]) old_vbs[i]->Release();
        }
        if (old_ib) old_ib->Release();
        if (old_decl) old_decl->Release();
        old_rec.clear_and_release();
    }

    static bool contains_u32(const std::vector<uint32_t>& vec, uint32_t v) {
        return std::find(vec.begin(), vec.end(), v) != vec.end();
    }

    static std::string format_u32_json_array(const std::vector<uint32_t>& vec) {
        std::string s = "[";
        for (size_t i = 0; i < vec.size(); ++i) {
            if (i > 0) s += ",";
            s += std::to_string(vec[i]);
        }
        s += "]";
        return s;
    }

    void start_capture_locked(const std::string& clean_out) {
        if (!ensure_dir_recursive(clean_out)) return;
        // Re-verify canonical destination after creation (protects against TOCTOU / reparse).
        if (!validate_capture_config()) return;

        DWORD pid = GetCurrentProcessId();
        std::string run_dir;
        bool created = false;
        for (int attempt = 0; attempt < 128; ++attempt) {
            uint32_t seq = g_run_seq.fetch_add(1);
            char sub[96];
            std::snprintf(sub, sizeof(sub), "\\run_%lu_%04u_frame_%06u", static_cast<unsigned long>(pid), seq, frame_);
            std::string candidate = clean_out + sub;
            if (CreateDirectoryA(candidate.c_str(), nullptr)) {
                run_dir = candidate;
                created = true;
                break;
            }
        }
        if (!created) return;

        frame_dir_ = run_dir;
        last_run_dir_ = run_dir;
        std::string jsonl_path = frame_dir_ + "\\draws.jsonl";
        draws_fp_ = std::fopen(jsonl_path.c_str(), "wb");
        written_vb_slices_.clear();
        written_ib_slices_.clear();
        draws_recorded_ = 0;
        draws_rejected_ = 0;
        capture_io_error_ = (draws_fp_ == nullptr);
        capturing_ = (draws_fp_ != nullptr);
    }

    void stop_capture_locked(bool complete) noexcept {
        if (!capturing_) return;
        if (draws_fp_) {
            if (std::fflush(draws_fp_) != 0 || std::ferror(draws_fp_) != 0) {
                capture_io_error_ = true;
            }
            if (std::fclose(draws_fp_) != 0) {
                capture_io_error_ = true;
            }
            draws_fp_ = nullptr;
        }
        bool done_ok = false;
        try {
            bool ok = complete && !capture_io_error_;
            std::string strides_json = format_u32_json_array(g_cfg.allowed_strides);
            std::string prims_json = format_u32_json_array(g_cfg.allowed_prim_types);
            char meta_buf[1024];
            int n = std::snprintf(
                meta_buf, sizeof(meta_buf),
                "{\"tool\":\"d3d9_geom/2\",\"schema_version\":2,\"frame\":%u,\"complete\":%s,\"io_error\":%s,"
                "\"draws_recorded\":%u,\"draws_rejected\":%u,\"vbs_written\":%zu,\"ibs_written\":%zu,"
                "\"filters\":{\"allowed_strides\":%s,\"allowed_prim_types\":%s,\"min_vertices\":%u,\"require_decl\":true},"
                "\"shaders_captured\":false,\"textures_captured\":false,\"shader_constants_captured\":false}\n",
                frame_, ok ? "true" : "false", capture_io_error_ ? "true" : "false",
                draws_recorded_, draws_rejected_, written_vb_slices_.size(), written_ib_slices_.size(),
                strides_json.c_str(), prims_json.c_str(), g_cfg.min_vertices);
            bool meta_ok = (n > 0 && static_cast<size_t>(n) < sizeof(meta_buf)) &&
                           write_text_file(frame_dir_ + "\\meta.json", std::string(meta_buf, static_cast<size_t>(n)));
            if (ok && meta_ok) {
                done_ok = write_text_file(frame_dir_ + "\\done.flag", "d3d9_geom/2 ok\n");
                if (!done_ok) {
                    write_text_file(frame_dir_ + "\\incomplete.flag", "done_flag_write_failed\n");
                }
            } else {
                write_text_file(frame_dir_ + "\\incomplete.flag", complete ? "io_error\n" : "aborted\n");
            }
        } catch (...) {
            capture_io_error_ = true;
            done_ok = false;
        }
        capturing_ = false;
        captured_any_ = captured_any_ || done_ok;
    }

    void mark_tracking_compromised() noexcept {
        std::lock_guard<std::mutex> lk(state_mtx_);
        tracking_compromised_ = true;
        if (capturing_) {
            capture_io_error_ = true;
            stop_capture_locked(false);
        }
    }

    void record_draw(bool indexed, D3DPRIMITIVETYPE ptype, INT base_vtx, UINT min_vtx, UINT num_vtx, UINT start_idx, UINT prim_cnt) noexcept {
        try {
            record_draw_impl(indexed, ptype, base_vtx, min_vtx, num_vtx, start_idx, prim_cnt);
        } catch (...) {
            std::lock_guard<std::mutex> lk(state_mtx_);
            if (capturing_) {
                capture_io_error_ = true;
            }
        }
    }

    void record_draw_impl(bool indexed, D3DPRIMITIVETYPE ptype, INT base_vtx, UINT min_vtx, UINT num_vtx, UINT start_idx, UINT prim_cnt) {
        std::lock_guard<std::mutex> lk(state_mtx_);
        if (!capturing_ || !draws_fp_ || tracking_compromised_) return;

        // Fail-closed filter checks:
        // 1. Allowed strides must be explicitly configured.
        // 2. Primitive topology must be a permitted triangle topology.
        // 3. A validated single-stream POSITION0 vertex declaration is ALWAYS mandatory;
        //    only byte ranges covered by declared elements are copied into zero-padded output.
        const auto& s0 = streams_[0];
        if (!s0.vb || g_cfg.allowed_strides.empty() || !contains_u32(g_cfg.allowed_strides, s0.stride)) {
            draws_rejected_ += 1;
            return;
        }
        if (!contains_u32(g_cfg.allowed_prim_types, static_cast<uint32_t>(ptype))) {
            draws_rejected_ += 1;
            return;
        }
        uint64_t expected_idx_cnt = 0;
        if (!prim_vertex_count(ptype, prim_cnt, &expected_idx_cnt)) {
            draws_rejected_ += 1;
            return;
        }
        DeclByteRange decl_ranges[64] = {};
        size_t decl_range_count = 0;
        if (!g_cfg.require_decl || !decl_ ||
            !validate_stream0_declaration(decl_->elements, s0.stride, decl_ranges, &decl_range_count, 64)) {
            draws_rejected_ += 1;
            return;
        }

        // Extract exact referenced indices (for DIP) and exact referenced vertices (for DIP/DP).
        // Sparse indexed draws are compacted to ONLY their unique referenced vertices with
        // remapped 0..K-1 indices, and every output vertex is zero-initialized with ONLY
        // validated declaration element byte ranges copied so ZERO unreferenced vertices or
        // undeclared padding bytes ever touch disk.
        uint32_t ib_id = 0;
        uint64_t ib_gen = 0;
        uint32_t ib_fmt = 0;
        uint64_t ib_slice_off = 0;
        std::vector<uint8_t> ib_out_bytes;
        bool vb_compacted = false;
        bool ib_remapped = false;
        int64_t vb_first_vertex = 0;
        uint64_t vb_vertex_count = 0;
        std::vector<int64_t> unique_verts;
        uint64_t transient_phase1_bytes = 0;

        if (indexed) {
            if (!ib_ || num_vtx == 0) {
                draws_rejected_ += 1;
                return;
            }
            std::vector<int64_t> resolved_indices;
            uint64_t elem_size = 0;
            {
                std::lock_guard<std::mutex> ilk(ib_->mtx);
                if (!ib_->tracked) {
                    draws_rejected_ += 1;
                    return;
                }
                ib_id = ib_->id;
                ib_gen = ib_->generation;
                ib_fmt = static_cast<uint32_t>(ib_->format);
                elem_size = (ib_->format == D3DFMT_INDEX16) ? 2ull
                          : (ib_->format == D3DFMT_INDEX32) ? 4ull
                                                            : 0ull;
                if (elem_size == 0) {
                    draws_rejected_ += 1;
                    return;
                }
                uint64_t ib_slice_bytes = 0;
                if (!checked_mul_u64(static_cast<uint64_t>(start_idx), elem_size, &ib_slice_off) ||
                    !checked_mul_u64(expected_idx_cnt, elem_size, &ib_slice_bytes) ||
                    !fits_size_t(ib_slice_off) || !fits_size_t(ib_slice_bytes) ||
                    ib_slice_off > ib_->bytes.size() ||
                    ib_slice_bytes > ib_->bytes.size() - ib_slice_off ||
                    !ib_->range_is_valid_locked(static_cast<size_t>(ib_slice_off), static_cast<size_t>(ib_slice_bytes))) {
                    draws_rejected_ += 1;
                    return;
                }

                // Bound worst-case transient scratch BEFORE allocating resolved_indices / unique_verts / ib_out_bytes.
                uint64_t resolved_bytes = 0;
                uint64_t ib_worst_bytes = 0;
                uint64_t two_resolved = 0;
                if (!checked_mul_u64(expected_idx_cnt, sizeof(int64_t), &resolved_bytes) ||
                    !checked_mul_u64(expected_idx_cnt, 4ull, &ib_worst_bytes) ||
                    !checked_add_u64(resolved_bytes, resolved_bytes, &two_resolved) ||
                    !checked_add_u64(two_resolved, ib_worst_bytes, &transient_phase1_bytes) ||
                    !fits_size_t(expected_idx_cnt) ||
                    !fits_size_t(transient_phase1_bytes) ||
                    transient_phase1_bytes > g_cfg.max_scratch_bytes) {
                    draws_rejected_ += 1;
                    return;
                }

                resolved_indices.reserve(static_cast<size_t>(expected_idx_cnt));
                uint64_t idx_lo = static_cast<uint64_t>(min_vtx);
                uint64_t idx_hi = idx_lo + static_cast<uint64_t>(num_vtx);
                for (uint64_t k = 0; k < expected_idx_cnt; ++k) {
                    uint32_t raw_idx = 0;
                    size_t pos = static_cast<size_t>(ib_slice_off + k * elem_size);
                    if (elem_size == 2) {
                        uint16_t v16 = 0;
                        std::memcpy(&v16, ib_->bytes.data() + pos, 2);
                        raw_idx = v16;
                    } else {
                        std::memcpy(&raw_idx, ib_->bytes.data() + pos, 4);
                    }
                    if (static_cast<uint64_t>(raw_idx) < idx_lo || static_cast<uint64_t>(raw_idx) >= idx_hi) {
                        draws_rejected_ += 1;
                        return;
                    }
                    int64_t resolved = static_cast<int64_t>(base_vtx) + static_cast<int64_t>(raw_idx);
                    if (resolved < 0) {
                        draws_rejected_ += 1;
                        return;
                    }
                    resolved_indices.push_back(resolved);
                }
                // Copy original IB bytes for the dense contiguous fast path.
                ib_out_bytes.assign(
                    ib_->bytes.begin() + static_cast<ptrdiff_t>(ib_slice_off),
                    ib_->bytes.begin() + static_cast<ptrdiff_t>(ib_slice_off + ib_slice_bytes));
            }

            unique_verts = resolved_indices;
            std::sort(unique_verts.begin(), unique_verts.end());
            unique_verts.erase(std::unique(unique_verts.begin(), unique_verts.end()), unique_verts.end());
            if (unique_verts.empty()) {
                draws_rejected_ += 1;
                return;
            }
            if (g_cfg.min_vertices > 0 && unique_verts.size() < g_cfg.min_vertices) {
                draws_rejected_ += 1;
                return;
            }

            int64_t v_min = unique_verts.front();
            int64_t v_max = unique_verts.back();
            uint64_t span = static_cast<uint64_t>(v_max - v_min) + 1ull;
            if (span == unique_verts.size()) {
                // Dense contiguous referenced range: zero interior gaps.
                vb_compacted = false;
                ib_remapped = false;
                vb_first_vertex = v_min;
                vb_vertex_count = span;
            } else {
                // Sparse draw with unreferenced interior holes: compact strictly to
                // unique_verts and emit remapped 0..K-1 local indices so zero unreferenced
                // interior vertex bytes reach disk.
                vb_compacted = true;
                ib_remapped = true;
                vb_first_vertex = 0;
                vb_vertex_count = unique_verts.size();
                if (unique_verts.size() <= 0xFFFFu && elem_size == 2) {
                    ib_fmt = static_cast<uint32_t>(D3DFMT_INDEX16);
                    ib_out_bytes.resize(static_cast<size_t>(expected_idx_cnt * 2ull));
                    for (size_t k = 0; k < resolved_indices.size(); ++k) {
                        auto it = std::lower_bound(unique_verts.begin(), unique_verts.end(), resolved_indices[k]);
                        uint16_t local = static_cast<uint16_t>(it - unique_verts.begin());
                        std::memcpy(ib_out_bytes.data() + k * 2, &local, 2);
                    }
                } else {
                    ib_fmt = static_cast<uint32_t>(D3DFMT_INDEX32);
                    ib_out_bytes.resize(static_cast<size_t>(expected_idx_cnt * 4ull));
                    for (size_t k = 0; k < resolved_indices.size(); ++k) {
                        auto it = std::lower_bound(unique_verts.begin(), unique_verts.end(), resolved_indices[k]);
                        uint32_t local = static_cast<uint32_t>(it - unique_verts.begin());
                        std::memcpy(ib_out_bytes.data() + k * 4, &local, 4);
                    }
                }
            }
        } else {
            if (base_vtx < 0) {
                draws_rejected_ += 1;
                return;
            }
            if (g_cfg.min_vertices > 0 && expected_idx_cnt < g_cfg.min_vertices) {
                draws_rejected_ += 1;
                return;
            }
            vb_first_vertex = static_cast<int64_t>(base_vtx);
            vb_vertex_count = expected_idx_cnt;
        }

        // Bound aggregate transient VB + IB scratch BEFORE allocating vb_out_bytes.
        uint64_t vb_out_size_u64 = 0;
        uint64_t aggregate_scratch = 0;
        if (!checked_mul_u64(vb_vertex_count, static_cast<uint64_t>(s0.stride), &vb_out_size_u64) ||
            !checked_add_u64(transient_phase1_bytes, vb_out_size_u64, &aggregate_scratch) ||
            !fits_size_t(vb_out_size_u64) ||
            aggregate_scratch > g_cfg.max_scratch_bytes) {
            draws_rejected_ += 1;
            return;
        }

        // Validate and copy ONLY declared vertex element byte ranges into zero-padded output
        // under s0.vb->mtx so ZERO undeclared padding bytes can ever reach disk.
        uint32_t vb_id = 0;
        uint64_t vb_gen = 0;
        uint64_t vb_slice_off = 0;
        std::vector<uint8_t> vb_out_bytes;
        {
            std::lock_guard<std::mutex> vlk(s0.vb->mtx);
            if (!s0.vb->tracked) {
                draws_rejected_ += 1;
                return;
            }
            vb_id = s0.vb->id;
            vb_gen = s0.vb->generation;
            vb_out_bytes.assign(static_cast<size_t>(vb_out_size_u64), 0);

            if (!vb_compacted) {
                uint64_t first_off = 0;
                if (!checked_mul_u64(static_cast<uint64_t>(vb_first_vertex), static_cast<uint64_t>(s0.stride), &first_off) ||
                    !checked_add_u64(static_cast<uint64_t>(s0.offset), first_off, &vb_slice_off) ||
                    !fits_size_t(vb_slice_off) ||
                    vb_slice_off > s0.vb->bytes.size() ||
                    vb_out_size_u64 > s0.vb->bytes.size() - vb_slice_off) {
                    draws_rejected_ += 1;
                    return;
                }
                for (uint64_t i = 0; i < vb_vertex_count; ++i) {
                    size_t src_v = static_cast<size_t>(vb_slice_off + i * static_cast<uint64_t>(s0.stride));
                    size_t dst_v = static_cast<size_t>(i * static_cast<uint64_t>(s0.stride));
                    for (size_t r = 0; r < decl_range_count; ++r) {
                        size_t roff = decl_ranges[r].offset;
                        size_t rsz = decl_ranges[r].size;
                        if (!s0.vb->range_is_valid_locked(src_v + roff, rsz)) {
                            draws_rejected_ += 1;
                            return;
                        }
                        std::memcpy(vb_out_bytes.data() + dst_v + roff, s0.vb->bytes.data() + src_v + roff, rsz);
                    }
                }
            } else {
                for (size_t i = 0; i < unique_verts.size(); ++i) {
                    uint64_t v_mul = 0;
                    uint64_t v_off = 0;
                    if (!checked_mul_u64(static_cast<uint64_t>(unique_verts[i]), static_cast<uint64_t>(s0.stride), &v_mul) ||
                        !checked_add_u64(static_cast<uint64_t>(s0.offset), v_mul, &v_off) ||
                        !fits_size_t(v_off) ||
                        v_off > s0.vb->bytes.size() ||
                        s0.stride > s0.vb->bytes.size() - v_off) {
                        draws_rejected_ += 1;
                        return;
                    }
                    size_t src_v = static_cast<size_t>(v_off);
                    size_t dst_v = i * static_cast<size_t>(s0.stride);
                    for (size_t r = 0; r < decl_range_count; ++r) {
                        size_t roff = decl_ranges[r].offset;
                        size_t rsz = decl_ranges[r].size;
                        if (!s0.vb->range_is_valid_locked(src_v + roff, rsz)) {
                            draws_rejected_ += 1;
                            return;
                        }
                        std::memcpy(vb_out_bytes.data() + dst_v + roff, s0.vb->bytes.data() + src_v + roff, rsz);
                    }
                }
            }
        }

        // Persist ONLY the exact validated declared VB bytes (keyed by decl id AND stride
        // so different declarations or strides on the same VB byte range never alias).
        char vb_name[128];
        if (!vb_compacted) {
            std::snprintf(
                vb_name, sizeof(vb_name), "vb_%u_g%llu_d%u_s%u_o%llu_n%llu.bin",
                vb_id,
                static_cast<unsigned long long>(vb_gen),
                decl_->id,
                s0.stride,
                static_cast<unsigned long long>(vb_slice_off),
                static_cast<unsigned long long>(vb_out_bytes.size()));
        } else {
            std::snprintf(
                vb_name, sizeof(vb_name), "vb_%u_g%llu_d%u_s%u_c%u_n%llu.bin",
                vb_id,
                static_cast<unsigned long long>(vb_gen),
                decl_->id,
                s0.stride,
                draws_recorded_,
                static_cast<unsigned long long>(vb_out_bytes.size()));
        }
        std::string vb_file(vb_name);
        if (written_vb_slices_.insert(vb_file).second) {
            if (!write_binary_file(frame_dir_ + "\\" + vb_file, vb_out_bytes.data(), vb_out_bytes.size())) {
                capture_io_error_ = true;
                return;
            }
        }

        std::string ib_file;
        if (indexed) {
            char ib_name[128];
            if (!ib_remapped) {
                std::snprintf(
                    ib_name, sizeof(ib_name), "ib_%u_g%llu_o%llu_n%llu.bin",
                    ib_id,
                    static_cast<unsigned long long>(ib_gen),
                    static_cast<unsigned long long>(ib_slice_off),
                    static_cast<unsigned long long>(ib_out_bytes.size()));
            } else {
                std::snprintf(
                    ib_name, sizeof(ib_name), "ib_%u_g%llu_r%u_n%llu.bin",
                    ib_id,
                    static_cast<unsigned long long>(ib_gen),
                    draws_recorded_,
                    static_cast<unsigned long long>(ib_out_bytes.size()));
            }
            ib_file = ib_name;
            if (written_ib_slices_.insert(ib_file).second) {
                if (!write_binary_file(frame_dir_ + "\\" + ib_file, ib_out_bytes.data(), ib_out_bytes.size())) {
                    capture_io_error_ = true;
                    return;
                }
            }
        }

        int w1 = std::fprintf(
            draws_fp_,
            "{\"draw_index\":%u,\"kind\":\"%s\",\"prim_type\":%u,\"base_vertex_index\":%d,"
            "\"min_vertex_index\":%u,\"num_vertices\":%u,\"start_index\":%u,\"prim_count\":%u,"
            "\"stream0_vb_id\":%u,\"stream0_vb_gen\":%llu,\"stream0_vb_file\":\"%s\","
            "\"vb_compacted\":%s,\"vb_slice_first_vertex\":%lld,\"vb_slice_vertex_count\":%llu,\"vb_slice_bytes\":%llu,"
            "\"stream0_offset\":%u,\"stream0_stride\":%u,\"fvf\":%u,"
            "\"ib_id\":%u,\"ib_gen\":%llu,\"ib_file\":\"%s\",\"ib_remapped\":%s,\"ib_format\":%u,\"ib_index_count\":%llu,\"decl\":[",
            draws_recorded_, indexed ? "DIP" : "DP", static_cast<unsigned>(ptype), base_vtx,
            min_vtx, num_vtx, start_idx, prim_cnt,
            vb_id, static_cast<unsigned long long>(vb_gen), vb_file.c_str(),
            vb_compacted ? "true" : "false",
            static_cast<long long>(vb_first_vertex), static_cast<unsigned long long>(vb_vertex_count),
            static_cast<unsigned long long>(vb_out_bytes.size()),
            s0.offset, s0.stride, static_cast<unsigned>(fvf_),
            ib_id, static_cast<unsigned long long>(ib_gen), ib_file.c_str(),
            ib_remapped ? "true" : "false",
            ib_fmt,
            indexed ? static_cast<unsigned long long>(expected_idx_cnt) : 0ull);
        if (w1 < 0) capture_io_error_ = true;
        if (decl_) {
            bool first = true;
            for (const auto& e : decl_->elements) {
                if (e.Stream == 0xFF || e.Type == D3DDECLTYPE_UNUSED) break;
                if (!first && std::fputc(',', draws_fp_) == EOF) capture_io_error_ = true;
                first = false;
                if (std::fprintf(
                        draws_fp_,
                        "{\"stream\":%u,\"offset\":%u,\"type\":%u,\"method\":%u,\"usage\":%u,\"usage_index\":%u}",
                        e.Stream, e.Offset, e.Type, e.Method, e.Usage, e.UsageIndex) < 0) {
                    capture_io_error_ = true;
                }
            }
        }
        if (std::fprintf(draws_fp_, "]}\n") < 0) capture_io_error_ = true;
        draws_recorded_ += 1;
    }

    IDirect3DDevice9* real_;
    Direct3D9Proxy* d3d_;
    std::shared_ptr<DeviceLifetime> lifetime_;
    std::atomic<ULONG> refs_;

    std::mutex state_mtx_;
    StreamBinding streams_[16];
    std::shared_ptr<BufferShadow> ib_;
    IndexBufferProxy* ib_proxy_ = nullptr;
    std::shared_ptr<DeclShadow> decl_;
    VertexDeclProxy* decl_proxy_ = nullptr;
    DWORD fvf_ = 0;
    bool recording_state_block_ = false;
    RetainedStateBlockRefs pending_sb_refs_;

    uint32_t frame_ = 0;
    bool capturing_ = false;
    bool tracking_compromised_ = false;
    bool captured_any_ = false;
    bool capture_io_error_ = false;
    std::string frame_dir_;
    std::string last_run_dir_;
    FILE* draws_fp_ = nullptr;
    uint32_t draws_recorded_ = 0;
    uint32_t draws_rejected_ = 0;
    std::unordered_set<std::string> written_vb_slices_;
    std::unordered_set<std::string> written_ib_slices_;
};

// ---------------------------------------------------------------------------
// IDirect3D9 proxy
// ---------------------------------------------------------------------------
class Direct3D9Proxy final : public IDirect3D9 {
public:
    explicit Direct3D9Proxy(IDirect3D9* real) : real_(real), refs_(1) {}

    STDMETHOD(QueryInterface)(REFIID riid, void** ppvObj) override {
        if (!ppvObj) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IDirect3D9) {
            AddRef();
            *ppvObj = this;
            return S_OK;
        }
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() override {
        real_->AddRef();
        return ++refs_;
    }
    STDMETHOD_(ULONG, Release)() override {
        ULONG r = --refs_;
        if (r == 0) {
            auto* real = real_;
            delete this;
            real->Release();
            return 0;
        }
        real_->Release();
        return r;
    }

    STDMETHOD(RegisterSoftwareDevice)(void* pInitializeFunction) override { return real_->RegisterSoftwareDevice(pInitializeFunction); }
    STDMETHOD_(UINT, GetAdapterCount)() override { return real_->GetAdapterCount(); }
    STDMETHOD(GetAdapterIdentifier)(UINT Adapter, DWORD Flags, D3DADAPTER_IDENTIFIER9* pIdentifier) override { return real_->GetAdapterIdentifier(Adapter, Flags, pIdentifier); }
    STDMETHOD_(UINT, GetAdapterModeCount)(UINT Adapter, D3DFORMAT Format) override { return real_->GetAdapterModeCount(Adapter, Format); }
    STDMETHOD(EnumAdapterModes)(UINT Adapter, D3DFORMAT Format, UINT Mode, D3DDISPLAYMODE* pMode) override { return real_->EnumAdapterModes(Adapter, Format, Mode, pMode); }
    STDMETHOD(GetAdapterDisplayMode)(UINT Adapter, D3DDISPLAYMODE* pMode) override { return real_->GetAdapterDisplayMode(Adapter, pMode); }
    STDMETHOD(CheckDeviceType)(UINT Adapter, D3DDEVTYPE DevType, D3DFORMAT AdapterFormat, D3DFORMAT BackBufferFormat, BOOL bWindowed) override { return real_->CheckDeviceType(Adapter, DevType, AdapterFormat, BackBufferFormat, bWindowed); }
    STDMETHOD(CheckDeviceFormat)(UINT Adapter, D3DDEVTYPE DeviceType, D3DFORMAT AdapterFormat, DWORD Usage, D3DRESOURCETYPE RType, D3DFORMAT CheckFormat) override { return real_->CheckDeviceFormat(Adapter, DeviceType, AdapterFormat, Usage, RType, CheckFormat); }
    STDMETHOD(CheckDeviceMultiSampleType)(UINT Adapter, D3DDEVTYPE DeviceType, D3DFORMAT SurfaceFormat, BOOL Windowed, D3DMULTISAMPLE_TYPE MultiSampleType, DWORD* pQualityLevels) override { return real_->CheckDeviceMultiSampleType(Adapter, DeviceType, SurfaceFormat, Windowed, MultiSampleType, pQualityLevels); }
    STDMETHOD(CheckDepthStencilMatch)(UINT Adapter, D3DDEVTYPE DeviceType, D3DFORMAT AdapterFormat, D3DFORMAT RenderTargetFormat, D3DFORMAT DepthStencilFormat) override { return real_->CheckDepthStencilMatch(Adapter, DeviceType, AdapterFormat, RenderTargetFormat, DepthStencilFormat); }
    STDMETHOD(CheckDeviceFormatConversion)(UINT Adapter, D3DDEVTYPE DeviceType, D3DFORMAT SourceFormat, D3DFORMAT TargetFormat) override { return real_->CheckDeviceFormatConversion(Adapter, DeviceType, SourceFormat, TargetFormat); }
    STDMETHOD(GetDeviceCaps)(UINT Adapter, D3DDEVTYPE DeviceType, D3DCAPS9* pCaps) override { return real_->GetDeviceCaps(Adapter, DeviceType, pCaps); }
    STDMETHOD_(HMONITOR, GetAdapterMonitor)(UINT Adapter) override { return real_->GetAdapterMonitor(Adapter); }

    STDMETHOD(CreateDevice)(
        UINT Adapter, D3DDEVTYPE DeviceType, HWND hFocusWindow, DWORD BehaviorFlags,
        D3DPRESENT_PARAMETERS* pPresentationParameters, IDirect3DDevice9** ppReturnedDeviceInterface) override {
        IDirect3DDevice9* inner = nullptr;
        HRESULT hr = real_->CreateDevice(Adapter, DeviceType, hFocusWindow, BehaviorFlags, pPresentationParameters, &inner);
        if (SUCCEEDED(hr) && inner && ppReturnedDeviceInterface) {
            try {
                *ppReturnedDeviceInterface = new DeviceProxy(inner, this);
            } catch (...) {
                *ppReturnedDeviceInterface = inner;
            }
        } else if (ppReturnedDeviceInterface) {
            *ppReturnedDeviceInterface = inner;
        }
        return hr;
    }

private:
    IDirect3D9* real_;
    std::atomic<ULONG> refs_;
};

DeviceProxy* DeviceLifetime::lock_addref() {
    std::lock_guard<std::mutex> lk(mtx);
    if (dev && dev->try_addref()) {
        return dev;
    }
    return nullptr;
}

DeviceProxy::DeviceProxy(IDirect3DDevice9* real, Direct3D9Proxy* d3d)
    : real_(real), d3d_(d3d), lifetime_(std::make_shared<DeviceLifetime>()), refs_(1) {
    lifetime_->dev = this;
    if (d3d_) d3d_->AddRef();
}

DeviceProxy::~DeviceProxy() {
    lifetime_->detach();
    clear_all_bindings(false);
    if (d3d_) d3d_->Release();
}

HRESULT STDMETHODCALLTYPE VertexDeclProxy::GetDevice(IDirect3DDevice9** ppDevice) {
    if (!ppDevice) return D3DERR_INVALIDCALL;
    if (DeviceProxy* dev = dev_life_->lock_addref()) {
        *ppDevice = dev;
        return S_OK;
    }
    return real_->GetDevice(ppDevice);
}

HRESULT STDMETHODCALLTYPE VertexBufferProxy::GetDevice(IDirect3DDevice9** ppDevice) {
    if (!ppDevice) return D3DERR_INVALIDCALL;
    if (DeviceProxy* dev = dev_life_->lock_addref()) {
        *ppDevice = dev;
        return S_OK;
    }
    return real_->GetDevice(ppDevice);
}

HRESULT STDMETHODCALLTYPE IndexBufferProxy::GetDevice(IDirect3DDevice9** ppDevice) {
    if (!ppDevice) return D3DERR_INVALIDCALL;
    if (DeviceProxy* dev = dev_life_->lock_addref()) {
        *ppDevice = dev;
        return S_OK;
    }
    return real_->GetDevice(ppDevice);
}

HRESULT STDMETHODCALLTYPE StateBlockProxy::GetDevice(IDirect3DDevice9** ppDevice) {
    if (!ppDevice) return D3DERR_INVALIDCALL;
    if (DeviceProxy* dev = dev_life_->lock_addref()) {
        *ppDevice = dev;
        return S_OK;
    }
    return real_->GetDevice(ppDevice);
}

HRESULT STDMETHODCALLTYPE StateBlockProxy::Capture() {
    HRESULT hr = real_->Capture();
    if (SUCCEEDED(hr)) {
        if (DeviceProxy* dev = dev_life_->lock_addref()) {
            std::lock_guard<std::mutex> lk(sb_mtx_);
            dev->refresh_state_block_retained(retained_);
            dev->Release();
        }
    }
    return hr;
}

HRESULT STDMETHODCALLTYPE StateBlockProxy::Apply() {
    HRESULT hr = real_->Apply();
    if (SUCCEEDED(hr)) {
        if (DeviceProxy* dev = dev_life_->lock_addref()) {
            dev->reconcile_bindings_from_real();
            dev->Release();
        }
    }
    return hr;
}

HRESULT STDMETHODCALLTYPE DeviceProxy::GetDirect3D(IDirect3D9** ppD3D9) {
    if (!ppD3D9) return D3DERR_INVALIDCALL;
    if (!d3d_) return real_->GetDirect3D(ppD3D9);
    d3d_->AddRef();
    *ppD3D9 = d3d_;
    return S_OK;
}

}  // namespace d3d9_geom

#ifndef D3D9_GEOM_TESTING
// ---------------------------------------------------------------------------
// Public Direct3D 9 DLL exports
// ---------------------------------------------------------------------------
extern "C" {

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        d3d9_geom::g_self_module = hinst;
        DisableThreadLibraryCalls(hinst);
        d3d9_geom::load_config();
    }
    return TRUE;
}

IDirect3D9* WINAPI Proxy_Direct3DCreate9(UINT SDKVersion) {
    if (!d3d9_geom::ensure_real_d3d9()) return nullptr;
    using Fn = IDirect3D9* (WINAPI*)(UINT);
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "Direct3DCreate9"));
    if (!fn) return nullptr;
    IDirect3D9* real = fn(SDKVersion);
    if (!real) return nullptr;
    try {
        return new d3d9_geom::Direct3D9Proxy(real);
    } catch (const std::bad_alloc&) {
        return real;
    }
}

HRESULT WINAPI Proxy_Direct3DCreate9Ex(UINT SDKVersion, IDirect3D9Ex** ppD3D) {
    if (!d3d9_geom::ensure_real_d3d9()) return E_FAIL;
    using Fn = HRESULT (WINAPI*)(UINT, IDirect3D9Ex**);
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "Direct3DCreate9Ex"));
    return fn ? fn(SDKVersion, ppD3D) : E_NOTIMPL;
}

int WINAPI Proxy_D3DPERF_BeginEvent(D3DCOLOR col, LPCWSTR wszName) {
    if (!d3d9_geom::ensure_real_d3d9()) return 0;
    using Fn = int (WINAPI*)(D3DCOLOR, LPCWSTR);
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_BeginEvent"));
    return fn ? fn(col, wszName) : 0;
}

int WINAPI Proxy_D3DPERF_EndEvent() {
    if (!d3d9_geom::ensure_real_d3d9()) return 0;
    using Fn = int (WINAPI*)();
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_EndEvent"));
    return fn ? fn() : 0;
}

void WINAPI Proxy_D3DPERF_SetMarker(D3DCOLOR col, LPCWSTR wszName) {
    if (!d3d9_geom::ensure_real_d3d9()) return;
    using Fn = void (WINAPI*)(D3DCOLOR, LPCWSTR);
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_SetMarker"));
    if (fn) fn(col, wszName);
}

void WINAPI Proxy_D3DPERF_SetRegion(D3DCOLOR col, LPCWSTR wszName) {
    if (!d3d9_geom::ensure_real_d3d9()) return;
    using Fn = void (WINAPI*)(D3DCOLOR, LPCWSTR);
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_SetRegion"));
    if (fn) fn(col, wszName);
}

BOOL WINAPI Proxy_D3DPERF_QueryRepeatFrame() {
    if (!d3d9_geom::ensure_real_d3d9()) return FALSE;
    using Fn = BOOL (WINAPI*)();
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_QueryRepeatFrame"));
    return fn ? fn() : FALSE;
}

void WINAPI Proxy_D3DPERF_SetOptions(DWORD dwOptions) {
    if (!d3d9_geom::ensure_real_d3d9()) return;
    using Fn = void (WINAPI*)(DWORD);
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_SetOptions"));
    if (fn) fn(dwOptions);
}

DWORD WINAPI Proxy_D3DPERF_GetStatus() {
    if (!d3d9_geom::ensure_real_d3d9()) return 0;
    using Fn = DWORD (WINAPI*)();
    auto fn = reinterpret_cast<Fn>(GetProcAddress(d3d9_geom::g_real_d3d9, "D3DPERF_GetStatus"));
    return fn ? fn() : 0;
}

}  // extern "C"
#endif
