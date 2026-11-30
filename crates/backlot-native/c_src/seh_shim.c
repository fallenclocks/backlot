#include <stdint.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

typedef void (*backlot_seh_thunk_t)(void* ctx);

#if defined(_MSC_VER)
static int backlot_seh_filter(
    unsigned long code,
    EXCEPTION_POINTERS* info,
    uint32_t* out_exception_code,
    uintptr_t* out_exception_addr
) {
    if (out_exception_code) {
        *out_exception_code = (uint32_t)code;
    }
    if (out_exception_addr) {
        if (info && info->ExceptionRecord) {
            *out_exception_addr = (uintptr_t)info->ExceptionRecord->ExceptionAddress;
        } else {
            *out_exception_addr = 0;
        }
    }
    return EXCEPTION_EXECUTE_HANDLER;
}
#endif

int32_t backlot_seh_try_call(
    backlot_seh_thunk_t fn,
    void* ctx,
    uint32_t* out_exception_code,
    uintptr_t* out_exception_addr
) {
    if (!fn) {
        return -1;
    }
    if (out_exception_code) {
        *out_exception_code = 0;
    }
    if (out_exception_addr) {
        *out_exception_addr = 0;
    }
#if defined(_MSC_VER)
    __try {
        fn(ctx);
        return 0;
    } __except (backlot_seh_filter(
        GetExceptionCode(),
        GetExceptionInformation(),
        out_exception_code,
        out_exception_addr
    )) {
        return 1;
    }
#else
    fn(ctx);
    return 0;
#endif
}

int32_t backlot_seh_probe_read_u64(
    const volatile uint64_t* ptr,
    uint64_t* out_value,
    uint32_t* out_exception_code,
    uintptr_t* out_exception_addr
) {
    if (out_value) {
        *out_value = 0;
    }
    if (out_exception_code) {
        *out_exception_code = 0;
    }
    if (out_exception_addr) {
        *out_exception_addr = 0;
    }
#if defined(_MSC_VER)
    __try {
        uint64_t val = *ptr;
        if (out_value) {
            *out_value = val;
        }
        return 0;
    } __except (backlot_seh_filter(
        GetExceptionCode(),
        GetExceptionInformation(),
        out_exception_code,
        out_exception_addr
    )) {
        return 1;
    }
#else
    if (!ptr) {
        if (out_exception_code) {
            *out_exception_code = 0xC0000005u;
        }
        return 1;
    }
    if (out_value) {
        *out_value = *ptr;
    }
    return 0;
#endif
}
