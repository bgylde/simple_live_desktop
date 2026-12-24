#include "native_player.h"
#include "simple_live_ohos.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <deque>
#include <hilog/log.h>
#include <multimedia/player_framework/native_avbuffer.h>
#include <multimedia/player_framework/native_avcapability.h>
#include <multimedia/player_framework/native_avcodec_audiocodec.h>
#include <multimedia/player_framework/native_avcodec_base.h>
#include <multimedia/player_framework/native_avcodec_videodecoder.h>
#include <multimedia/player_framework/native_avformat.h>
#include <memory>
#include <mutex>
#include <native_window/external_window.h>
#include <ohaudio/native_audiorenderer.h>
#include <ohaudio/native_audiostreambuilder.h>
#include <thread>
#include <vector>

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x3201
#define LOG_TAG "SimpleLivePlayer"

namespace simple_live {
namespace {

using SteadyClock = std::chrono::steady_clock;

int64_t now_us() {
    return std::chrono::duration_cast<std::chrono::microseconds>(SteadyClock::now().time_since_epoch()).count();
}

int64_t now_ms() {
    return now_us() / 1000;
}

void write_adts_header(uint8_t out[7], int32_t sample_rate, int32_t channels, size_t payload_len) {
    static constexpr int32_t kRates[13] = {
        96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350
    };
    uint8_t freq_idx = 4; // 44100 fallback
    for (uint8_t i = 0; i < 13; ++i) {
        if (kRates[i] == sample_rate) {
            freq_idx = i;
            break;
        }
    }
    uint8_t ch = static_cast<uint8_t>(std::max<int32_t>(1, std::min<int32_t>(7, channels)));
    uint32_t frame_len = static_cast<uint32_t>(payload_len + 7);
    out[0] = 0xFF;
    out[1] = 0xF1; // MPEG-4, layer 0, protection_absent=1
    out[2] = static_cast<uint8_t>((1 << 6) | (freq_idx << 2) | ((ch >> 2) & 0x01)); // AAC-LC (profile=1)
    out[3] = static_cast<uint8_t>(((ch & 0x03) << 6) | ((frame_len >> 11) & 0x03));
    out[4] = static_cast<uint8_t>((frame_len >> 3) & 0xFF);
    out[5] = static_cast<uint8_t>(((frame_len & 0x07) << 5) | 0x1F); // fullness 0x7FF
    out[6] = 0xFC; // fullness 0x7FF, 1 raw data block
}

std::string json_escape(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (static_cast<unsigned char>(c) >= 0x20) {
                    out += c;
                }
                break;
        }
    }
    return out;
}

struct RustBytesDeleter {
    size_t size = 0;
    void operator()(uint8_t* ptr) const { sl_ohos_bytes_free(ptr, size); }
};

// 直接接管 Rust 分配的样本，丢帧、停止及正常解码都只释放一次。
struct MediaPacket {
    explicit MediaPacket(SlMediaEvent& ev)
        : keyframe(ev.keyframe != 0), pts_us(ev.pts_us),
          bytes(ev.data, RustBytesDeleter{ev.data_len}) {
        ev.data = nullptr;
        ev.data_len = 0;
    }
    MediaPacket() = default;
    size_t size() const { return bytes.get_deleter().size; }
    bool keyframe = false;
    int64_t pts_us = 0;
    std::unique_ptr<uint8_t, RustBytesDeleter> bytes;
};

struct CodecBufferSlot {
    uint32_t index = 0;
    OH_AVBuffer* buffer = nullptr;
};

struct VideoConfigState {
    int32_t codec = SL_VIDEO_UNKNOWN;
    int32_t width = 0;
    int32_t height = 0;
    int64_t config_id = 0;
    std::vector<uint8_t> csd;
};

struct AudioConfigState {
    int32_t sample_rate = 0;
    int32_t channels = 0;
    int64_t config_id = 0;
    std::vector<uint8_t> asc;
};

class PcmRingBuffer {
public:
    explicit PcmRingBuffer(size_t capacity_bytes) : buf_(capacity_bytes, 0), cap_(capacity_bytes) {}

    void clear() {
        std::lock_guard<std::mutex> lock(mu_);
        head_ = 0;
        tail_ = 0;
        size_ = 0;
    }

    size_t size() const {
        std::lock_guard<std::mutex> lock(mu_);
        return size_;
    }

    void write(const uint8_t* src, size_t len, int64_t pts_us, int64_t bytes_per_sec) {
        if (src == nullptr || len == 0) {
            return;
        }
        std::lock_guard<std::mutex> lock(mu_);
        bytes_per_sec_ = bytes_per_sec;
        end_pts_us_ = pts_us + static_cast<int64_t>(len) * 1000000 / bytes_per_sec;
        if (len >= cap_) {
            src += (len - cap_);
            len = cap_;
            head_ = 0;
            tail_ = 0;
            size_ = 0;
        }
        if (size_ + len > cap_) {
            size_t drop = size_ + len - cap_;
            head_ = (head_ + drop) % cap_;
            size_ -= drop;
        }
        size_t first = std::min(len, cap_ - tail_);
        std::memcpy(buf_.data() + tail_, src, first);
        if (len > first) {
            std::memcpy(buf_.data(), src + first, len - first);
        }
        tail_ = (tail_ + len) % cap_;
        size_ += len;
    }

    size_t read(uint8_t* dst, size_t max_len, int64_t& pts_us) {
        std::lock_guard<std::mutex> lock(mu_);
        size_t take = std::min(max_len, size_);
        if (take == 0) {
            return 0;
        }
        pts_us = end_pts_us_ - static_cast<int64_t>(size_) * 1000000 / bytes_per_sec_;
        size_t first = std::min(take, cap_ - head_);
        std::memcpy(dst, buf_.data() + head_, first);
        if (take > first) {
            std::memcpy(dst + first, buf_.data(), take - first);
        }
        head_ = (head_ + take) % cap_;
        size_ -= take;
        return take;
    }

private:
    mutable std::mutex mu_;
    std::vector<uint8_t> buf_;
    size_t cap_ = 0;
    size_t head_ = 0;
    size_t tail_ = 0;
    size_t size_ = 0;
    int64_t bytes_per_sec_ = 1;
    int64_t end_pts_us_ = 0;
};

class PlayerEngine {
public:
    void set_event_callback(PlayerEventCallback cb) {
        std::lock_guard<std::mutex> lock(cb_mu_);
        event_cb_ = std::move(cb);
    }

    void set_buffer_profile(const PlayerBufferConfig& cfg) {
        std::lock_guard<std::mutex> lock(state_mu_);
        buffer_cfg_ = cfg;
    }

    void set_prefer_software(bool prefer_sw) {
        prefer_software_.store(prefer_sw, std::memory_order_release);
    }

    void set_volume(float vol) {
        float clamped = std::max(0.0f, std::min(1.0f, vol));
        volume_.store(clamped, std::memory_order_release);
        std::lock_guard<std::mutex> lock(audio_mu_);
        if (audio_renderer_ != nullptr) {
            OH_AudioRenderer_SetVolume(audio_renderer_, muted_.load(std::memory_order_acquire) ? 0.0f : clamped);
        }
    }

