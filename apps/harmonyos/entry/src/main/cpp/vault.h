#ifndef SIMPLE_LIVE_OHOS_VAULT_H
#define SIMPLE_LIVE_OHOS_VAULT_H

#include <cstddef>
#include <cstdint>
#include <string>

namespace simple_live {

void vault_init(const std::string& files_dir);

// 注册给 Rust simple_live_ohos 的 C 函数回调
int32_t vault_load_c(const char* key, uint8_t** out_ptr, size_t* out_len);
int32_t vault_store_c(const char* key, const uint8_t* data, size_t len);
int32_t vault_remove_c(const char* key);
void vault_free_c(uint8_t* ptr, size_t len);

}  // namespace simple_live

#endif  // SIMPLE_LIVE_OHOS_VAULT_H
