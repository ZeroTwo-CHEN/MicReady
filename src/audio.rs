use windows::{
    core::{Interface, Result, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::E_INVALIDARG,
        Media::Audio::*,
        System::Com::{StructuredStorage::PropVariantToStringAlloc, *},
    },
};

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

// GetId and PropVariantToStringAlloc both allocate strings with CoTaskMemAlloc.
unsafe fn take_text(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let text = String::from_utf16_lossy(ptr.as_wide());
    CoTaskMemFree(Some(ptr.0.cast()));
    text
}

fn describe(device: &IMMDevice) -> Result<Device> {
    unsafe {
        let id = take_text(device.GetId()?);
        let name = device
            .OpenPropertyStore(STGM_READ)
            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
            .and_then(|v| PropVariantToStringAlloc(&v))
            .map(|p| take_text(p))
            .unwrap_or_default();
        Ok(Device {
            id,
            name: if name.trim().is_empty() {
                "未命名输入设备".into()
            } else {
                name
            },
        })
    }
}

pub fn list() -> Result<Vec<Device>> {
    unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut result = Vec::new();
        for index in 0..devices.GetCount()? {
            // An endpoint may disappear while the menu is being built.
            if let Ok(mic) = devices.Item(index).and_then(|d| describe(&d)) {
                result.push(mic);
            }
        }
        result.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        Ok(result)
    }
}

pub fn default_id() -> Result<String> {
    unsafe {
        let device = enumerator()?.GetDefaultAudioEndpoint(eCapture, eConsole)?;
        Ok(take_text(device.GetId()?))
    }
}

pub struct Stream {
    pub device: Device,
    reader: IAudioCaptureClient,
    client: IAudioClient,
}

// All calls and releases run on the thread that initialized COM.
impl Stream {
    pub fn open(target: Option<&Device>) -> Result<Self> {
        unsafe {
            let devices = enumerator()?;
            let endpoint = match target {
                None => devices.GetDefaultAudioEndpoint(eCapture, eConsole)?,
                Some(mic) => {
                    let wide: Vec<_> = mic.id.encode_utf16().chain([0]).collect();
                    devices.GetDevice(PCWSTR(wide.as_ptr()))?
                }
            };
            let flow: IMMEndpoint = endpoint.cast()?;
            if flow.GetDataFlow()? != eCapture || endpoint.GetState()? != DEVICE_STATE_ACTIVE {
                return Err(E_INVALIDARG.into());
            }
            let device = describe(&endpoint)?;
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let init = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_NOPERSIST,
                10_000_000,
                0,
                format,
                None,
            );
            CoTaskMemFree(Some(format.cast()));
            init?;
            let reader: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Self {
                device,
                reader,
                client,
            })
        }
    }

    pub fn drain(&self) -> Result<bool> {
        let mut received = false;
        // Release queued packets without reading, copying, or storing audio.
        for _ in 0..200 {
            let (mut ptr, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            unsafe {
                self.reader
                    .GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)?;
                if frames == 0 {
                    break;
                }
                self.reader.ReleaseBuffer(frames)?;
            }
            received = true;
        }
        Ok(received)
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
