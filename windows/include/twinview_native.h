#ifndef TWINVIEW_NATIVE_H
#define TWINVIEW_NATIVE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct TwinviewNativeSession TwinviewNativeSession;

typedef struct {
    uint64_t frames;
    uint64_t triangles;
    uint32_t chunks;
    uint32_t draws;
} TwinviewNativeFrameStats;

typedef struct {
    float position[3];
    float quaternion[4];
    float fov_v_deg;
} TwinviewNativeView;

uint32_t twinview_native_abi_version(void);

/* Pass ISwapChainPanelNative, not the panel's IInspectable. The caller may
   release its reference after create. Data is copied; the two inputs must be
   the matching manifest and v2 pack. The panel thread owns the returned
   session and must destroy it before the panel is abandoned. */
TwinviewNativeSession *twinview_native_create(
    void *panel_native, const uint8_t *manifest, size_t manifest_len,
    const uint8_t *pack, size_t pack_len,
    uint32_t width, uint32_t height, float scale_x, float scale_y,
    const TwinviewNativeView *view, const uint8_t *iso8601, size_t iso8601_len);

/* Session operations run on the same UI thread as create. Status: zero is
   success, negative is failure. Present returns one for a submitted frame
   and zero for a recoverable timeout or changed surface. */
int32_t twinview_native_destroy(TwinviewNativeSession *);
int32_t twinview_native_resize(TwinviewNativeSession *, uint32_t width, uint32_t height, float scale_x, float scale_y);
int32_t twinview_native_present(TwinviewNativeSession *);
int32_t twinview_native_set_view(TwinviewNativeSession *, const TwinviewNativeView *);
int32_t twinview_native_set_time(TwinviewNativeSession *, const uint8_t *iso8601, size_t length);
int32_t twinview_native_set_lights(TwinviewNativeSession *, const uint32_t *room_indices, size_t count);
/* Optional published schedule. Empty JSON clears emission and automatic lighting.
   Call update with the same scene instant when moving the time slider or clock. */
int32_t twinview_native_set_room_light_schedule(TwinviewNativeSession *,
    const uint8_t *json, size_t json_len, const uint8_t *iso8601, size_t time_len);
int32_t twinview_native_update_room_light_schedule(TwinviewNativeSession *,
    const uint8_t *iso8601, size_t time_len);
/* Normalized screen position, top-left origin. UINT32_MAX means no building. */
int32_t twinview_native_pick(TwinviewNativeSession *, float x, float y, uint32_t *building);
int32_t twinview_native_stats(TwinviewNativeSession *, TwinviewNativeFrameStats *);

/* UTF-8, NUL-terminated. A null destination queries the required capacity. */
/* Optional walking world after the map configure command. Supplies three
 * matching canonical v5 UTF-8 assets; pointers are borrowed during this call.
 * On failure the previous world is retained. A successful call does not
 * reposition the camera, and uses only current graph/2 authored supports. */
int32_t twinview_native_set_walk_world(TwinviewNativeSession *session,
    const uint8_t *entities, size_t entities_len, const uint8_t *model, size_t model_len,
    const uint8_t *network, size_t network_len);
/* Typed UTF-8 map commands and queries share the panel thread and logical pixel space.
 * Queries return required UTF-8 bytes including a terminal NUL, or zero on failure. */
int32_t twinview_native_map_command(TwinviewNativeSession *session, const uint8_t *json, size_t length);
size_t twinview_native_map_query(TwinviewNativeSession *session, const uint8_t *json, size_t length,
                                uint8_t *output, size_t capacity);
/* Opt-in diagnostic: redraw the current viewport only (no WinUI chrome). A null/short
 * destination returns the byte capacity without a readback. Pixels are top-down BGRA8. */
size_t twinview_native_capture_bgra(TwinviewNativeSession *, uint8_t *out, size_t capacity);
size_t twinview_native_adapter(TwinviewNativeSession *, uint8_t *out, size_t capacity);
size_t twinview_native_last_error(uint8_t *out, size_t capacity);

#ifdef __cplusplus
}
#endif
#endif
