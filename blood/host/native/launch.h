// Single instance per scope. `next` and `done` belong to one serving thread; `stop` and
// `focus_existing` may come from any; `close` only once `next` has returned false.
#pragma once
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct Launch Launch;

bool cnh_launch_focus(const uint8_t *scope, size_t len, const uint8_t *token, size_t token_len, bool require_token);
uint64_t cnh_launch_open(const uint8_t *scope, size_t len);
bool cnh_launch_next(uint64_t handle, uint8_t *token, size_t cap, uint32_t *token_len);
void cnh_launch_done(uint64_t handle);
void cnh_launch_focus_existing(uint64_t handle, bool on);
void cnh_launch_stop(uint64_t handle);
void cnh_launch_close(uint64_t handle);
