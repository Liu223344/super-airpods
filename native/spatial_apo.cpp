// Windows loads this audio processing object (APO) into audiodg.exe on the
// AirPods render endpoint. It hands the post-mix stereo stream to the same
// OpenAL Soft adapter the app's mixer uses, so every sound Windows sends to
// the pair (browsers, players, system sounds) gets the same HRTF.
//
// COM aggregation, class registration and the audio-thread rules follow the
// GPL-3.0 project nnyj/virtual-surround-sound (apo/src/vss_apo.cpp). No audio
// processing code is taken from it; the HRTF itself is OpenAL Soft's.
//
// Shared pose page: created here, opened by the desktop app (wair-win).
// Keep in sync with crates/wair-win/src/spatial_pose.rs.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <initguid.h>
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <audioenginebaseapo.h>
#include <audioengineextensionapo.h>
#include <ksmedia.h>
#include <sddl.h>
#include <atomic>
#include <bit>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <new>

extern "C" IMAGE_DOS_HEADER __ImageBase;

namespace {
// {D4C0A95B-7E33-4F4A-9C1E-3B2F6A8D5E71}
DEFINE_GUID(CLSID_WAirSpatialAPO, 0xd4c0a95b, 0x7e33, 0x4f4a, 0x9c, 0x1e, 0x3b, 0x2f, 0x6a, 0x8d, 0x5e, 0x71);
constexpr wchar_t kFriendlyName[] = L"WAir Spatial APO";
constexpr wchar_t kCopyright[] = L"GPL-3.0, super-airpods";
constexpr DWORD kRegistrationFlags = APO_FLAG_INPLACE | APO_FLAG_DEFAULT;

struct PosePage {
    uint64_t signature;
    uint64_t angles;
    uint64_t published_ms;
    uint64_t ready_ms;
    uint64_t rendered_ms;
    uint64_t frames;
};
static_assert(sizeof(PosePage) == 48 && std::atomic_ref<uint64_t>::is_always_lock_free);
constexpr uint64_t kSignature = 0x31505357; // WSP1
constexpr uint64_t kStaleMs = 2000;
struct Angles { float yaw, pitch; };

// Created in the audio engine (session zero). The desktop app only opens it.
struct Mapping {
    HANDLE file = nullptr;
    PosePage* view = nullptr;

    void close() {
        if (view) UnmapViewOfFile(view);
        if (file) CloseHandle(file);
        view = nullptr;
        file = nullptr;
    }
    ~Mapping() { close(); }

    void open(const GUID& endpoint) {
        close();
        wchar_t name[96];
        // audiodg runs in session zero and must use the global namespace. The
        // offline COM harness runs as the interactive user and uses Local.
        DWORD session = 0;
        ProcessIdToSessionId(GetCurrentProcessId(), &session);
        wcscpy_s(name, session == 0 ? L"Global\\WAirSpatialPose.v1." : L"Local\\WAirSpatialPose.v1.");
        if (!StringFromGUID2(endpoint, name + wcslen(name), 39)) return;
        // SYSTEM and LocalService host the audio engine; interactive users
        // only need SECTION_MAP_READ | SECTION_MAP_WRITE (0x6).
        PSECURITY_DESCRIPTOR descriptor = nullptr;
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
                L"D:P(A;;GA;;;SY)(A;;GA;;;LS)(A;;0x6;;;IU)S:(ML;;NW;;;ME)",
                SDDL_REVISION_1, &descriptor, nullptr)) return;
        SECURITY_ATTRIBUTES security{sizeof(security), descriptor, FALSE};
        file = CreateFileMappingW(INVALID_HANDLE_VALUE, &security, PAGE_READWRITE,
                                  0, sizeof(PosePage), name);
        const bool created = GetLastError() != ERROR_ALREADY_EXISTS;
        LocalFree(descriptor);
        if (!file) return;
        view = static_cast<PosePage*>(MapViewOfFile(file, FILE_MAP_READ | FILE_MAP_WRITE,
                                                   0, 0, sizeof(PosePage)));
        // A desktop harness may pre-create the section. Initialise it when the
        // signature is missing so the app can discover the page.
        if (view && (created || std::atomic_ref(view->signature).load(std::memory_order_acquire) == 0)) {
            std::atomic_ref(view->angles).store(0, std::memory_order_relaxed);
            std::atomic_ref(view->published_ms).store(0, std::memory_order_relaxed);
            std::atomic_ref(view->ready_ms).store(0, std::memory_order_relaxed);
            std::atomic_ref(view->rendered_ms).store(0, std::memory_order_relaxed);
            std::atomic_ref(view->frames).store(0, std::memory_order_relaxed);
            std::atomic_ref(view->signature).store(kSignature, std::memory_order_release);
        }
    }
};

