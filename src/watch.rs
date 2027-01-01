// COM can invoke this sink on a worker thread. Only post a hint to the tray STA.
// Never retain the callback device ID (it can also be null).
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use windows::{
    core::{implement, Result, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Media::Audio::*,
        System::Com::{CoCreateInstance, CLSCTX_ALL},
        UI::{Shell::PropertiesSystem::PROPERTYKEY, WindowsAndMessaging::PostMessageW},
    },
};

#[implement(IMMNotificationClient)]
struct Sink {
    destination: Arc<AtomicUsize>,
}
impl Sink {
    fn signal(&self) {
        let hwnd = self.destination.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd as _),
                    super::DEFAULT_CHANGED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}
#[allow(non_snake_case)]
impl IMMNotificationClient_Impl for Sink_Impl {
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eCapture && role == eConsole {
            self.signal();
        }
        Ok(())
    }
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

pub struct Watch {
    enumerator: IMMDeviceEnumerator,
    sink: IMMNotificationClient,
    destination: Arc<AtomicUsize>,
}
impl Watch {
    pub fn register(hwnd: HWND) -> Result<Self> {
        let destination = Arc::new(AtomicUsize::new(hwnd.0 as usize));
        let sink: IMMNotificationClient = Sink {
            destination: destination.clone(),
        }
        .into();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            enumerator.RegisterEndpointNotificationCallback(&sink)?;
            Ok(Self {
                enumerator,
                sink,
                destination,
            })
        }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.destination.store(0, Ordering::Release);
        unsafe {
            if self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.sink)
                .is_err()
            {
                // Keep the sink alive until process exit if the server may still use it.
                std::mem::forget(self.sink.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        core::w,
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, PeekMessageW, HWND_MESSAGE, MSG, PM_REMOVE,
            WINDOW_EX_STYLE, WINDOW_STYLE,
        },
    };

    #[test]
    fn only_default_capture_notifies_the_tray() -> Result<()> {
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                None,
                None,
            )?;
            let destination = Arc::new(AtomicUsize::new(hwnd.0 as usize));
            let sink: IMMNotificationClient = Sink {
                destination: destination.clone(),
            }
            .into();
            let message = crate::DEFAULT_CHANGED;
            let notified =
                || PeekMessageW(&mut MSG::default(), hwnd, message, message, PM_REMOVE).as_bool();
            sink.OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())?;
            sink.OnDefaultDeviceChanged(eCapture, eCommunications, PCWSTR::null())?;
            assert!(!notified());
            // No default device is also a change, with a null device ID.
            sink.OnDefaultDeviceChanged(eCapture, eConsole, PCWSTR::null())?;
            assert!(notified());
            destination.store(0, Ordering::Release);
            sink.OnDefaultDeviceChanged(eCapture, eConsole, w!("ignored"))?;
            assert!(!notified());
            DestroyWindow(hwnd)
        }
    }
}