    void set_muted(bool muted) {
        muted_.store(muted, std::memory_order_release);
        std::lock_guard<std::mutex> lock(audio_mu_);
        if (audio_renderer_ != nullptr) {
            OH_AudioRenderer_SetVolume(audio_renderer_, muted ? 0.0f : volume_.load(std::memory_order_acquire));
        }
    }

    void update_pause(bool paused) {
        {
            std::lock_guard<std::mutex> lock(queue_mu_);
            paused_.store(paused, std::memory_order_release);
        }
        queue_cv_.notify_all();
    }

    void set_paused(bool paused) {
        update_pause(paused);
        std::lock_guard<std::mutex> lock(audio_mu_);
        if (audio_renderer_ != nullptr) {
            if (paused) {
                OH_AudioRenderer_Pause(audio_renderer_);
            } else {
                OH_AudioRenderer_Start(audio_renderer_);
            }
        }
        emit_state(paused ? "paused" : "playing");
    }

    void set_surface(uint64_t surface_id) {
        if (surface_id == 0) {
            detach_surface();
            return;
        }
        OHNativeWindow* next = nullptr;
        int32_t rc = OH_NativeWindow_CreateNativeWindowFromSurfaceId(surface_id, &next);
        if (rc != 0 || next == nullptr) {
            OH_LOG_ERROR(LOG_APP, "CreateNativeWindowFromSurfaceId failed: %{public}d", rc);
            return;
        }
        OH_NativeWindow_NativeObjectReference(next);

        OHNativeWindow* old = nullptr;
        {
            std::lock_guard<std::mutex> lock(surface_mu_);
            old = window_;
            window_ = next;
            surface_id_ = surface_id;
        }
        {
            std::lock_guard<std::mutex> lock(vdec_mu_);
            if (vdec_ != nullptr) {
                if (!vdec_has_surface_) {
                    OH_LOG_INFO(LOG_APP, "surface arrived after buffer-mode vdec create; scheduling recreate");
                    vdec_needs_surface_recreate_.store(true, std::memory_order_release);
                } else {
                    int32_t set_rc = OH_VideoDecoder_SetSurface(vdec_, next);
                    if (set_rc != AV_ERR_OK) {
                        OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_SetSurface failed: %{public}d", set_rc);
                    }
                }
            }
        }
        queue_cv_.notify_all();
        if (old != nullptr) {
            OH_NativeWindow_NativeObjectUnreference(old);
            OH_NativeWindow_DestroyNativeWindow(old);
        }
    }

    void detach_surface() {
        OHNativeWindow* old = nullptr;
        {
            std::lock_guard<std::mutex> lock(surface_mu_);
            old = window_;
            window_ = nullptr;
            surface_id_ = 0;
        }
        if (old != nullptr) {
            OH_NativeWindow_NativeObjectUnreference(old);
            OH_NativeWindow_DestroyNativeWindow(old);
        }
    }

    uint64_t begin_request() {
        const uint64_t gen = generation_.fetch_add(1, std::memory_order_acq_rel) + 1;
        uint64_t media = media_handle_.load(std::memory_order_acquire);
        if (media != 0) {
            sl_ohos_media_cancel(media);
        }
        queue_cv_.notify_all();
        return gen;
    }

    bool is_current(uint64_t gen) const {
        return generation_.load(std::memory_order_acquire) == gen;
    }

    bool start_stream(uint64_t gen, uint64_t ticket_handle, int32_t source_index, std::string& out_error_json) {
        stop(gen);
        uint64_t reader;
        {
            std::lock_guard<std::mutex> guard(lifecycle_mu_);
            if (!is_current(gen)) {
                return false;
            }
            reader = sl_ohos_media_prepare(ticket_handle, source_index);
            if (reader == 0) {
                out_error_json = "{\"ok\":false,\"error\":\"InvalidInput\"}";
                return false;
            }
            reader_handle_ = reader;
        }
        uint64_t media_handle = 0;
        char* err_ptr = nullptr;
        // 不跨网络请求持有生命周期锁，关闭或切线可以取消尚未完成的连接。
        int32_t rc = sl_ohos_media_connect(reader, &media_handle, &err_ptr);
        if (rc != 0 || media_handle == 0) {
            {
                std::lock_guard<std::mutex> guard(lifecycle_mu_);
                if (reader_handle_ == reader) {
                    sl_ohos_release_handle(reader_handle_);
                    reader_handle_ = 0;
                }
            }
            if (err_ptr != nullptr) {
                out_error_json = err_ptr;
                sl_ohos_string_free(err_ptr);
            } else {
                out_error_json = "{\"ok\":false,\"error\":\"network\",\"message\":\"open_failed\"}";
            }
            return false;
        }
        return launch_session(gen, media_handle);
    }

    void stop(uint64_t gen) {
        std::lock_guard<std::mutex> guard(lifecycle_mu_);
        if (!is_current(gen)) {
            return;
        }
        running_.store(false, std::memory_order_release);
        update_pause(false);
        if (reader_handle_ != 0) {
            sl_ohos_release_handle(reader_handle_);
            reader_handle_ = 0;
        }

        uint64_t media = media_handle_.exchange(0, std::memory_order_acq_rel);
        if (media != 0) {
            sl_ohos_media_cancel(media);
        }

        queue_cv_.notify_all();
        if (demux_thread_.joinable()) {
            demux_thread_.join();
        }
        if (video_thread_.joinable()) {
            video_thread_.join();
        }
        if (audio_thread_.joinable()) {
            audio_thread_.join();
        }

        destroy_video_decoder();
        destroy_audio_pipeline();

        if (media != 0) {
            sl_ohos_release_handle(media);
        }
        {
            std::lock_guard<std::mutex> lock(queue_mu_);
            video_configs_.clear();
            audio_configs_.clear();
            video_queue_.clear();
            audio_queue_.clear();
        }
        pcm_ring_.clear();
        OH_LOG_INFO(LOG_APP, "player stopped gen=%{public}llu", static_cast<unsigned long long>(gen));
    }

    std::string stats_json() const {
        uint64_t media = media_handle_.load(std::memory_order_acquire);
        SlMediaStats st = {};
        if (media != 0) {
            sl_ohos_media_stats(media, &st);
        }
        int64_t buf_ms = estimated_buffer_ms();
        std::string container;
        std::string codec;
        {
            std::lock_guard<std::mutex> lock(state_mu_);
            container = container_name_;
            codec = video_codec_name_;
        }
        char buf[512];
        std::snprintf(
            buf, sizeof(buf),
            "{\"container\":\"%s\",\"videoCodec\":\"%s\",\"width\":%d,\"height\":%d,"
            "\"sampleRateHz\":%d,\"channels\":%d,\"firstFrameMs\":%lld,\"droppedFrames\":%d,"
            "\"receivedBytes\":%llu,\"bufferedMs\":%lld,\"hwDecode\":%s,\"audioOnly\":%s}",
            json_escape(container).c_str(),
            json_escape(codec).c_str(),
            video_width_.load(std::memory_order_acquire),
            video_height_.load(std::memory_order_acquire),
            audio_sample_rate_.load(std::memory_order_acquire),
            audio_channels_.load(std::memory_order_acquire),
            static_cast<long long>(first_frame_ms_.load(std::memory_order_acquire)),
            dropped_frames_.load(std::memory_order_acquire),
            static_cast<unsigned long long>(st.received_bytes),
            static_cast<long long>(buf_ms),
            hw_decode_.load(std::memory_order_acquire) ? "true" : "false",
            audio_only_.load(std::memory_order_acquire) ? "true" : "false");
        return std::string(buf);
    }

private:
    void emit_json(const std::string& payload) {
        PlayerEventCallback cb;
        {
            std::lock_guard<std::mutex> lock(cb_mu_);
            cb = event_cb_;
        }
        const auto gen = active_generation_.load(std::memory_order_acquire);
        if (cb && is_current(gen)) {
            cb(gen, payload);
        }
    }

