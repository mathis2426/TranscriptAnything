//! Device selection and listing (for the UI and the example tool).

use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};
use ta_core::audio::Track;
use ta_core::{Error, Result};

/// Which device a source opens.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum DeviceSelector {
    /// The system default device. Sources follow it: when the user changes
    /// the default device, the stream is reopened on the new one.
    #[default]
    Default,
    /// A specific device, by the `id` returned by [`list_devices`].
    Id(String),
}

impl DeviceSelector {
    /// `None` or an empty string selects the default device.
    pub fn from_option(id: Option<&str>) -> Self {
        match id {
            Some(id) if !id.trim().is_empty() => Self::Id(id.trim().to_owned()),
            _ => Self::Default,
        }
    }
}

/// A capture-capable device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Stable identifier (`<host>:<device>`, e.g. `wasapi:{0.0.1.00000000}.{…}`).
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// [`Track::Mic`] for inputs, [`Track::System`] for outputs (captured by
    /// loopback).
    pub track: Track,
    pub is_default: bool,
    /// Whether this device can be recorded on this OS with the current
    /// backends (outputs: Windows only for now).
    pub capture_supported: bool,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
}

/// Whether system audio (loopback) capture is implemented on this OS.
pub const LOOPBACK_SUPPORTED: bool = cfg!(windows);

pub(crate) fn cpal_error(context: &str, e: impl std::fmt::Display) -> Error {
    Error::Audio(format!("{context}: {e}"))
}

pub(crate) fn device_name(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_owned())
        .unwrap_or_else(|_| "unknown device".to_owned())
}

pub(crate) fn device_id(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

/// Lists input devices (microphones) and output devices (system audio) of
/// the default audio host.
pub fn list_devices() -> Result<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    let default_in = host.default_input_device().and_then(|d| device_id(&d));
    let default_out = host.default_output_device().and_then(|d| device_id(&d));
    let mut out = Vec::new();

    for device in host
        .input_devices()
        .map_err(|e| cpal_error("listing input devices", e))?
    {
        let Some(id) = device_id(&device) else {
            continue;
        };
        let config = device.default_input_config().ok();
        out.push(DeviceInfo {
            is_default: default_in.as_deref() == Some(id.as_str()),
            name: device_name(&device),
            id,
            track: Track::Mic,
            capture_supported: true,
            sample_rate: config.as_ref().map(|c| c.sample_rate()),
            channels: config.as_ref().map(|c| c.channels()),
        });
    }
    for device in host
        .output_devices()
        .map_err(|e| cpal_error("listing output devices", e))?
    {
        let Some(id) = device_id(&device) else {
            continue;
        };
        let config = device.default_output_config().ok();
        out.push(DeviceInfo {
            is_default: default_out.as_deref() == Some(id.as_str()),
            name: device_name(&device),
            id,
            track: Track::System,
            capture_supported: LOOPBACK_SUPPORTED,
            sample_rate: config.as_ref().map(|c| c.sample_rate()),
            channels: config.as_ref().map(|c| c.channels()),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_from_option() {
        assert_eq!(DeviceSelector::from_option(None), DeviceSelector::Default);
        assert_eq!(
            DeviceSelector::from_option(Some(" ")),
            DeviceSelector::Default
        );
        assert_eq!(
            DeviceSelector::from_option(Some("wasapi:{x}")),
            DeviceSelector::Id("wasapi:{x}".into())
        );
    }

    #[test]
    fn listing_does_not_panic_without_hardware() {
        // CI runners and this dev box have no sound card: an error or an
        // empty list are both acceptable, a panic is not.
        let _ = list_devices();
    }
}
