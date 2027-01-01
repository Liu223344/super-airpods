// OpenAL Soft owns the virtual speakers, HRTFs, interpolation and mixing. Its loopback
// device renders synchronously for either the mixer or the endpoint plugin.
#define AL_ALEXT_PROTOTYPES
#include <AL/alext.h>
#include <DirectXMath.h>
#include <algorithm>
#include <memory>
#include <new>

namespace {
// Hosts may create, render and destroy an effect on different threads. Never leave
// our context installed on a host thread, even if initialization fails.
struct BoundContext {
    ALCcontext* previous = alcGetThreadContext();
    bool bound;

    explicit BoundContext(ALCcontext* context) : bound(alcSetThreadContext(context) == ALC_TRUE) {}
    ~BoundContext() {
        if (bound) alcSetThreadContext(previous);
    }
};

struct Channel {
    const float* samples = nullptr;
    int remaining = 0;
};

// OpenAL requests extra resampler lookahead once. Prime it with silence before the
// first WASAPI buffer, then supply exactly the input frame count at unity pitch.
ALsizei AL_APIENTRY read_channel(void* user, void* output, ALsizei bytes) noexcept {
    auto& channel = *static_cast<Channel*>(user);
    auto* dst = static_cast<float*>(output);
    const int count = bytes / sizeof(float);
    if (!channel.samples) {
        std::fill_n(dst, count, 0.0f);
        return bytes;
    }
    if (count > channel.remaining) return 0;
    for (int i = 0; i < count; ++i) dst[i] = channel.samples[2 * i];
    channel.remaining -= count;
    if (channel.remaining) channel.samples += 2 * count;
    return bytes;
}

struct Renderer {
    ALCdevice* device = alcLoopbackOpenDeviceSOFT(nullptr);
    ALCcontext* context = nullptr;
    ALuint sources[2]{};
    ALuint buffers[2]{};
    Channel channels[2];

    ~Renderer() {
        if (context) {
            {
                BoundContext current(context);
                if (current.bound) {
                    alDeleteSources(2, sources);
                    alDeleteBuffers(2, buffers);
                }
            }
            alcDestroyContext(context);
        }
        if (device) alcCloseDevice(device);
    }

    bool init(int rate) {
        if (!device) return false;
        const ALCint attrs[] = {ALC_FORMAT_CHANNELS_SOFT, ALC_STEREO_SOFT,
                                ALC_FORMAT_TYPE_SOFT, ALC_FLOAT_SOFT, ALC_FREQUENCY, rate,
                                ALC_HRTF_SOFT, ALC_TRUE, ALC_OUTPUT_LIMITER_SOFT, ALC_TRUE, 0};
        context = alcCreateContext(device, attrs);
        if (!context) return false;
        BoundContext current(context);
        if (!current.bound) return false;
        ALCint hrtf = ALC_FALSE;
        alcGetIntegerv(device, ALC_HRTF_SOFT, 1, &hrtf);
        auto callback = reinterpret_cast<LPALBUFFERCALLBACKSOFT>(alGetProcAddress("alBufferCallbackSOFT"));
        if (!hrtf || !callback) return false;

        alGenSources(2, sources);
        alGenBuffers(2, buffers);
        for (int i = 0; i < 2; ++i) {
            callback(buffers[i], AL_FORMAT_MONO_FLOAT32, rate, read_channel, &channels[i]);
            alSourcei(sources[i], AL_BUFFER, buffers[i]);
            // A stereo pair at +/-30 degrees in front of the laptop.
            alSource3f(sources[i], AL_POSITION, i == 0 ? -0.5f : 0.5f, 0.0f, -0.8660254f);
        }
        alSourcePlayv(2, sources);
        float silence[512];
        alcRenderSamplesSOFT(device, silence, 256);
        return alGetError() == AL_NO_ERROR && alcGetError(device) == ALC_NO_ERROR;
    }
};
} // namespace

extern "C" __declspec(dllexport) void* wair_openal_create(int rate) {
    std::unique_ptr<Renderer> renderer(new (std::nothrow) Renderer);
    if (!renderer || !renderer->init(rate)) return nullptr;
    return renderer.release();
}

extern "C" __declspec(dllexport) void wair_openal_destroy(Renderer* renderer) {
    delete renderer;
}

extern "C" __declspec(dllexport) int wair_openal_render(Renderer* renderer, const float* input,
                                                       float* output, int frames, float yaw, float pitch) {
    using namespace DirectX;
    if (!renderer || !input || !output || frames <= 0) return false;
    BoundContext current(renderer->context);
    if (!current.bound) return false;
    // AirPods: positive yaw to the right. OpenAL: +Y up, -Z forward.
    const auto rotation = XMMatrixRotationRollPitchYaw(XMConvertToRadians(pitch), -XMConvertToRadians(yaw), 0);
    XMFLOAT3 orientation[2];
    XMStoreFloat3(&orientation[0], XMVectorNegate(rotation.r[2]));
    XMStoreFloat3(&orientation[1], rotation.r[1]);
    const ALfloat axes[] = {orientation[0].x, orientation[0].y, orientation[0].z,
                            orientation[1].x, orientation[1].y, orientation[1].z};
    alListenerfv(AL_ORIENTATION, axes);
    renderer->channels[0] = {input, frames};
    renderer->channels[1] = {input + 1, frames};
    alcRenderSamplesSOFT(renderer->device, output, frames);
    const bool consumed = !renderer->channels[0].remaining && !renderer->channels[1].remaining;
    for (auto& channel : renderer->channels) channel = {};
    return consumed && alGetError() == AL_NO_ERROR && alcGetError(renderer->device) == ALC_NO_ERROR;
}