    void emit_state(const char* phase) {
        emit_json(std::string("{\"type\":\"state\",\"phase\":\"") + phase + "\"}");
    }

    void emit_error(const std::string& stage, const std::string& reason, const std::string& detail) {
        emit_json(
            "{\"type\":\"error\",\"stage\":\"" + json_escape(stage) +
            "\",\"reason\":\"" + json_escape(reason) +
            "\",\"detail\":\"" + json_escape(detail) + "\"}");
    }

    void emit_video_size(int32_t w, int32_t h) {
        if (w <= 0 || h <= 0) {
            return;
        }
        video_width_.store(w, std::memory_order_release);
        video_height_.store(h, std::memory_order_release);
        char buf[128];
        std::snprintf(buf, sizeof(buf), "{\"type\":\"videoSize\",\"width\":%d,\"height\":%d}", w, h);
        emit_json(buf);
    }

    void emit_stats() {
        emit_json("{\"type\":\"stats\",\"stats\":" + stats_json() + "}");
    }

    int64_t estimated_buffer_ms() const {
        std::lock_guard<std::mutex> lock(queue_mu_);
        int64_t v_ms = 0;
        if (video_queue_.size() >= 2) {
            v_ms = (video_queue_.back().pts_us - video_queue_.front().pts_us) / 1000;
        }
        int64_t a_ms = 0;
        if (audio_queue_.size() >= 2) {
            a_ms = (audio_queue_.back().pts_us - audio_queue_.front().pts_us) / 1000;
        }
        return std::max<int64_t>(0, std::max(v_ms, a_ms));
    }

    bool launch_session(uint64_t gen, uint64_t media_handle) {
        std::lock_guard<std::mutex> guard(lifecycle_mu_);
        if (!is_current(gen)) {
            sl_ohos_release_handle(media_handle);
            return false;
        }
        active_generation_.store(gen, std::memory_order_release);
        media_handle_.store(media_handle, std::memory_order_release);
        running_.store(true, std::memory_order_release);
        paused_.store(false, std::memory_order_release);
        first_frame_ms_.store(-1, std::memory_order_release);
        dropped_frames_.store(0, std::memory_order_release);
        video_width_.store(0, std::memory_order_release);
        video_height_.store(0, std::memory_order_release);
        audio_sample_rate_.store(0, std::memory_order_release);
        audio_channels_.store(0, std::memory_order_release);
        hw_decode_.store(false, std::memory_order_release);
        audio_only_.store(false, std::memory_order_release);
        has_audio_clock_.store(false, std::memory_order_release);
        audio_pts_us_.store(0, std::memory_order_release);
        session_start_ms_.store(now_ms(), std::memory_order_release);
        last_stats_emit_ms_.store(0, std::memory_order_release);
        {
            std::lock_guard<std::mutex> lock(state_mu_);
            container_name_.clear();
            video_codec_name_.clear();
        }

        emit_state("preparing");

        demux_thread_ = std::thread([this, gen, media_handle]() { run_demux_loop(gen, media_handle); });
        video_thread_ = std::thread([this, gen]() { run_video_loop(gen); });
        audio_thread_ = std::thread([this, gen]() { run_audio_loop(gen); });
        return true;
    }

    void run_demux_loop(uint64_t gen, uint64_t media_handle) {
        while (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
            // 简单背压，防止内存无限增长
            {
                std::unique_lock<std::mutex> lock(queue_mu_);
                queue_cv_.wait(lock, [this, gen]() {
                    return !running_.load(std::memory_order_acquire) ||
                           generation_.load(std::memory_order_acquire) != gen ||
                           (!paused_.load(std::memory_order_acquire) &&
                            video_queue_.size() < 240 && audio_queue_.size() < 400);
                });
            }
            if (!running_.load(std::memory_order_acquire) || generation_.load(std::memory_order_acquire) != gen) {
                break;
            }

            SlMediaEvent ev = {};
            int32_t rc = sl_ohos_media_poll(media_handle, &ev);
            if (rc != 0) {
                if (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
                    emit_error("demux", "malformed", "poll_failed");
                }
                break;
            }

            bool stop_loop = false;
            switch (ev.kind) {
                case SL_MEDIA_HEADER:
                    if (ev.detail != nullptr) {
                        std::lock_guard<std::mutex> lock(state_mu_);
                        container_name_ = ev.detail;
                    }
                    audio_only_.store(ev.has_audio != 0 && ev.has_video == 0, std::memory_order_release);
                    break;
                case SL_MEDIA_VIDEO_CONFIG: {
                    std::lock_guard<std::mutex> lock(queue_mu_);
                    VideoConfigState cfg;
                    cfg.codec = ev.video_codec;
                    cfg.width = ev.width;
                    cfg.height = ev.height;
                    cfg.config_id = ev.config_id;
                    if (ev.data != nullptr && ev.data_len > 0) {
                        cfg.csd.assign(ev.data, ev.data + ev.data_len);
                    }
                    video_configs_.push_back(std::move(cfg));
                    {
                        std::lock_guard<std::mutex> sl(state_mu_);
                        video_codec_name_ = (ev.video_codec == SL_VIDEO_HEVC) ? "HEVC" : "AVC";
                    }
                    if (ev.width > 0 && ev.height > 0) {
                        emit_video_size(ev.width, ev.height);
                    }
                    queue_cv_.notify_all();
                    break;
                }
                case SL_MEDIA_AUDIO_CONFIG: {
                    std::lock_guard<std::mutex> lock(queue_mu_);
                    AudioConfigState cfg;
                    cfg.sample_rate = ev.sample_rate;
                    cfg.channels = ev.channels;
                    cfg.config_id = ev.config_id;
                    if (ev.data != nullptr && ev.data_len > 0) {
                        cfg.asc.assign(ev.data, ev.data + ev.data_len);
                    }
                    audio_configs_.push_back(std::move(cfg));
                    audio_sample_rate_.store(ev.sample_rate, std::memory_order_release);
                    audio_channels_.store(ev.channels, std::memory_order_release);
                    queue_cv_.notify_all();
                    break;
                }
                case SL_MEDIA_VIDEO_SAMPLE:
                case SL_MEDIA_AUDIO_SAMPLE: {
                    if (ev.data != nullptr && ev.data_len > 0) {
                        std::lock_guard<std::mutex> lock(queue_mu_);
                        auto& queue = ev.kind == SL_MEDIA_VIDEO_SAMPLE ? video_queue_ : audio_queue_;
                        queue.emplace_back(ev);
                        queue_cv_.notify_all();
                    }
                    break;
                }
                case SL_MEDIA_EOF:
                    if (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
                        emit_error("endOfInput", "endOfInput", "eof");
                    }
                    stop_loop = true;
                    break;
                case SL_MEDIA_ERROR:
                    if (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
                        std::string raw = ev.detail != nullptr ? ev.detail : "network";
                        size_t sep = raw.find(':');
                        std::string reason = (sep == std::string::npos) ? raw : raw.substr(0, sep);
                        std::string detail = (sep == std::string::npos) ? "" : raw.substr(sep + 1);
                        if (reason != "cancelled") {
                            emit_error("read", reason, detail);
                        }
                    }
                    stop_loop = true;
                    break;
                default:
                    break;
            }
            sl_ohos_media_event_free(&ev);

            int64_t t = now_ms();
            int64_t last = last_stats_emit_ms_.load(std::memory_order_acquire);
            if (t - last >= 500) {
                last_stats_emit_ms_.store(t, std::memory_order_release);
                emit_stats();
            }
            if (stop_loop) {
                break;
            }
        }
        queue_cv_.notify_all();
    }

