#ifndef PHONE_CHECK_H
#define PHONE_CHECK_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Opaque immutable context; safe for concurrent lookups from multiple threads. */
typedef struct PhoneCheckerHandle PhoneCheckerHandle;

/*
 * Copies dat_bytes and vcards_json into a new context. No network access.
 * Returns NULL on invalid input. If error_out is non-NULL, it receives either NULL or an owned
 * UTF-8 error string. Release that string with phone_checker_string_free.
 */
PhoneCheckerHandle *phone_checker_new(
    const uint8_t *dat_bytes,
    size_t dat_len,
    const char *vcards_json,
    char **error_out
);

/*
 * Offline lookup. Returns an owned UTF-8 JSON envelope:
 *   {"ok":true,"result":{...}} or {"ok":false,"error":"..."}
 * Release the returned string with phone_checker_string_free. A NULL return means a contained
 * internal failure prevented JSON allocation/serialization.
 */
char *phone_checker_lookup_json(
    const PhoneCheckerHandle *handle,
    const char *raw_number
);

/*
 * Explicitly online lookup with per-source timeout in milliseconds; 0 selects 6000 ms.
 * Synchronous: call from a background queue. Same JSON and ownership contract as the offline call.
 */
char *phone_checker_lookup_online_json(
    const PhoneCheckerHandle *handle,
    const char *raw_number,
    uint32_t timeout_ms
);

/* Accepts NULL. A live handle must be released exactly once, with no concurrent calls in flight. */
void phone_checker_free(PhoneCheckerHandle *handle);

/* Accepts NULL. Releases an error/result string returned by this library exactly once. */
void phone_checker_string_free(char *text);

#ifdef __cplusplus
}
#endif

#endif /* PHONE_CHECK_H */
