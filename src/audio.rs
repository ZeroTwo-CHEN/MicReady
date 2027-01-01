use windows::{
    core::{Interface, Result, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{ERROR_NOT_FOUND, E_INVALIDARG},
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

const MAX_PACKETS: usize = 200;
pub const START_MS: u32 = 250;
const BATCH_MS: u32 = 500;

// Use at most half the endpoint buffer. An unknown capacity keeps the old cadence.
fn interval_limit(frames: u32, rate: u32) -> u32 {
    if frames == 0 || rate == 0 {
        return START_MS;
    }
    let half_ms = u64::from(frames) * 500 / u64::from(rate);
    if half_ms >= u64::from(BATCH_MS) {
        BATCH_MS
    } else {
        half_ms.clamp(10, u64::from(START_MS)) as u32
    }
}

fn batch_too_large(packets: usize, interval: u32) -> bool {
    packets * BATCH_MS as usize >= (MAX_PACKETS * 4 / 5) * interval as usize
}

pub struct Stream {
    pub device: Device,
    reader: IAudioCaptureClient,
    client: IAudioClient,
    limit_ms: u32,
    seen_packet: bool,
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
            if endpoint.GetState()? != DEVICE_STATE_ACTIVE {
                return Err(ERROR_NOT_FOUND.to_hresult().into());
            }
            if flow.GetDataFlow()? != eCapture {
                return Err(E_INVALIDARG.into());
            }
            let device = describe(&endpoint)?;
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let rate = (*format).nSamplesPerSec;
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
            let limit_ms = interval_limit(client.GetBufferSize().unwrap_or(0), rate);
            let reader: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Self {
                device,
                reader,
                client,
                limit_ms,
                seen_packet: false,
            })
        }
    }

    pub fn interval_ms(&self) -> u32 {
        if self.seen_packet {
            self.limit_ms
        } else {
            self.limit_ms.min(START_MS)
        }
    }

    pub fn drain(&mut self) -> Result<bool> {
        let interval = self.interval_ms();
        let mut received = false;
        // Release queued packets without reading, copying, or storing audio.
        for index in 0..MAX_PACKETS {
            let (mut ptr, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            unsafe {
                self.reader
                    .GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)?;
                if frames == 0 {
                    break;
                }
                self.reader.ReleaseBuffer(frames)?;
            }
            // Ignore the first packet's startup flag. Back off for this stream if
            // doubling the initial batch would approach the per-drain packet cap.
            let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            if (gap && self.seen_packet) || batch_too_large(index + 1, interval) {
                self.limit_ms = self.limit_ms.min(START_MS);
            }
            self.seen_packet = true;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_respects_buffer_capacity() {
        assert_eq!(interval_limit(48_000, 48_000), 500);
        assert_eq!(interval_limit(24_000, 48_000), 250);
        assert_eq!(interval_limit(9_600, 48_000), 100);
        assert_eq!(interval_limit(0, 48_000), 250);
        assert_eq!(interval_limit(48_000, 0), 250);
    }

    #[test]
    fn packet_limit_has_headroom() {
        assert!(!batch_too_large(25, 250));
        assert!(batch_too_large(80, 250));
        assert!(!batch_too_large(100, 500));
        assert!(batch_too_large(160, 500));
    }
}
