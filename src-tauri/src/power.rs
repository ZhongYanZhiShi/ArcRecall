//! A process-owned request can be released from any worker thread. In contrast,
//! SetThreadExecutionState would require balancing calls on the same OS thread.
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

pub(crate) struct SleepRequest {
    #[cfg(windows)]
    handle: OwnedHandle,
}

impl SleepRequest {
    pub(crate) fn acquire() -> Result<Self, String> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                Foundation::INVALID_HANDLE_VALUE,
                System::{
                    Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest},
                    Threading::{
                        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
                    },
                },
            };
            let mut reason: Vec<u16> = "ArcRecall 正在处理任务"
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let context = REASON_CONTEXT {
                Version: 0,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 {
                    SimpleReasonString: reason.as_mut_ptr(),
                },
            };
            let raw = unsafe { PowerCreateRequest(&context) };
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return Err(format!(
                    "无法创建防休眠请求：{}",
                    std::io::Error::last_os_error()
                ));
            }
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            if unsafe { PowerSetRequest(handle.as_raw_handle(), PowerRequestSystemRequired) } == 0 {
                return Err(format!(
                    "无法启用防休眠请求：{}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self { handle })
        }
        #[cfg(not(windows))]
        Err("当前平台尚不支持防休眠。".into())
    }
}

impl Drop for SleepRequest {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Power::{
                PowerClearRequest, PowerRequestSystemRequired,
            };
            PowerClearRequest(self.handle.as_raw_handle(), PowerRequestSystemRequired);
        }
        // Closing the last handle also cleans up the request, including on exit.
    }
}
