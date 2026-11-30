//! C-compatible FFI for iOS and other embedders.
//!
//! Every exported lookup returns an owned UTF-8 JSON string. No Rust panic is allowed to unwind
//! into the caller. See `include/phone_check.h` and `docs/ios.md` for the ownership contract.

use crate::{ffi_error_json, ffi_success_json, PhoneChecker, DEFAULT_ONLINE_TIMEOUT};
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;
use std::time::Duration;

/// Opaque, immutable lookup context. It is safe to use from multiple threads concurrently.
pub struct PhoneCheckerHandle {
    checker: PhoneChecker,
}

fn owned_c_string(text: String) -> *mut c_char {
    CString::new(text.replace('\0', "\\0"))
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

unsafe fn set_error(error_out: *mut *mut c_char, message: String) {
    if !error_out.is_null() {
        // SAFETY: the caller supplies a writable optional out-pointer; see the exported contract.
        unsafe { *error_out = owned_c_string(message) };
    }
}

fn lookup_json(handle: *const PhoneCheckerHandle, raw_number: *const c_char) -> String {
    if handle.is_null() {
        return ffi_error_json("phone checker handle is null");
    }
    if raw_number.is_null() {
        return ffi_error_json("raw number is null");
    }
    // SAFETY: null was rejected; the C contract requires a valid live handle and NUL-terminated input.
    let checker = unsafe { &(*handle).checker };
    // SAFETY: null was rejected; the C contract requires a valid NUL-terminated UTF-8 string.
    let raw = unsafe { CStr::from_ptr(raw_number) };
    let raw = match raw.to_str() {
        Ok(raw) => raw,
        Err(_) => return ffi_error_json("raw number is not valid UTF-8"),
    };
    ffi_success_json(&checker.lookup(raw))
}

fn lookup_online_json(
    handle: *const PhoneCheckerHandle,
    raw_number: *const c_char,
    timeout_ms: u32,
) -> String {
    if handle.is_null() {
        return ffi_error_json("phone checker handle is null");
    }
    if raw_number.is_null() {
        return ffi_error_json("raw number is null");
    }
    // SAFETY: null was rejected; the C contract requires a valid live handle and NUL-terminated input.
    let checker = unsafe { &(*handle).checker };
    // SAFETY: null was rejected; the C contract requires a valid NUL-terminated UTF-8 string.
    let raw = unsafe { CStr::from_ptr(raw_number) };
    let raw = match raw.to_str() {
        Ok(raw) => raw,
        Err(_) => return ffi_error_json("raw number is not valid UTF-8"),
    };
    let timeout = if timeout_ms == 0 {
        DEFAULT_ONLINE_TIMEOUT
    } else {
        Duration::from_millis(u64::from(timeout_ms))
    };
    ffi_success_json(&checker.lookup_online(raw, timeout))
}

/// Copy a DAT image and yellow-page JSON into a new thread-safe lookup context.
///
/// On failure returns null and, when `error_out` is non-null, stores an owned error string there.
/// The caller must release that string with [`phone_checker_string_free`].
///
/// # Safety
/// `dat_bytes` must point to `dat_len` readable bytes (or be null only when `dat_len == 0`).
/// `vcards_json` must be a valid NUL-terminated UTF-8 string. `error_out` must be writable when
/// non-null. The input buffers are borrowed only for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn phone_checker_new(
    dat_bytes: *const u8,
    dat_len: usize,
    vcards_json: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut PhoneCheckerHandle {
    if !error_out.is_null() {
        // SAFETY: guaranteed by the caller's writable out-pointer contract.
        unsafe { *error_out = std::ptr::null_mut() };
    }
    let created = catch_unwind(AssertUnwindSafe(|| {
        if dat_bytes.is_null() && dat_len != 0 {
            return Err("DAT bytes are null".to_owned());
        }
        if vcards_json.is_null() {
            return Err("vCards JSON is null".to_owned());
        }
        let dat = if dat_len == 0 {
            Vec::new()
        } else {
            // SAFETY: the exported contract guarantees this readable range and non-null was checked.
            unsafe { slice::from_raw_parts(dat_bytes, dat_len) }.to_vec()
        };
        // SAFETY: null was rejected and the exported contract guarantees a NUL-terminated string.
        let yellow = unsafe { CStr::from_ptr(vcards_json) };
        let yellow = yellow
            .to_str()
            .map_err(|_| "vCards JSON is not valid UTF-8".to_owned())?;
        PhoneChecker::from_bytes(dat, yellow).map_err(|error| error.to_string())
    }));
    match created {
        Ok(Ok(checker)) => Box::into_raw(Box::new(PhoneCheckerHandle { checker })),
        Ok(Err(error)) => {
            // SAFETY: forwarded from this function's out-pointer contract.
            unsafe { set_error(error_out, error) };
            std::ptr::null_mut()
        }
        Err(_) => {
            // SAFETY: forwarded from this function's out-pointer contract.
            unsafe { set_error(error_out, "internal Rust panic was contained".to_owned()) };
            std::ptr::null_mut()
        }
    }
}

/// Perform an offline lookup and return `{"ok":true,"result":...}` or `{"ok":false,"error":...}`.
///
/// # Safety
/// `handle` must be a live pointer from [`phone_checker_new`] and `raw_number` must be a valid
/// NUL-terminated UTF-8 string. The returned string is owned by the caller.
#[no_mangle]
pub unsafe extern "C" fn phone_checker_lookup_json(
    handle: *const PhoneCheckerHandle,
    raw_number: *const c_char,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| lookup_json(handle, raw_number)))
        .map(owned_c_string)
        .unwrap_or(std::ptr::null_mut())
}

