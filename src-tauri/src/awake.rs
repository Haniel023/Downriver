//! Keeps the PC from sleeping, and wakes it up.

use std::ptr::null;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
};
use windows_sys::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows_sys::Win32::System::Threading::{
    CancelWaitableTimer, CreateWaitableTimerW, POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT,
    REASON_CONTEXT_0, SetWaitableTimer,
};

pub struct Awake {
    request: HANDLE,
    timer: HANDLE,
    busy: bool,
    wake_at: Option<u64>,
}

// SAFETY: both handles may be used from any thread.
unsafe impl Send for Awake {}

impl Awake {
    pub fn new() -> Self {
        // Windows shows this to people who ask what keeps their PC awake.
        let mut reason: Vec<u16> = "Downloading files\0".encode_utf16().collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: reason.as_mut_ptr(),
            },
        };
        // SAFETY: the context and its text outlive the call, which copies them.
        let (request, timer) = unsafe {
            (
                PowerCreateRequest(&context),
                CreateWaitableTimerW(null(), 1, null()),
            )
        };
        Self {
            request,
            timer,
            busy: false,
            wake_at: None,
        }
    }

    /// Stays awake while `busy`, and wakes up at `wake_at`, in milliseconds since 1970.
    pub fn update(&mut self, busy: bool, wake_at: Option<u64>) {
        if busy != self.busy && self.request != INVALID_HANDLE_VALUE {
            self.busy = busy;
            // SAFETY: the handle is valid until `self` is dropped.
            unsafe {
                match busy {
                    true => PowerSetRequest(self.request, PowerRequestSystemRequired),
                    false => PowerClearRequest(self.request, PowerRequestSystemRequired),
                };
            }
        }
        if wake_at != self.wake_at && !self.timer.is_null() {
            self.wake_at = wake_at;
            // SAFETY: as above, and no callback is involved.
            unsafe {
                match wake_at {
                    Some(at) => {
                        // Windows counts in 100 nanoseconds since 1601.
                        let due = (at as i64 + 11_644_473_600_000) * 10_000;
                        SetWaitableTimer(self.timer, &due, 0, None, null(), 1)
                    }
                    None => CancelWaitableTimer(self.timer),
                };
            }
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: nothing uses the handles after this.
        unsafe {
            CloseHandle(self.request);
            CloseHandle(self.timer);
        }
    }
}
