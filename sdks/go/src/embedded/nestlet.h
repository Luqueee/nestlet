#ifndef NESTLET_H
#define NESTLET_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Handles remain valid until freed. Free must not race another use of the same handle. */
typedef struct nestlet_runtime_v1 nestlet_runtime_v1;
typedef struct nestlet_call_v1 nestlet_call_v1;
typedef struct { const uint8_t *data; size_t len; } nestlet_bytes_v1;
typedef struct { uint8_t *data; size_t len; } nestlet_buffer_v1;
typedef struct {
    int32_t code;
    nestlet_buffer_v1 message;
    nestlet_buffer_v1 details;
} nestlet_status_v1;
typedef struct { nestlet_bytes_v1 name; int fd; } nestlet_asset_v1;

enum nestlet_result_v1 {
    NESTLET_OK = 0,
    NESTLET_WOULD_BLOCK = 1,
    NESTLET_TERMINAL = 2,
    NESTLET_INVALID_ARGUMENT = 3,
    NESTLET_INTERNAL = 4,
    NESTLET_INCOMPATIBLE = 5
};
enum nestlet_mode_v1 {
    NESTLET_UNARY = 0,
    NESTLET_CLIENT_STREAM = 1,
    NESTLET_SERVER_STREAM = 2,
    NESTLET_BIDI_STREAM = 3
};

uint32_t nestlet_abi_version_v1(void);
void nestlet_buffer_free_v1(nestlet_buffer_v1 buffer);
void nestlet_status_free_v1(nestlet_status_v1 status);

/* The ABI version this header describes; opening a runtime with another fails. */
#define NESTLET_ABI_VERSION 2

/* data_dir is the absolute path of a directory private to the user, where images stay for later
 * runs; empty selects the default. image_cache_limit is in bytes; zero selects the default.
 * The SHA-256 pin has exactly 32 bytes. Open and close can block; call off UI threads. */
int nestlet_runtime_open_dir_v1(uint32_t abi_version, nestlet_bytes_v1 path, nestlet_bytes_v1 version,
    const uint8_t *pin, uint64_t engine_limit, nestlet_bytes_v1 data_dir, uint64_t image_cache_limit,
    nestlet_runtime_v1 **out, nestlet_status_v1 *status);
/* Same as open_dir_v1, with a comma-separated UTF-8 allowlist of existing bridges.
 * An empty list disables bridges. The caller must be allowed to create and attach TAPs. */
int nestlet_runtime_open_dir_bridges_v1(uint32_t abi_version, nestlet_bytes_v1 path, nestlet_bytes_v1 version,
    const uint8_t *pin, uint64_t engine_limit, nestlet_bytes_v1 data_dir, uint64_t image_cache_limit,
    nestlet_bytes_v1 bridges, nestlet_runtime_v1 **out, nestlet_status_v1 *status);
/* Asset fds are borrowed only during this call; names are manifest-relative UTF-8 paths. */
int nestlet_runtime_open_fds_v1(uint32_t abi_version, nestlet_bytes_v1 manifest, nestlet_bytes_v1 version,
    const uint8_t *pin, const nestlet_asset_v1 *assets, size_t count,
    uint64_t engine_limit, nestlet_bytes_v1 data_dir, uint64_t image_cache_limit,
    nestlet_runtime_v1 **out, nestlet_status_v1 *status);
int nestlet_runtime_close_v1(nestlet_runtime_v1 *runtime, nestlet_status_v1 *status);
void nestlet_runtime_free_v1(nestlet_runtime_v1 *runtime);

/* Methods are canonical protobuf method names, e.g. "CreateMachine". */
int nestlet_call_start_v1(nestlet_runtime_v1 *runtime, nestlet_bytes_v1 method,
    int mode, nestlet_call_v1 **out);
/* Borrows fd and copies id/role before returning. The unary call emits a protobuf Disk. */
int nestlet_call_import_disk_v1(nestlet_runtime_v1 *runtime, int fd,
    nestlet_bytes_v1 id, nestlet_bytes_v1 role, nestlet_call_v1 **out);
/* Send copies bytes on success and retains no foreign pointer. */
int nestlet_call_send_v1(nestlet_call_v1 *call, nestlet_bytes_v1 message);
int nestlet_call_finish_input_v1(nestlet_call_v1 *call);
/* Borrowed Linux fds. Poll, but never read or close them. */
int nestlet_call_read_fd_v1(nestlet_call_v1 *call);
int nestlet_call_write_fd_v1(nestlet_call_v1 *call);
/* After TERMINAL, status owns the gRPC code, message and grpc-status-details-bin. */
int nestlet_call_recv_v1(nestlet_call_v1 *call, nestlet_buffer_v1 *message,
    nestlet_status_v1 *status);
int nestlet_call_cancel_v1(nestlet_call_v1 *call);
void nestlet_call_free_v1(nestlet_call_v1 *call);

#ifdef __cplusplus
}
#endif
#endif
