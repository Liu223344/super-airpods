// Equalizer APO 1.4 calls the VeSTige VST2 ABI on planar float buffers. All
// spatial processing lives in the same OpenAL Soft adapter as the app's mixer.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <sddl.h>
#include <objbase.h>
#include <aeffectx.h>
#include <atomic>
#include <bit>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <new>

extern "C" IMAGE_DOS_HEADER __ImageBase;

namespace {
// Keep in sync with wair-win/src/spatial_pose.rs. Only the plugin creates the
// mapping. A service in session zero uses the global namespace by default. The
// desktop configuration editor gets its own session-local, unconnected copy.
struct PosePage {
    uint64_t signature;
    uint64_t angles;
    uint64_t published_ms;
    uint64_t ready_ms;
    uint64_t rendered_ms;
    uint64_t frames;
};
static_assert(sizeof(PosePage) == 48 && std::atomic_ref<uint64_t>::is_always_lock_free);
constexpr uint64_t signature = 0x31505357; // WSP1
struct Angles { float yaw, pitch; };

struct Mapping {
    HANDLE file = nullptr;
    PosePage* view = nullptr;

    void reset() {
        if (view) UnmapViewOfFile(view);
        if (file) CloseHandle(file);
        view = nullptr;
        file = nullptr;
    }
    ~Mapping() { reset(); }
    void open(const GUID& id);
};

void Mapping::open(const GUID& id) {
    DWORD session;
    if (!ProcessIdToSessionId(GetCurrentProcessId(), &session)) return;
    wchar_t name[80];
    wcscpy_s(name, session == 0 ? L"Global\\WAirSpatialPose.v1." : L"Local\\WAirSpatialPose.v1.");
    if (!StringFromGUID2(id, name + wcslen(name), 39)) return;
    // SYSTEM and LocalService host the effect. Interactive apps only need
    // SECTION_MAP_READ | SECTION_MAP_WRITE, including at medium integrity.
    PSECURITY_DESCRIPTOR descriptor = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
            L"D:P(A;;GA;;;SY)(A;;GA;;;LS)(A;;0x6;;;IU)S:(ML;;NW;;;ME)",
            SDDL_REVISION_1, &descriptor, nullptr)) return;
    SECURITY_ATTRIBUTES security{sizeof(security), descriptor, FALSE};
    // Keep the handle as well as the view. The name goes away at last handle close.
    file = CreateFileMappingW(INVALID_HANDLE_VALUE, &security, PAGE_READWRITE, 0, sizeof(PosePage), name);
    const bool created = GetLastError() != ERROR_ALREADY_EXISTS;
    LocalFree(descriptor);
    if (!file) return;
    view = static_cast<PosePage*>(MapViewOfFile(file, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(PosePage)));
    if (view && created) std::atomic_ref(view->signature).store(signature);
}