/// Perform an explicitly online lookup. `timeout_ms == 0` selects the 6000 ms default.
///
/// # Safety
/// The pointer contracts are identical to [`phone_checker_lookup_json`]. Call from a background
/// thread because network requests are synchronous.
#[no_mangle]
pub unsafe extern "C" fn phone_checker_lookup_online_json(
    handle: *const PhoneCheckerHandle,
    raw_number: *const c_char,
    timeout_ms: u32,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        lookup_online_json(handle, raw_number, timeout_ms)
    }))
    .map(owned_c_string)
    .unwrap_or(std::ptr::null_mut())
}

/// Destroy a handle. Null is accepted. Each handle must be freed exactly once.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`phone_checker_new`], with no concurrent use.
#[no_mangle]
pub unsafe extern "C" fn phone_checker_free(handle: *mut PhoneCheckerHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the exported contract transfers one live owned handle to this function.
        drop(unsafe { Box::from_raw(handle) });
    }));
}

/// Release a string returned by this library. Null is accepted.
///
/// # Safety
/// `text` must be null or a pointer returned by this library that has not already been freed.
#[no_mangle]
pub unsafe extern "C" fn phone_checker_string_free(text: *mut c_char) {
    if text.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the exported contract transfers one owned C string to this function.
        drop(unsafe { CString::from_raw(text) });
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::build_dat;

    #[test]
    fn ffi_smoke_test_is_offline_and_owns_its_strings() {
        let dat = build_dat(&[(1380013, 1, "北京|北京|100000|010")]);
        let yellow = CString::new("[]").expect("static JSON");
        let mut error = std::ptr::null_mut();
        // SAFETY: all buffers remain live for the constructor, which copies them.
        let handle =
            unsafe { phone_checker_new(dat.as_ptr(), dat.len(), yellow.as_ptr(), &mut error) };
        assert!(!handle.is_null());
        assert!(error.is_null());
        let number = CString::new("+86 138-0013-8000").expect("static number");
        // SAFETY: the handle and number are live; the returned JSON is released below.
        let json = unsafe { phone_checker_lookup_json(handle, number.as_ptr()) };
        assert!(!json.is_null());
        // SAFETY: json is an owned library string.
        let value = unsafe { CStr::from_ptr(json) }.to_str().expect("UTF-8");
        let value: serde_json::Value = serde_json::from_str(value).expect("JSON envelope");
        assert_eq!(value["ok"], true);
        assert_eq!(value["result"]["geo"]["province"], "北京");
        assert!(value["result"].get("online").is_none());
        // SAFETY: each owned pointer is released exactly once.
        unsafe {
            phone_checker_string_free(json);
            phone_checker_free(handle);
        }
    }

    #[test]
    fn ffi_rejects_null_handle_without_panicking() {
        let number = CString::new("100000").expect("static number");
        // SAFETY: a null handle is explicitly supported and returns an error envelope.
        let json = unsafe { phone_checker_lookup_json(std::ptr::null(), number.as_ptr()) };
        // SAFETY: json is an owned library string.
        let value = unsafe { CStr::from_ptr(json) }.to_str().expect("UTF-8");
        assert!(value.contains("\"ok\":false"));
        // SAFETY: release the owned string once.
        unsafe { phone_checker_string_free(json) };
    }
}