// Load the adapter beside this DLL, even when hosted inside audiodg.exe.
HMODULE load_adapter() {
    wchar_t path[MAX_PATH];
    DWORD length = GetModuleFileNameW(reinterpret_cast<HMODULE>(&__ImageBase), path, MAX_PATH);
    if (!length || length >= MAX_PATH) return nullptr;
    auto file = wcsrchr(path, L'\\');
    constexpr wchar_t dll[] = L"wair_openal.dll";
    if (!file || file + 1 - path + _countof(dll) > MAX_PATH) return nullptr;
    std::memcpy(file + 1, dll, sizeof(dll));
    return LoadLibraryExW(path, nullptr,
                          LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
}

bool is_float32_stereo(const WAVEFORMATEX* format) {
    if (!format || format->nChannels != 2 || format->wBitsPerSample != 32) return false;
    if (format->wFormatTag == WAVE_FORMAT_IEEE_FLOAT) return true;
    if (format->wFormatTag == WAVE_FORMAT_EXTENSIBLE) {
        auto ext = reinterpret_cast<const WAVEFORMATEXTENSIBLE*>(format);
        return IsEqualGUID(ext->SubFormat, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT) != FALSE;
    }
    return false;
}

class SpatialApo : public IAudioProcessingObject,
                   public IAudioProcessingObjectRT,
                   public IAudioProcessingObjectConfiguration,
                   public IAudioSystemEffects {
public:
    // audiodg aggregates APOs. The inner, non-delegating IUnknown owns the
    // object's identity and lifetime; every other interface delegates to the
    // controlling unknown supplied by the audio engine.
    class Inner : public IUnknown {
    public:
        SpatialApo* self = nullptr;
        STDMETHODIMP QueryInterface(REFIID riid, void** out) override {
            if (!out) return E_POINTER;
            if (riid == __uuidof(IUnknown)) *out = static_cast<IUnknown*>(this);
            else if (riid == __uuidof(IAudioProcessingObject)) *out = static_cast<IAudioProcessingObject*>(self);
            else if (riid == __uuidof(IAudioProcessingObjectRT)) *out = static_cast<IAudioProcessingObjectRT*>(self);
            else if (riid == __uuidof(IAudioProcessingObjectConfiguration)) *out = static_cast<IAudioProcessingObjectConfiguration*>(self);
            else if (riid == __uuidof(IAudioSystemEffects)) *out = static_cast<IAudioSystemEffects*>(self);
            else { *out = nullptr; return E_NOINTERFACE; }
            static_cast<IUnknown*>(*out)->AddRef();
            return S_OK;
        }
        STDMETHODIMP_(ULONG) AddRef() override {
            return static_cast<ULONG>(InterlockedIncrement(&self->refs));
        }
        STDMETHODIMP_(ULONG) Release() override {
            ULONG remaining = static_cast<ULONG>(InterlockedDecrement(&self->refs));
            if (!remaining) delete self;
            return remaining;
        }
    };

    explicit SpatialApo(IUnknown* outer) {
        inner.self = this;
        controlling = outer ? outer : static_cast<IUnknown*>(&inner);
        object_count.fetch_add(1);
    }
    ~SpatialApo() {
        teardown();
        object_count.fetch_sub(1);
    }

    STDMETHODIMP QueryInterface(REFIID riid, void** out) override {
        return controlling->QueryInterface(riid, out);
    }
    STDMETHODIMP_(ULONG) AddRef() override { return controlling->AddRef(); }
    STDMETHODIMP_(ULONG) Release() override { return controlling->Release(); }

    // IAudioProcessingObject
    STDMETHODIMP Reset() override { return S_OK; }
    STDMETHODIMP GetLatency(HNSTIME* latency) override {
        if (!latency) return E_POINTER;
        *latency = 0;
        return S_OK;
    }
    STDMETHODIMP GetRegistrationProperties(APO_REG_PROPERTIES** properties) override {
        if (!properties) return E_POINTER;
        auto reg = static_cast<APO_REG_PROPERTIES*>(CoTaskMemAlloc(sizeof(APO_REG_PROPERTIES)));
        if (!reg) return E_OUTOFMEMORY;
        std::memset(reg, 0, sizeof(*reg));
        reg->clsid = CLSID_WAirSpatialAPO;
        reg->Flags = static_cast<APO_FLAG>(kRegistrationFlags);
        wcscpy_s(reg->szFriendlyName, kFriendlyName);
        wcscpy_s(reg->szCopyrightInfo, kCopyright);
        reg->u32MajorVersion = 1;
        reg->u32MinorVersion = 0;
        reg->u32MinInputConnections = 1;
        reg->u32MaxInputConnections = 1;
        reg->u32MinOutputConnections = 1;
        reg->u32MaxOutputConnections = 1;
        reg->u32MaxInstances = 0xFFFFFFFF;
        reg->u32NumAPOInterfaces = 1;
        reg->iidAPOInterfaceList[0] = __uuidof(IAudioProcessingObject);
        *properties = reg;
        return S_OK;
    }
    STDMETHODIMP Initialize(UINT32 size, BYTE* data) override {
        if (size >= sizeof(APOInitSystemEffects2) && data) {
            auto init = reinterpret_cast<const APOInitSystemEffects2*>(data);
            discovery_only = init->InitializeForDiscoveryOnly != FALSE;
        }
        if (size >= sizeof(APOInitSystemEffects) && data) {
            // The engine hands the endpoint's property store. The same
            // PKEY_AudioEndpoint_GUID the desktop app reads from MMDevices
            // names the shared pose page.
            auto init = reinterpret_cast<const APOInitSystemEffects*>(data);
            read_endpoint_guid(init->pAPOEndpointProperties);
        }
        return S_OK;
    }
    STDMETHODIMP IsInputFormatSupported(IAudioMediaType* opposite, IAudioMediaType* requested,
                                        IAudioMediaType** supported) override {
        return check_format(opposite, requested, supported);
    }
    STDMETHODIMP IsOutputFormatSupported(IAudioMediaType* opposite, IAudioMediaType* requested,
                                         IAudioMediaType** supported) override {
        return check_format(opposite, requested, supported);
    }
    STDMETHODIMP GetInputChannelCount(UINT32* count) override {
        if (!count) return E_POINTER;
        *count = 2;
        return S_OK;
    }

    // IAudioProcessingObjectConfiguration
    STDMETHODIMP LockForProcess(UINT32 inputs, APO_CONNECTION_DESCRIPTOR** in,
                                UINT32 outputs, APO_CONNECTION_DESCRIPTOR** out) override {
        if (inputs != 1 || outputs != 1 || !in || !out || !in[0] || !out[0]) {
            return APOERR_NUM_CONNECTIONS_INVALID;
        }
        const WAVEFORMATEX* format = in[0]->pFormat ? in[0]->pFormat->GetAudioFormat() : nullptr;
        const auto* output = out[0]->pFormat ? out[0]->pFormat->GetAudioFormat() : nullptr;
        if (!is_float32_stereo(format) || !is_float32_stereo(output) ||
            format->nSamplesPerSec != output->nSamplesPerSec) return APOERR_INVALID_CONNECTION_FORMAT;
        std::lock_guard guard(setup_mutex);
        teardown_locked();
        rate = format->nSamplesPerSec;
        capacity = in[0]->u32MaxFrameCount;
        if (!capacity || capacity > 65536) capacity = 4800; // 100 ms at 48 kHz
        scratch.reset(new (std::nothrow) float[4 * static_cast<size_t>(capacity)]);
        if (!scratch) return E_OUTOFMEMORY;
        library = load_adapter();
        if (library) {
            auto create = reinterpret_cast<void* (*)(int)>(GetProcAddress(library, "wair_openal_create"));
            render = reinterpret_cast<int (*)(void*, const float*, float*, int, float, float)>(
                GetProcAddress(library, "wair_openal_render"));
            destroy = reinterpret_cast<void (*)(void*)>(GetProcAddress(library, "wair_openal_destroy"));
            if (create && render && destroy && rate >= 32000 && rate <= 192000) {
                renderer = create(static_cast<int>(rate));
            }
        }
        if (endpoint != GUID_NULL) mapping.open(endpoint);
        locked = true;
        return S_OK;
    }
    STDMETHODIMP UnlockForProcess() override {
        std::lock_guard guard(setup_mutex);
        teardown_locked();
        locked = false;
        return S_OK;
    }

    // IAudioProcessingObjectRT. Real-time thread: no locks, allocations or COM.
    STDMETHODIMP_(void) APOProcess(UINT32 inputs, APO_CONNECTION_PROPERTY** in,
                                   UINT32 outputs, APO_CONNECTION_PROPERTY** out) override {
        if (inputs != 1 || outputs != 1 || !in || !out || !in[0] || !out[0]) return;
        APO_CONNECTION_PROPERTY* source = in[0];
        APO_CONNECTION_PROPERTY* sink = out[0];
        UINT32 frames = source->u32ValidFrameCount;
        auto src = reinterpret_cast<const float*>(source->pBuffer);
        auto dst = reinterpret_cast<float*>(sink->pBuffer);
        sink->u32ValidFrameCount = frames;
        sink->u32BufferFlags = source->u32BufferFlags;
        if (!frames || !src || !dst) return;
        if (source->u32BufferFlags != BUFFER_VALID) return;
        bool rendered = false;
        if (locked && renderer && scratch && frames <= capacity && mapping.view) {
            auto page = mapping.view;
            if (std::atomic_ref(page->signature).load(std::memory_order_acquire) == kSignature) {
                const auto published = std::atomic_ref(page->published_ms).load(std::memory_order_acquire);
                const auto now = GetTickCount64();
                if (published && now - published <= kStaleMs) {
                    const auto angles = std::bit_cast<Angles>(
                        std::atomic_ref(page->angles).load(std::memory_order_acquire));
                    if (std::abs(angles.yaw) <= 90.0f && std::abs(angles.pitch) <= 90.0f) {
                        float* interleaved = scratch.get();
                        float* output = interleaved + 2 * static_cast<size_t>(capacity);
                        for (UINT32 i = 0; i < frames; ++i) {
                            interleaved[2 * i] = src[2 * i];
                            interleaved[2 * i + 1] = src[2 * i + 1];
                        }
                        if (render(renderer, interleaved, output, static_cast<int>(frames),
                                   angles.yaw, angles.pitch)) {
                            if (dst != output) {
                                std::memcpy(dst, output, frames * 2 * sizeof(float));
                            }
                            std::atomic_ref(page->frames).fetch_add(frames, std::memory_order_relaxed);
                            std::atomic_ref(page->rendered_ms).store(now, std::memory_order_release);
                            std::atomic_ref(page->ready_ms).store(now, std::memory_order_release);
                            rendered = true;
                        }
                    }
                }
                if (!rendered) {
                    // Let the app know the endpoint is reachable even while no
                    // pose is published, so it can keep the mixer fallback off
                    // only after real rendering is observed.
                    std::atomic_ref(page->ready_ms).store(GetTickCount64(), std::memory_order_release);
                    std::atomic_ref(page->rendered_ms).store(0, std::memory_order_release);
                }
            }
        }
        if (!rendered && dst != src) {
            std::memcpy(dst, src, frames * 2 * sizeof(float));
        }
    }
    STDMETHODIMP_(UINT32) CalcInputFrames(UINT32 output_frames) override { return output_frames; }
    STDMETHODIMP_(UINT32) CalcOutputFrames(UINT32 input_frames) override { return input_frames; }

    // The installer hands the render endpoint GUID through APOInitSystemEffects3's
    // custom data, or through the registry before LockForProcess.
    void set_endpoint(const GUID& id) {
        std::lock_guard guard(setup_mutex);
        endpoint = id;
        if (locked) mapping.open(endpoint);
    }

    Inner inner;

private:
    void read_endpoint_guid(IPropertyStore* store) {
        if (!store) return;
        PROPVARIANT value{};
        if (FAILED(store->GetValue(PKEY_AudioEndpoint_GUID, &value))) return;
        // The audio engine hands the endpoint GUID as VT_CLSID or as the
        // "{...}" text MMDevices stores (the desktop app reads VT_LPWSTR too).
        if (value.vt == VT_CLSID && value.puuid) {
            endpoint = *value.puuid;
        } else if (value.vt == VT_LPWSTR && value.pwszVal) {
            GUID parsed{};
            if (SUCCEEDED(CLSIDFromString(value.pwszVal, &parsed))) endpoint = parsed;
        } else if (value.vt == VT_EMPTY) {
            endpoint = GUID_NULL;
        }
        PropVariantClear(&value);
    }

    static HRESULT check_format(IAudioMediaType* opposite, IAudioMediaType* requested,
                                IAudioMediaType** supported) {
        if (!requested) return E_POINTER;
        if (supported) *supported = nullptr;
        const WAVEFORMATEX* requested_format = requested->GetAudioFormat();
        if (!is_float32_stereo(requested_format)) return APOERR_FORMAT_NOT_SUPPORTED;
        if (opposite) {
            const WAVEFORMATEX* other = opposite->GetAudioFormat();
            if (!is_float32_stereo(other) ||
                other->nSamplesPerSec != requested_format->nSamplesPerSec) {
                if (!supported) return S_FALSE;
                *supported = opposite;
                opposite->AddRef();
                return S_FALSE;
            }
        }
        if (supported) {
            *supported = requested;
            requested->AddRef();
        }
        return S_OK;
    }

    void teardown_locked() {
        if (renderer && destroy) destroy(renderer);
        renderer = nullptr;
        render = nullptr;
        destroy = nullptr;
        if (library) FreeLibrary(library);
        library = nullptr;
        scratch.reset();
        mapping.close();
        capacity = 0;
    }
    void teardown() {
        std::lock_guard guard(setup_mutex);
        teardown_locked();
    }

    IUnknown* controlling = nullptr;
    LONG refs = 1;
    std::mutex setup_mutex;
    GUID endpoint = GUID_NULL;
    Mapping mapping;
    HMODULE library = nullptr;
    void* renderer = nullptr;
    int (*render)(void*, const float*, float*, int, float, float) = nullptr;
    void (*destroy)(void*) = nullptr;
    std::unique_ptr<float[]> scratch;
    UINT32 capacity = 0;
    UINT32 rate = 48000;
    bool locked = false;
    bool discovery_only = false;

public:
    static std::atomic<LONG> object_count;
};

std::atomic<LONG> SpatialApo::object_count{0};

class SpatialApoFactory : public IClassFactory {
public:
    STDMETHODIMP QueryInterface(REFIID riid, void** out) override {
        if (!out) return E_POINTER;
        if (riid == __uuidof(IUnknown) || riid == __uuidof(IClassFactory)) {
            *out = static_cast<IClassFactory*>(this);
            return S_OK;
        }
        *out = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP CreateInstance(IUnknown* outer, REFIID riid, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (outer && riid != __uuidof(IUnknown)) return CLASS_E_NOAGGREGATION;
        auto apo = new (std::nothrow) SpatialApo(outer);
        if (!apo) return E_OUTOFMEMORY;
        HRESULT hr = apo->inner.QueryInterface(riid, out);
        apo->inner.Release();
        return hr;
    }
    STDMETHODIMP LockServer(BOOL lock) override {
        if (lock) SpatialApo::object_count.fetch_add(1);
        else SpatialApo::object_count.fetch_sub(1);
        return S_OK;
    }
};

SpatialApoFactory factory;

LONG registry_write(HKEY root, const wchar_t* key, const wchar_t* name, DWORD type,
                    const void* value, DWORD size) {
    HKEY handle = nullptr;
    LONG result = RegCreateKeyExW(root, key, 0, nullptr, 0, KEY_WRITE, nullptr, &handle, nullptr);
    if (result == ERROR_SUCCESS) {
        result = RegSetValueExW(handle, name, 0, type, static_cast<const BYTE*>(value), size);
        RegCloseKey(handle);
    }
    return result;
}

DWORD wide_bytes(const wchar_t* text) {
    return static_cast<DWORD>((wcslen(text) + 1) * sizeof(wchar_t));
}
} // namespace

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) DisableThreadLibraryCalls(instance);
    return TRUE;
}