// Load beside this plugin, even when hosted in the Windows audio engine.
HMODULE load_adapter() {
    wchar_t path[MAX_PATH];
    DWORD length = GetModuleFileNameW(reinterpret_cast<HMODULE>(&__ImageBase), path, MAX_PATH);
    if (!length || length >= MAX_PATH) return nullptr;
    auto file = wcsrchr(path, L'\\');
    constexpr wchar_t dll[] = L"wair_openal.dll";
    if (!file || file + 1 - path + _countof(dll) > MAX_PATH) return nullptr;
    std::memcpy(file + 1, dll, sizeof(dll));
    return LoadLibraryExW(path, nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
}

struct Plugin {
    AEffect effect{};
    audioMasterCallback host;
    std::mutex mutex;
    GUID endpoint{};
    Mapping mapping;
    HMODULE library = nullptr;
    void* renderer = nullptr;
    int (*render)(void*, const float*, float*, int, float, float) = nullptr;
    void (*destroy)(void*) = nullptr;
    std::unique_ptr<float[]> scratch;
    int capacity = 0;
    bool running = false;

    ~Plugin() {
        if (renderer) destroy(renderer);
        if (library) FreeLibrary(library);
    }

    void set_rate(float rate) {
        if (renderer) destroy(renderer);
        renderer = nullptr;
        if (!(rate >= 32000 && rate <= 192000)) return;
        if (!library) library = load_adapter();
        if (!library) return;
        auto create = reinterpret_cast<void* (*)(int)>(GetProcAddress(library, "wair_openal_create"));
        render = reinterpret_cast<decltype(render)>(GetProcAddress(library, "wair_openal_render"));
        destroy = reinterpret_cast<decltype(destroy)>(GetProcAddress(library, "wair_openal_destroy"));
        if (create && render && destroy) renderer = create(static_cast<int>(rate));
    }

    // No blocking, allocations or device enumeration on the audio callback.
    bool process(float** input, float** output, int count) {
        std::unique_lock guard(mutex, std::try_to_lock);
        if (!guard || !running || !renderer || !scratch || count > capacity || !mapping.view) return false;
        auto page = mapping.view;
        if (std::atomic_ref(page->signature).load() != signature) return false;
        const auto published = std::atomic_ref(page->published_ms).load();
        const auto now = GetTickCount64();
        if (!published || now - published > 2000) {
            // Let the app move processing out of its mixer before enabling HRTF.
            std::atomic_ref(page->ready_ms).store(now);
            std::atomic_ref(page->rendered_ms).store(0);
            return false;
        }
        const auto pose = std::bit_cast<Angles>(std::atomic_ref(page->angles).load());
        if (!(std::abs(pose.yaw) <= 90 && std::abs(pose.pitch) <= 90)) return false;
        float* in = scratch.get();
        float* out = in + 2 * capacity;
        for (int i = 0; i < count; ++i) {
            in[2 * i] = input[0][i];
            in[2 * i + 1] = input[1][i];
        }
        if (!render(renderer, in, out, count, pose.yaw, pose.pitch)) {
            std::atomic_ref(page->ready_ms).store(0);
            std::atomic_ref(page->rendered_ms).store(0);
            return false;
        }
        for (int i = 0; i < count; ++i) {
            output[0][i] = out[2 * i];
            output[1][i] = out[2 * i + 1];
        }
        std::atomic_ref(page->frames).fetch_add(count);
        std::atomic_ref(page->rendered_ms).store(now);
        std::atomic_ref(page->ready_ms).store(now);
        return true;
    }
};

void process(AEffect* effect, float** input, float** output, int count) noexcept {
    if (count <= 0 || !input || !output) return;
    if (input[0] && input[1] && output[0] && output[1] &&
        static_cast<Plugin*>(effect->ptr3)->process(input, output, count)) return;
    for (int c = 0; c < 2; ++c) {
        if (output[c] && input[c] && output[c] != input[c]) std::memcpy(output[c], input[c], count * sizeof(float));
    }
}

intptr_t dispatch(AEffect* effect, int opcode, int, intptr_t value, void* ptr, float opt) noexcept {
    auto plugin = static_cast<Plugin*>(effect->ptr3);
    if (opcode == effClose) {
        delete plugin;
        return 1;
    }
    std::lock_guard guard(plugin->mutex);
    switch (opcode) {
    case effOpen: return 1;
    case effSetSampleRate:
        plugin->set_rate(opt);
        return 1;
    case effSetBlockSize:
        plugin->capacity = value > 0 && value <= 65536 ? static_cast<int>(value) : 0;
        plugin->scratch.reset(new (std::nothrow) float[4 * plugin->capacity]);
        return 1;
    case effSetChunk:
        // The config's Device selector and ChunkData carry the same endpoint GUID.
        plugin->mapping.reset();
        plugin->endpoint = {};
        if (!ptr || value != sizeof(GUID)) return 0;
        std::memcpy(&plugin->endpoint, ptr, sizeof(GUID));
        if (plugin->endpoint == GUID_NULL) return 0;
        plugin->mapping.open(plugin->endpoint);
        return 1;
    case effGetChunk:
        if (!ptr) return 0;
        *static_cast<void**>(ptr) = &plugin->endpoint;
        return sizeof(GUID);
    case effMainsChanged:
    case effStartProcess:
        plugin->running = (opcode == effStartProcess || value) &&
            !plugin->host(effect, audioMasterPinConnected, 1, 0, nullptr, 0);
        return 1;
    case effStopProcess:
        plugin->running = false;
        return 1;
    case effGetEffectName:
    case effGetProductString:
        if (!ptr) return 0;
        std::memcpy(ptr, "WAir Spatial", sizeof("WAir Spatial"));
        return 1;
    case effGetVendorString:
        if (!ptr) return 0;
        std::memcpy(ptr, "super-airpods", sizeof("super-airpods"));
        return 1;
    case effGetVendorVersion: return 1;
    case effGetVstVersion: return 2400;
    case effGetPlugCategory: return kPlugCategSpacializer;
    case effCanDo: return ptr && !std::strcmp(static_cast<const char*>(ptr), "2in2out");
    default: return 0;
    }
}
} // namespace

extern "C" __declspec(dllexport) AEffect* VSTPluginMain(audioMasterCallback host) {
    if (!host) return nullptr;
    auto plugin = new (std::nothrow) Plugin;
    if (!plugin) return nullptr;
    plugin->host = host;
    auto& effect = plugin->effect;
    effect.magic = kEffectMagic;
    effect.uniqueID = CCONST('W', 'A', 'S', 'p');
    effect.version = 1;
    effect.numInputs = effect.numOutputs = 2;
    effect.flags = effFlagsCanReplacing | effFlagsProgramChunks;
    effect.ptr3 = plugin; // The host owns effect.user.
    effect.dispatcher = dispatch;
    effect.process = effect.processReplacing = process;
    effect.setParameter = [](AEffect*, int, float) {};
    effect.getParameter = [](AEffect*, int) { return 0.0f; };
    return &effect;
}
