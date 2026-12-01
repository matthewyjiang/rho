//! The `Emulation` domain.

use super::{Command, Empty};
use serde::Serialize;

/// `Emulation.setDeviceMetricsOverride`: renders the tab at this size,
/// whatever its window's.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDeviceMetricsOverride {
    pub width: u32,
    pub height: u32,
    pub device_scale_factor: f64,
    pub mobile: bool,
}

impl Command for SetDeviceMetricsOverride {
    const METHOD: &'static str = "Emulation.setDeviceMetricsOverride";
    type Response = Empty;
}
