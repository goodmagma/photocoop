//! The phone connected over USB, checked every couple of seconds while the user picks a
//! source.

use std::sync::Arc;
use std::time::Duration;

use photocoop_core::{ErrorKind, Source};
use photocoop_mtp::{MtpOptions, MtpSource, list_devices};
use serde::Serialize;

use crate::error::UiError;

const LIST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum PhoneState {
    /// No phone connected.
    None,
    /// A phone is connected but its files cannot be reached: locked, not set to "File
    /// transfer", or the access prompt is waiting.
    Locked {
        label: String,
    },
    /// Ready to list its photos.
    Ready {
        label: String,
    },
    Error {
        error: UiError,
    },
}

/// The phone opened last, kept open while it stays connected.
#[derive(Default)]
pub(crate) struct PhoneSlot {
    open: Option<(String, Arc<MtpSource>)>,
}

impl PhoneSlot {
    pub fn check(&mut self) -> PhoneState {
        let devices = match list_devices(LIST_TIMEOUT) {
            Ok(devices) => devices,
            Err(err) => return PhoneState::Error { error: err.into() },
        };
        if let Some((pnp_id, source)) = &self.open
            && devices.iter().any(|d| &d.pnp_id == pnp_id)
        {
            return PhoneState::Ready { label: source.label().to_string() };
        }
        self.open = None;
        let mut locked = None;
        let mut error = None;
        for device in &devices {
            match MtpSource::open(&device.pnp_id, MtpOptions::default()) {
                // Cameras and music players can show up too: only phones speak MTP.
                Ok(source) if !source.details().protocol.to_ascii_uppercase().starts_with("MTP") => {}
                Ok(source) => {
                    let label = source.label().to_string();
                    self.open = Some((device.pnp_id.clone(), Arc::new(source)));
                    return PhoneState::Ready { label };
                }
                Err(err) if err.kind == ErrorKind::AccessDenied => {
                    let name =
                        [&device.friendly_name, &device.description].into_iter().find(|s| !s.is_empty());
                    locked = Some(name.cloned().unwrap_or_default());
                }
                Err(err) => error = Some(err),
            }
        }
        match (locked, error) {
            (Some(label), _) => PhoneState::Locked { label },
            (None, Some(err)) => PhoneState::Error { error: err.into() },
            (None, None) => PhoneState::None,
        }
    }

    pub fn source(&self) -> Option<Arc<MtpSource>> {
        self.open.as_ref().map(|(_, source)| source.clone())
    }

    /// Forgets the open phone, so the next check opens it again.
    pub fn forget(&mut self) {
        self.open = None;
    }
}