STDAPI DllGetClassObject(REFCLSID clsid, REFIID riid, void** out) {
    if (clsid == CLSID_WAirSpatialAPO) return factory.QueryInterface(riid, out);
    return CLASS_E_CLASSNOTAVAILABLE;
}

STDAPI DllCanUnloadNow() {
    return SpatialApo::object_count.load() > 0 ? S_FALSE : S_OK;
}

STDAPI DllRegisterServer() {
    wchar_t dll_path[MAX_PATH];
    if (!GetModuleFileNameW(reinterpret_cast<HMODULE>(&__ImageBase), dll_path, MAX_PATH)) {
        return HRESULT_FROM_WIN32(GetLastError());
    }
    wchar_t key[256];
    constexpr wchar_t clsid[] = L"{D4C0A95B-7E33-4F4A-9C1E-3B2F6A8D5E71}";
    swprintf_s(key, L"CLSID\\%s", clsid);
    registry_write(HKEY_CLASSES_ROOT, key, nullptr, REG_SZ, kFriendlyName, wide_bytes(kFriendlyName));
    swprintf_s(key, L"CLSID\\%s\\InprocServer32", clsid);
    registry_write(HKEY_CLASSES_ROOT, key, nullptr, REG_SZ, dll_path, wide_bytes(dll_path));
    registry_write(HKEY_CLASSES_ROOT, key, L"ThreadingModel", REG_SZ, L"Both", wide_bytes(L"Both"));

    swprintf_s(key, L"AudioEngine\\AudioProcessingObjects\\%s", clsid);
    registry_write(HKEY_CLASSES_ROOT, key, L"FriendlyName", REG_SZ, kFriendlyName, wide_bytes(kFriendlyName));
    registry_write(HKEY_CLASSES_ROOT, key, L"Copyright", REG_SZ, kCopyright, wide_bytes(kCopyright));
    DWORD value = 1;
    registry_write(HKEY_CLASSES_ROOT, key, L"MajorVersion", REG_DWORD, &value, sizeof(value));
    value = 0;
    registry_write(HKEY_CLASSES_ROOT, key, L"MinorVersion", REG_DWORD, &value, sizeof(value));
    value = kRegistrationFlags;
    registry_write(HKEY_CLASSES_ROOT, key, L"Flags", REG_DWORD, &value, sizeof(value));
    value = 1;
    registry_write(HKEY_CLASSES_ROOT, key, L"MinInputConnections", REG_DWORD, &value, sizeof(value));
    registry_write(HKEY_CLASSES_ROOT, key, L"MaxInputConnections", REG_DWORD, &value, sizeof(value));
    registry_write(HKEY_CLASSES_ROOT, key, L"MinOutputConnections", REG_DWORD, &value, sizeof(value));
    registry_write(HKEY_CLASSES_ROOT, key, L"MaxOutputConnections", REG_DWORD, &value, sizeof(value));
    value = 0xFFFFFFFF;
    registry_write(HKEY_CLASSES_ROOT, key, L"MaxInstances", REG_DWORD, &value, sizeof(value));
    value = 1;
    registry_write(HKEY_CLASSES_ROOT, key, L"NumAPOInterfaces", REG_DWORD, &value, sizeof(value));
    registry_write(HKEY_CLASSES_ROOT, key, L"APOInterface0", REG_SZ,
                   L"{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}",
                   wide_bytes(L"{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}"));
    return S_OK;
}

STDAPI DllUnregisterServer() {
    wchar_t key[256];
    constexpr wchar_t clsid[] = L"{D4C0A95B-7E33-4F4A-9C1E-3B2F6A8D5E71}";
    swprintf_s(key, L"CLSID\\%s", clsid);
    RegDeleteTreeW(HKEY_CLASSES_ROOT, key);
    swprintf_s(key, L"AudioEngine\\AudioProcessingObjects\\%s", clsid);
    RegDeleteTreeW(HKEY_CLASSES_ROOT, key);
    return S_OK;
}