    // ---- OH_VideoDecoder 回调 ----
    static void on_vdec_error(OH_AVCodec*, int32_t error_code, void* user_data) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        OH_LOG_ERROR(LOG_APP, "video decoder error: %{public}d", error_code);
        std::lock_guard<std::mutex> lock(self->queue_mu_);
        self->vdec_error_.store(error_code, std::memory_order_release);
        self->queue_cv_.notify_all();
    }

    static void on_vdec_stream_changed(OH_AVCodec*, OH_AVFormat* format, void* user_data) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        if (format == nullptr) {
            return;
        }
        int32_t w = 0;
        int32_t h = 0;
        if (!OH_AVFormat_GetIntValue(format, OH_MD_KEY_VIDEO_PIC_WIDTH, &w)) {
            OH_AVFormat_GetIntValue(format, OH_MD_KEY_WIDTH, &w);
        }
        if (!OH_AVFormat_GetIntValue(format, OH_MD_KEY_VIDEO_PIC_HEIGHT, &h)) {
            OH_AVFormat_GetIntValue(format, OH_MD_KEY_HEIGHT, &h);
        }
        if (w > 0 && h > 0) {
            self->emit_video_size(w, h);
        }
    }

    static void on_vdec_need_input(OH_AVCodec*, uint32_t index, OH_AVBuffer* buffer, void* user_data) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        std::lock_guard<std::mutex> lock(self->queue_mu_);
        self->vdec_inputs_.push_back({ index, buffer });
        self->queue_cv_.notify_all();
    }

    static void on_vdec_new_output(OH_AVCodec*, uint32_t index, OH_AVBuffer* buffer, void* user_data) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        std::lock_guard<std::mutex> lock(self->queue_mu_);
        self->vdec_outputs_.push_back({ index, buffer });
        self->queue_cv_.notify_all();
    }

    bool create_video_decoder(const VideoConfigState& cfg, bool force_software) {
        destroy_video_decoder();
        const char* mime = (cfg.codec == SL_VIDEO_HEVC) ? OH_AVCODEC_MIMETYPE_VIDEO_HEVC : OH_AVCODEC_MIMETYPE_VIDEO_AVC;
        OH_AVCodec* codec = nullptr;
        bool used_hw = false;
        const char* chosen_name = "mime_default";

        if (!force_software && !prefer_software_.load(std::memory_order_acquire)) {
            OH_AVCapability* cap = OH_AVCodec_GetCapabilityByCategory(mime, false, HARDWARE);
            if (cap != nullptr) {
                const char* name = OH_AVCapability_GetName(cap);
                if (name != nullptr) {
                    codec = OH_VideoDecoder_CreateByName(name);
                    if (codec != nullptr) {
                        used_hw = true;
                        chosen_name = name;
                    }
                }
            }
        }
        if (codec == nullptr) {
            OH_AVCapability* sw_cap = OH_AVCodec_GetCapabilityByCategory(mime, false, SOFTWARE);
            if (sw_cap != nullptr) {
                const char* name = OH_AVCapability_GetName(sw_cap);
                if (name != nullptr) {
                    codec = OH_VideoDecoder_CreateByName(name);
                    if (codec != nullptr) {
                        chosen_name = name;
                    }
                }
            }
        }
        if (codec == nullptr) {
            codec = OH_VideoDecoder_CreateByMime(mime);
        }
        if (codec == nullptr) {
            OH_LOG_ERROR(LOG_APP, "failed to create video decoder mime=%{public}s", mime);
            return false;
        }
        OH_LOG_INFO(LOG_APP, "created video decoder name=%{public}s hw=%{public}d size=%{public}dx%{public}d",
                    chosen_name, used_hw ? 1 : 0, cfg.width, cfg.height);

        OH_AVCodecCallback cb = {
            .onError = on_vdec_error,
            .onStreamChanged = on_vdec_stream_changed,
            .onNeedInputBuffer = on_vdec_need_input,
            .onNewOutputBuffer = on_vdec_new_output,
        };
        if (OH_VideoDecoder_RegisterCallback(codec, cb, this) != AV_ERR_OK) {
            OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_RegisterCallback failed");
            OH_VideoDecoder_Destroy(codec);
            return false;
        }

        int32_t cfg_w = cfg.width > 0 ? cfg.width : 1280;
        int32_t cfg_h = cfg.height > 0 ? cfg.height : 720;
        int32_t max_in = std::max<int32_t>(1024 * 1024, std::min<int32_t>(8 * 1024 * 1024, cfg_w * cfg_h));
        OH_AVFormat* fmt = OH_AVFormat_Create();
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_WIDTH, cfg_w);
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_HEIGHT, cfg_h);
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_MAX_INPUT_SIZE, max_in);
        OH_AVErrCode cfg_rc = OH_VideoDecoder_Configure(codec, fmt);
        OH_AVFormat_Destroy(fmt);
        if (cfg_rc != AV_ERR_OK) {
            OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_Configure failed: %{public}d", cfg_rc);
            OH_VideoDecoder_Destroy(codec);
            return false;
        }

        bool has_surface = false;
        {
            std::lock_guard<std::mutex> lock(surface_mu_);
            if (window_ != nullptr) {
                OH_AVErrCode surf_rc = OH_VideoDecoder_SetSurface(codec, window_);
                if (surf_rc != AV_ERR_OK) {
                    OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_SetSurface(init) failed: %{public}d", surf_rc);
                } else {
                    has_surface = true;
                }
            }
        }

        OH_AVErrCode prep_rc = OH_VideoDecoder_Prepare(codec);
        OH_AVErrCode start_rc = (prep_rc == AV_ERR_OK) ? OH_VideoDecoder_Start(codec) : prep_rc;
        if (prep_rc != AV_ERR_OK || start_rc != AV_ERR_OK) {
            OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder Prepare=%{public}d Start=%{public}d", prep_rc, start_rc);
            OH_VideoDecoder_Destroy(codec);
            return false;
        }

        {
            std::lock_guard<std::mutex> lock(vdec_mu_);
            vdec_ = codec;
            vdec_has_surface_ = has_surface;
            vdec_needs_surface_recreate_.store(false, std::memory_order_release);
            vdec_error_.store(0, std::memory_order_release);
        }
        hw_decode_.store(used_hw, std::memory_order_release);
        return true;
    }

    void destroy_video_decoder() {
        OH_AVCodec* codec = nullptr;
        {
            std::lock_guard<std::mutex> lock(vdec_mu_);
            codec = vdec_;
            vdec_ = nullptr;
        }
        if (codec != nullptr) {
            OH_VideoDecoder_Stop(codec);
            OH_VideoDecoder_Destroy(codec);
        }
        // Stop 期间仍可能收到回调。等销毁完成后再清理旧缓冲区。
        {
            std::lock_guard<std::mutex> lock(queue_mu_);
            vdec_inputs_.clear();
            vdec_outputs_.clear();
        }
        {
            std::lock_guard<std::mutex> lock(vdec_mu_);
            vdec_has_surface_ = false;
            vdec_needs_surface_recreate_.store(false, std::memory_order_release);
        }
    }

    bool start_video_decoder(const VideoConfigState& cfg, bool& software) {
        if (create_video_decoder(cfg, software)) {
            return true;
        }
        if (!software && !prefer_software_.load(std::memory_order_acquire)) {
            software = true;
            return create_video_decoder(cfg, true);
        }
        return false;
    }

    void run_video_loop(uint64_t gen) {
        int64_t active_config = -1;
        bool csd_sent = false;
        bool sw_fallback_tried = false;
        VideoConfigState current_cfg;

        while (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
            if (vdec_needs_surface_recreate_.exchange(false, std::memory_order_acq_rel) && active_config >= 0) {
                OH_LOG_INFO(LOG_APP, "recreating video decoder in surface mode");
                if (!start_video_decoder(current_cfg, sw_fallback_tried)) {
                    emit_error("videoOutput", "decoding", "recreate_vdec_failed");
                    break;
                }
                csd_sent = false;
                continue;
            }

            // 解码器异常 -> 自动回退软解
            int32_t err = vdec_error_.exchange(0, std::memory_order_acq_rel);
            if (err != 0) {
                if (!sw_fallback_tried && hw_decode_.load(std::memory_order_acquire)) {
                    OH_LOG_INFO(LOG_APP, "HW video decoder error %{public}d, falling back to software", err);
                    sw_fallback_tried = true;
                    if (create_video_decoder(current_cfg, true)) {
                        csd_sent = false;
                        continue;
                    }
                }
                emit_error("videoOutput", "decoding", "vdec_err_" + std::to_string(err));
                break;
            }

            {
                std::unique_lock<std::mutex> lock(queue_mu_);
                queue_cv_.wait(lock, [&]() {
                    return !is_current(gen) || !running_.load() || vdec_error_.load() ||
                        vdec_needs_surface_recreate_.load() ||
                        (!paused_.load() && (!video_configs_.empty() || !vdec_outputs_.empty() ||
                            (!vdec_inputs_.empty() && (!video_queue_.empty() || (!csd_sent && !current_cfg.csd.empty())))));
                });
                if (!is_current(gen) || !running_.load()) {
                    break;
                }
                if (vdec_error_.load() || vdec_needs_surface_recreate_.load()) {
                    continue;
                }
            }

            // 1) 渲染已解码输出帧（简单音画同步）
            while (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
                CodecBufferSlot out_slot;
                {
                    std::lock_guard<std::mutex> lock(queue_mu_);
                    if (vdec_outputs_.empty()) {
                        break;
                    }
                    out_slot = vdec_outputs_.front();
                    vdec_outputs_.pop_front();
                }
                OH_AVCodecBufferAttr attr = {};
                OH_AVBuffer_GetBufferAttr(out_slot.buffer, &attr);
                bool has_surface = false;
                {
                    std::lock_guard<std::mutex> lock(surface_mu_);
                    has_surface = (window_ != nullptr);
                }
                bool drop = false;
                int64_t cur_pts = attr.pts;
                int64_t max_drop_us = 120000;
                {
                    std::lock_guard<std::mutex> sl(state_mu_);
                    if (buffer_cfg_.max_drop_ahead_ms > 0) {
                        max_drop_us = std::min<int64_t>(buffer_cfg_.max_drop_ahead_ms * 1000, 1000000);
                    }
                }
                if (has_audio_clock_.load(std::memory_order_acquire)) {
                    int64_t delta_us = cur_pts - audio_pts_us_.load(std::memory_order_acquire);
                    if (delta_us < -max_drop_us) {
                        drop = true;
                        dropped_frames_.fetch_add(1, std::memory_order_acq_rel);
                    } else if (delta_us > 15000 && delta_us < 1000000) {
                        // 等待实际音频输出，允许暂停、切线和关闭立即打断。
                        std::unique_lock<std::mutex> lock(queue_mu_);
                        queue_cv_.wait_for(lock, std::chrono::microseconds(delta_us), [&]() {
                            return !is_current(gen) || paused_.load() || cur_pts - audio_pts_us_.load() <= 15000;
                        });
                        if (paused_.load() || !is_current(gen)) {
                            vdec_outputs_.push_front(out_slot);
                            break;
                        }
                    }
                }
                std::lock_guard<std::mutex> lock(vdec_mu_);
                if (vdec_ != nullptr) {
                    if (has_surface && !drop) {
                        if (OH_VideoDecoder_RenderOutputBuffer(vdec_, out_slot.index) != AV_ERR_OK) {
                            vdec_error_.store(-1);
                            break;
                        }
                        if (first_frame_ms_.load(std::memory_order_acquire) < 0) {
                            int64_t ff = now_ms() - session_start_ms_.load(std::memory_order_acquire);
                            first_frame_ms_.store(ff, std::memory_order_release);
                            OH_LOG_INFO(LOG_APP, "first video frame rendered in %{public}lld ms (hw=%{public}d)",
                                        static_cast<long long>(ff), hw_decode_.load(std::memory_order_acquire) ? 1 : 0);
                            emit_state("playing");
                            emit_stats();
                        }
                    } else {
                        OH_VideoDecoder_FreeOutputBuffer(vdec_, out_slot.index);
                    }
                }
            }

            // 不在队列锁内调用系统解码器，启动/停止时可能同步触发缓冲回调。
            bool changed = false;
            {
                std::lock_guard<std::mutex> lock(queue_mu_);
                if (!video_configs_.empty()) {
                    if (video_configs_.front().config_id != active_config) {
                        current_cfg = std::move(video_configs_.front());
                        active_config = current_cfg.config_id;
                        csd_sent = false;
                        changed = true;
                    }
                    video_configs_.pop_front();
                }
            }
            if (changed) {
                if (!audio_only_.load()) {
                    std::unique_lock<std::mutex> lock(queue_mu_);
                    queue_cv_.wait_for(lock, std::chrono::seconds(2), [&]() {
                        std::lock_guard<std::mutex> sl(surface_mu_);
                        return window_ != nullptr || !is_current(gen);
                    });
                }
                if (!is_current(gen)) {
                    break;
                }
                if (!start_video_decoder(current_cfg, sw_fallback_tried)) {
                    emit_error("videoOutput", "unsupported", "create_vdec_failed");
                    break;
                }
                continue;
            }

            CodecBufferSlot in_slot;
            MediaPacket pkt;
            {
                std::lock_guard<std::mutex> lock(queue_mu_);
                if (paused_.load() || vdec_inputs_.empty()) {
                    continue;
                }
                if (csd_sent || current_cfg.csd.empty()) {
                    if (video_queue_.empty()) {
                        continue;
                    }
                    pkt = std::move(video_queue_.front());
                    video_queue_.pop_front();
                    queue_cv_.notify_all();
                }
                in_slot = vdec_inputs_.front();
                vdec_inputs_.pop_front();
            }

            if (!csd_sent && !current_cfg.csd.empty()) {
                uint8_t* addr = OH_AVBuffer_GetAddr(in_slot.buffer);
                int32_t cap = OH_AVBuffer_GetCapacity(in_slot.buffer);
                if (addr != nullptr && cap >= static_cast<int32_t>(current_cfg.csd.size())) {
                    std::memcpy(addr, current_cfg.csd.data(), current_cfg.csd.size());
                    OH_AVCodecBufferAttr attr = {};
                    attr.pts = 0;
                    attr.offset = 0;
                    attr.size = static_cast<int32_t>(current_cfg.csd.size());
                    attr.flags = AVCODEC_BUFFER_FLAGS_CODEC_DATA;
                    OH_AVBuffer_SetBufferAttr(in_slot.buffer, &attr);
                    std::lock_guard<std::mutex> lock(vdec_mu_);
                    if (vdec_ != nullptr) {
                        OH_VideoDecoder_PushInputBuffer(vdec_, in_slot.index);
                    }
                    csd_sent = true;
                    continue;
                }
                emit_error("videoOutput", "decoding", "invalid_video_config");
                break;
            }

            uint8_t* addr = OH_AVBuffer_GetAddr(in_slot.buffer);
            int32_t cap = OH_AVBuffer_GetCapacity(in_slot.buffer);
            if (addr == nullptr || cap < static_cast<int32_t>(pkt.size())) {
                OH_LOG_ERROR(LOG_APP, "video packet exceeds AVBuffer capacity: pkt=%{public}zu cap=%{public}d",
                             pkt.size(), cap);
                std::lock_guard<std::mutex> lock(queue_mu_);
                vdec_inputs_.push_front(in_slot);
                continue;
            }
            std::memcpy(addr, pkt.bytes.get(), pkt.size());
            OH_AVCodecBufferAttr attr = {};
            attr.pts = pkt.pts_us;
            attr.offset = 0;
            attr.size = static_cast<int32_t>(pkt.size());
            attr.flags = pkt.keyframe ? AVCODEC_BUFFER_FLAGS_SYNC_FRAME : AVCODEC_BUFFER_FLAGS_NONE;
            OH_AVBuffer_SetBufferAttr(in_slot.buffer, &attr);
            std::lock_guard<std::mutex> lock(vdec_mu_);
            if (vdec_ != nullptr && OH_VideoDecoder_PushInputBuffer(vdec_, in_slot.index) != AV_ERR_OK) {
                vdec_error_.store(-1);
            }
        }
    }

    // ---- OH_AudioCodec & OHAudio 回调 ----
    static void on_adec_error(OH_AVCodec*, int32_t error_code, void*) {
        OH_LOG_ERROR(LOG_APP, "audio decoder error: %{public}d", error_code);
    }

    static void on_adec_stream_changed(OH_AVCodec*, OH_AVFormat*, void*) {}

    static void on_adec_need_input(OH_AVCodec*, uint32_t index, OH_AVBuffer* buffer, void* user_data) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        std::lock_guard<std::mutex> lock(self->queue_mu_);
        self->adec_inputs_.push_back({ index, buffer });
        self->queue_cv_.notify_all();
    }

    static void on_adec_new_output(OH_AVCodec*, uint32_t index, OH_AVBuffer* buffer, void* user_data) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        std::lock_guard<std::mutex> lock(self->queue_mu_);
        self->adec_outputs_.push_back({ index, buffer });
        self->queue_cv_.notify_all();
    }

    static OH_AudioData_Callback_Result on_audio_write_data(
        OH_AudioRenderer*, void* user_data, void* audio_data, int32_t audio_data_size) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        if (audio_data == nullptr || audio_data_size <= 0) {
            return AUDIO_DATA_CALLBACK_RESULT_INVALID;
        }
        int64_t pts_us = 0;
        size_t got = self->pcm_ring_.read(static_cast<uint8_t*>(audio_data), static_cast<size_t>(audio_data_size), pts_us);
        if (got > 0) {
            // 无数据或暂停时不推进时钟，避免恢复后持续把视频帧误判为过期。
            self->audio_pts_us_.store(pts_us, std::memory_order_release);
            self->has_audio_clock_.store(true, std::memory_order_release);
            self->queue_cv_.notify_all();
        }
        if (got < static_cast<size_t>(audio_data_size)) {
            std::memset(static_cast<uint8_t*>(audio_data) + got, 0, static_cast<size_t>(audio_data_size) - got);
        }
        return AUDIO_DATA_CALLBACK_RESULT_VALID;
    }

    static int32_t on_audio_interrupt(
        OH_AudioRenderer*, void* user_data, OH_AudioInterrupt_ForceType type, OH_AudioInterrupt_Hint hint) {
        auto* self = static_cast<PlayerEngine*>(user_data);
        if (type == AUDIOSTREAM_INTERRUPT_FORCE) {
            if (hint == AUDIOSTREAM_INTERRUPT_HINT_PAUSE || hint == AUDIOSTREAM_INTERRUPT_HINT_STOP) {
                self->update_pause(true);
                self->emit_state("paused");
            } else if (hint == AUDIOSTREAM_INTERRUPT_HINT_RESUME) {
                self->update_pause(false);
                self->emit_state("playing");
            }
        }
        return 0;
    }

    bool create_audio_pipeline(const AudioConfigState& cfg) {
        destroy_audio_pipeline();
        OH_AVCodec* codec = OH_AudioCodec_CreateByMime(OH_AVCODEC_MIMETYPE_AUDIO_AAC, false);
        if (codec == nullptr) {
            return false;
        }
        OH_AVCodecCallback cb = {
            .onError = on_adec_error,
            .onStreamChanged = on_adec_stream_changed,
            .onNeedInputBuffer = on_adec_need_input,
            .onNewOutputBuffer = on_adec_new_output,
        };
        if (OH_AudioCodec_RegisterCallback(codec, cb, this) != AV_ERR_OK) {
            OH_AudioCodec_Destroy(codec);
            return false;
        }
        int32_t sr = cfg.sample_rate > 0 ? cfg.sample_rate : 48000;
        int32_t ch = cfg.channels > 0 ? cfg.channels : 2;
        active_audio_sr_.store(sr, std::memory_order_release);
        active_audio_ch_.store(ch, std::memory_order_release);
        OH_AVFormat* fmt = OH_AVFormat_Create();
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AUD_SAMPLE_RATE, sr);
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AUD_CHANNEL_COUNT, ch);
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AUDIO_SAMPLE_FORMAT, SAMPLE_S16LE);
        // HarmonyOS OH_AudioCodec 中 OH_MD_KEY_AAC_IS_ADTS=0 表示 LATM，=1 表示 ADTS；
        // 解封装器输出裸 AAC，我们在送入解码器前统一前置 7 字节 ADTS 头。
        OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AAC_IS_ADTS, 1);
        OH_AVErrCode rc = OH_AudioCodec_Configure(codec, fmt);
        OH_AVFormat_Destroy(fmt);
        if (rc != AV_ERR_OK || OH_AudioCodec_Prepare(codec) != AV_ERR_OK || OH_AudioCodec_Start(codec) != AV_ERR_OK) {
            OH_LOG_ERROR(LOG_APP, "OH_AudioCodec init failed cfg_rc=%{public}d sr=%{public}d ch=%{public}d",
                         rc, cfg.sample_rate, cfg.channels);
            OH_AudioCodec_Destroy(codec);
            return false;
        }

        OH_AudioStreamBuilder* builder = nullptr;
        OH_AudioStream_Result b_res = OH_AudioStreamBuilder_Create(&builder, AUDIOSTREAM_TYPE_RENDERER);
        if (b_res != AUDIOSTREAM_SUCCESS) {
            OH_LOG_ERROR(LOG_APP, "OH_AudioStreamBuilder_Create failed: %{public}d", b_res);
            OH_AudioCodec_Destroy(codec);
            return false;
        }
        OH_AudioStreamBuilder_SetSamplingRate(builder, cfg.sample_rate > 0 ? cfg.sample_rate : 48000);
        OH_AudioStreamBuilder_SetChannelCount(builder, cfg.channels > 0 ? cfg.channels : 2);
        OH_AudioStreamBuilder_SetSampleFormat(builder, AUDIOSTREAM_SAMPLE_S16LE);
        OH_AudioStreamBuilder_SetEncodingType(builder, AUDIOSTREAM_ENCODING_TYPE_RAW);
        OH_AudioStreamBuilder_SetRendererInfo(builder, AUDIOSTREAM_USAGE_MOVIE);
        OH_AudioRenderer_Callbacks legacy_cbs = {};
        legacy_cbs.OH_AudioRenderer_OnInterruptEvent = on_audio_interrupt;
        OH_AudioStreamBuilder_SetRendererCallback(builder, legacy_cbs, this);
        // API 12+ 使用新的 SetRendererWriteDataCallback 覆盖 OnWriteData
        OH_AudioStreamBuilder_SetRendererWriteDataCallback(builder, on_audio_write_data, this);

        OH_AudioRenderer* renderer = nullptr;
        OH_AudioStream_Result res = OH_AudioStreamBuilder_GenerateRenderer(builder, &renderer);
        OH_AudioStreamBuilder_Destroy(builder);
        if (res != AUDIOSTREAM_SUCCESS || renderer == nullptr) {
            OH_LOG_ERROR(LOG_APP, "OH_AudioStreamBuilder_GenerateRenderer failed: %{public}d", res);
            OH_AudioCodec_Stop(codec);
            OH_AudioCodec_Destroy(codec);
            return false;
        }

        OH_AudioRenderer_SetVolume(renderer, muted_.load(std::memory_order_acquire) ? 0.0f : volume_.load(std::memory_order_acquire));
        OH_AudioStream_Result start_res = OH_AudioRenderer_Start(renderer);
        OH_LOG_INFO(LOG_APP, "audio pipeline started sr=%{public}d ch=%{public}d start_rc=%{public}d",
                    cfg.sample_rate, cfg.channels, start_res);

        std::lock_guard<std::mutex> lock(audio_mu_);
        adec_ = codec;
        audio_renderer_ = renderer;
        return true;
    }

    void destroy_audio_pipeline() {
        OH_AVCodec* codec = nullptr;
        OH_AudioRenderer* renderer = nullptr;
        {
            std::lock_guard<std::mutex> lock(audio_mu_);
            codec = adec_;
            renderer = audio_renderer_;
            adec_ = nullptr;
            audio_renderer_ = nullptr;
        }
        if (renderer != nullptr) {
            OH_AudioRenderer_Stop(renderer);
            OH_AudioRenderer_Release(renderer);
        }
        if (codec != nullptr) {
            OH_AudioCodec_Stop(codec);
            OH_AudioCodec_Destroy(codec);
        }
        {
            std::lock_guard<std::mutex> lock(queue_mu_);
            adec_inputs_.clear();
            adec_outputs_.clear();
        }
        pcm_ring_.clear();
        has_audio_clock_.store(false, std::memory_order_release);
    }

    void run_audio_loop(uint64_t gen) {
        int64_t active_config = -1;
        while (running_.load(std::memory_order_acquire) && is_current(gen)) {
            {
                std::unique_lock<std::mutex> lock(queue_mu_);
                queue_cv_.wait(lock, [&]() {
                    return !is_current(gen) || !running_.load() ||
                        (!paused_.load() && (!audio_configs_.empty() || !adec_outputs_.empty() ||
                            (!adec_inputs_.empty() && !audio_queue_.empty())));
                });
                if (!is_current(gen) || !running_.load()) {
                    break;
                }
            }

            // 1) 取出解码后的 PCM 写入环形缓冲
            while (running_.load(std::memory_order_acquire) && generation_.load(std::memory_order_acquire) == gen) {
                CodecBufferSlot out_slot;
                {
                    std::lock_guard<std::mutex> lock(queue_mu_);
                    if (adec_outputs_.empty()) {
                        break;
                    }
                    out_slot = adec_outputs_.front();
                    adec_outputs_.pop_front();
                }
                OH_AVCodecBufferAttr attr = {};
                OH_AVBuffer_GetBufferAttr(out_slot.buffer, &attr);
                uint8_t* addr = OH_AVBuffer_GetAddr(out_slot.buffer);
                if (addr != nullptr && attr.size > 0) {
                    const int64_t bytes_per_sec = static_cast<int64_t>(active_audio_sr_.load()) * active_audio_ch_.load() * 2;
                    // 限制解码预读，分片突发到达时不能覆盖尚未播放的 PCM。
                    {
                        std::unique_lock<std::mutex> lock(queue_mu_);
                        while (is_current(gen) && (paused_.load() || pcm_ring_.size() > 96000)) {
                            queue_cv_.wait_for(lock, std::chrono::milliseconds(50));
                        }
                    }
                    if (!is_current(gen)) {
                        break;
                    }
                    pcm_ring_.write(addr + attr.offset, static_cast<size_t>(attr.size), attr.pts, bytes_per_sec);
                    if (audio_only_.load(std::memory_order_acquire) &&
                        first_frame_ms_.load(std::memory_order_acquire) < 0) {
                        first_frame_ms_.store(now_ms() - session_start_ms_.load(std::memory_order_acquire),
                                              std::memory_order_release);
                        emit_state("playing");
                    }
                }
                std::lock_guard<std::mutex> lock(audio_mu_);
                if (adec_ != nullptr) {
                    OH_AudioCodec_FreeOutputBuffer(adec_, out_slot.index);
                }
            }

            AudioConfigState cfg;
            CodecBufferSlot in_slot;
            MediaPacket pkt;
            bool changed = false;
            {
                std::lock_guard<std::mutex> lock(queue_mu_);
                if (!audio_configs_.empty()) {
                    cfg = std::move(audio_configs_.front());
                    audio_configs_.pop_front();
                    changed = cfg.config_id != active_config;
                }
                if (!changed) {
                    if (paused_.load() || adec_inputs_.empty() || audio_queue_.empty()) {
                        continue;
                    }
                    in_slot = adec_inputs_.front();
                    adec_inputs_.pop_front();
                    pkt = std::move(audio_queue_.front());
                    audio_queue_.pop_front();
                    queue_cv_.notify_all();
                }
            }
            if (changed) {
                active_config = cfg.config_id;
                if (!create_audio_pipeline(cfg)) {
                    emit_error("audioOutput", "noAudio", "create_adec_failed");
                    break;
                }
                continue;
            }

            uint8_t* addr = OH_AVBuffer_GetAddr(in_slot.buffer);
            int32_t cap = OH_AVBuffer_GetCapacity(in_slot.buffer);
            // 三种容器都已在 Rust 端去除音频头，不根据 AAC 负载前两字节猜测格式。
            const size_t total_size = pkt.size() + 7;
            if (addr != nullptr && total_size <= 8191 && cap >= static_cast<int32_t>(total_size)) {
                write_adts_header(addr, active_audio_sr_.load(), active_audio_ch_.load(), pkt.size());
                std::memcpy(addr + 7, pkt.bytes.get(), pkt.size());
                OH_AVCodecBufferAttr attr = {};
                attr.pts = pkt.pts_us;
                attr.offset = 0;
                attr.size = static_cast<int32_t>(total_size);
                attr.flags = AVCODEC_BUFFER_FLAGS_NONE;
                OH_AVBuffer_SetBufferAttr(in_slot.buffer, &attr);
                std::lock_guard<std::mutex> lock(audio_mu_);
                if (adec_ != nullptr && OH_AudioCodec_PushInputBuffer(adec_, in_slot.index) != AV_ERR_OK) {
                    emit_error("audioOutput", "decoding", "push_audio_failed");
                    break;
                }
            } else {
                std::lock_guard<std::mutex> lock(queue_mu_);
                adec_inputs_.push_front(in_slot);
            }
        }
    }

    mutable std::mutex cb_mu_;
    PlayerEventCallback event_cb_;

    mutable std::mutex state_mu_;
    PlayerBufferConfig buffer_cfg_;

    std::mutex surface_mu_;
    OHNativeWindow* window_ = nullptr;
    uint64_t surface_id_ = 0;

    std::mutex vdec_mu_;
    OH_AVCodec* vdec_ = nullptr;
    bool vdec_has_surface_ = false;
    std::atomic<bool> vdec_needs_surface_recreate_{false};
    std::atomic<int32_t> vdec_error_{0};

    std::deque<CodecBufferSlot> vdec_inputs_;
    std::deque<CodecBufferSlot> vdec_outputs_;

    std::mutex audio_mu_;
    OH_AVCodec* adec_ = nullptr;
    OH_AudioRenderer* audio_renderer_ = nullptr;

    std::deque<CodecBufferSlot> adec_inputs_;
    std::deque<CodecBufferSlot> adec_outputs_;

    mutable std::mutex queue_mu_;
    std::condition_variable queue_cv_;
    std::deque<VideoConfigState> video_configs_;
    std::deque<AudioConfigState> audio_configs_;
    std::deque<MediaPacket> video_queue_;
    std::deque<MediaPacket> audio_queue_;

    PcmRingBuffer pcm_ring_{48000 * 2 * 2}; // 1 秒 48kHz 立体声 S16LE

    std::mutex lifecycle_mu_;
    uint64_t reader_handle_ = 0;
    std::atomic<uint64_t> generation_{0};
    std::atomic<uint64_t> active_generation_{0};
    std::atomic<uint64_t> media_handle_{0};
    std::atomic<bool> running_{false};
    std::atomic<bool> paused_{false};
    std::atomic<bool> muted_{false};
    std::atomic<bool> prefer_software_{false};
    std::atomic<float> volume_{1.0f};

    std::atomic<int32_t> video_width_{0};
    std::atomic<int32_t> video_height_{0};
    std::atomic<int32_t> audio_sample_rate_{0};
    std::atomic<int32_t> audio_channels_{0};
    std::atomic<int32_t> active_audio_sr_{48000};
    std::atomic<int32_t> active_audio_ch_{2};
    std::atomic<int64_t> first_frame_ms_{-1};
    std::atomic<int32_t> dropped_frames_{0};
    std::atomic<bool> hw_decode_{false};
    std::atomic<bool> audio_only_{false};
    std::atomic<bool> has_audio_clock_{false};
    std::atomic<int64_t> audio_pts_us_{0};
    std::atomic<int64_t> session_start_ms_{0};
    std::atomic<int64_t> last_stats_emit_ms_{0};

    std::string container_name_;
    std::string video_codec_name_;

    std::thread demux_thread_;
    std::thread video_thread_;
    std::thread audio_thread_;
};

