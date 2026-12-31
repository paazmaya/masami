use crate::error::{AppError, AppResult};
use cpal::traits::{DeviceTrait, HostTrait};

pub fn probe_default_input() -> AppResult<cpal::Device> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or_else(|| {
        if host
            .input_devices()
            .is_ok_and(|mut devices| devices.next().is_none())
        {
            AppError::new("microphoneNotAvailable")
        } else {
            AppError::new("microphonePermissionDenied")
        }
    })?;
    device
        .default_input_config()
        .map_err(|_| AppError::new("microphoneConfigurationUnavailable"))?;
    Ok(device)
}
