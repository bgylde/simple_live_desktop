#ifndef SIMPLE_LIVE_OHOS_NATIVE_PLAYER_H
#define SIMPLE_LIVE_OHOS_NATIVE_PLAYER_H

#include <cstdint>
#include <functional>
#include <string>

namespace simple_live {

struct PlayerBufferConfig {
    int64_t target_buffer_ms = 600;
    int64_t resume_buffer_ms = 650;
    int64_t catch_up_start_ms = 1800;
    int64_t catch_up_stop_ms = 900;
    int64_t max_drop_ahead_ms = 4000;
};

using PlayerEventCallback = std::function<void(uint64_t generation, const std::string& json_payload)>;

void player_set_event_callback(PlayerEventCallback cb);
void player_set_surface(uint64_t surface_id);
void player_detach_surface();
void player_set_buffer_profile(const PlayerBufferConfig& cfg);
void player_set_volume(float volume);
void player_set_muted(bool muted);
void player_set_paused(bool paused);
void player_set_prefer_software(bool prefer_sw);

// 在 ArkTS 调用时确定顺序，耗时的打开、回收和线程等待均由后台任务执行。
uint64_t player_begin_request();
bool player_is_current(uint64_t generation);
bool player_open_ticket(uint64_t generation, uint64_t ticket_handle, int32_t source_index, std::string& out_error_json);
void player_stop(uint64_t generation);

std::string player_get_stats_json();

}  // namespace simple_live

#endif  // SIMPLE_LIVE_OHOS_NATIVE_PLAYER_H
