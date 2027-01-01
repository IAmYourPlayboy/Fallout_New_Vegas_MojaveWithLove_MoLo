use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;

const LINK_DEBOUNCE: Duration = Duration::from_millis(250);

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::Arc;

    use tokio::sync::Notify;
    use windows::Win32::Foundation::{HANDLE, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{
        CancelMibChangeNotify2, NotifyIpInterfaceChange, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
    };
    use windows::Win32::Networking::WinSock::AF_UNSPEC;

    struct SendHandle(HANDLE);
    unsafe impl Send for SendHandle {}

    pub struct NativeGuard {
        handle: SendHandle,
        raw_notify: *const Notify,
    }
    unsafe impl Send for NativeGuard {}

    unsafe extern "system" fn on_interface_change(
        caller_context: *const c_void,
        _row: *const MIB_IPINTERFACE_ROW,
        _notification_type: MIB_NOTIFICATION_TYPE,
    ) {
        let _ = std::panic::catch_unwind(|| {
            if !caller_context.is_null() {
                let notify = unsafe { &*(caller_context as *const Notify) };
                notify.notify_one();
            }
        });
    }

    impl NativeGuard {
        pub fn register(raw_trigger: Arc<Notify>) -> Result<Self, String> {
            let raw_notify = Arc::into_raw(raw_trigger);
            let mut handle = HANDLE::default();
            let err = unsafe {
                NotifyIpInterfaceChange(
                    AF_UNSPEC,
                    Some(on_interface_change),
                    Some(raw_notify as *const c_void),
                    false,
                    &mut handle,
                )
            };
            if err != NO_ERROR {
                unsafe {
                    drop(Arc::from_raw(raw_notify));
                }
                return Err(format!("NotifyIpInterfaceChange failed: {err:?}"));
            }
            Ok(Self {
                handle: SendHandle(handle),
                raw_notify,
            })
        }
    }

    impl Drop for NativeGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CancelMibChangeNotify2(self.handle.0);
                drop(Arc::from_raw(self.raw_notify));
            }
        }
    }
}

pub struct OsNetworkWatcher {
    #[cfg(windows)]
    _native: Option<imp::NativeGuard>,
    debounce_task: Option<JoinHandle<()>>,
}

impl OsNetworkWatcher {
    pub fn start(debounced_link_up: Arc<Notify>) -> Result<Self, String> {
        let raw_trigger = Arc::new(Notify::new());
        #[cfg(windows)]
        let native = Some(imp::NativeGuard::register(Arc::clone(&raw_trigger))?);

        let task = tokio::spawn(async move {
            loop {
                raw_trigger.notified().await;
                tokio::time::sleep(LINK_DEBOUNCE).await;
                debounced_link_up.notify_one();
            }
        });

        Ok(Self {
            #[cfg(windows)]
            _native: native,
            debounce_task: Some(task),
        })
    }
}

impl Drop for OsNetworkWatcher {
    fn drop(&mut self) {
        if let Some(t) = self.debounce_task.take() {
            t.abort();
        }
    }
}