PlayerEngine& engine() {
    static PlayerEngine instance;
    return instance;
}

}  // namespace

void player_set_event_callback(PlayerEventCallback cb) {
    engine().set_event_callback(std::move(cb));
}

void player_set_surface(uint64_t surface_id) {
    engine().set_surface(surface_id);
}

void player_detach_surface() {
    engine().detach_surface();
}

void player_set_buffer_profile(const PlayerBufferConfig& cfg) {
    engine().set_buffer_profile(cfg);
}

void player_set_volume(float volume) {
    engine().set_volume(volume);
}

void player_set_muted(bool muted) {
    engine().set_muted(muted);
}

void player_set_paused(bool paused) {
    engine().set_paused(paused);
}

void player_set_prefer_software(bool prefer_sw) {
    engine().set_prefer_software(prefer_sw);
}

uint64_t player_begin_request() {
    return engine().begin_request();
}

bool player_is_current(uint64_t generation) {
    return engine().is_current(generation);
}

bool player_open_ticket(uint64_t generation, uint64_t ticket_handle, int32_t source_index, std::string& out_error_json) {
    return engine().start_stream(generation, ticket_handle, source_index, out_error_json);
}

void player_stop(uint64_t generation) {
    engine().stop(generation);
}

std::string player_get_stats_json() {
    return engine().stats_json();
}

}  // namespace simple_live
