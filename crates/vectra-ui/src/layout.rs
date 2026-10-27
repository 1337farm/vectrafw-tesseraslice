use crate::theme::{ELECTRIC_VIOLET, STATUS_MINT};

pub enum VaultStatus {
    UsbIngestingToEmmc { progress: f32 },
    EmmcVaultLockedUsbSafeToRemove,
    Idle,
}

pub struct StatusBanner {
    pub border_color: Option<u32>,
    pub progress_bar: Option<(u32, f32)>, // color, progress
}

pub fn render_vault_status_banner(status: &VaultStatus, _width: u32, _height: u32) -> StatusBanner {
    match status {
        VaultStatus::UsbIngestingToEmmc { progress } => StatusBanner {
            border_color: None,
            progress_bar: Some((ELECTRIC_VIOLET, *progress)),
        },
        VaultStatus::EmmcVaultLockedUsbSafeToRemove => StatusBanner {
            border_color: Some(STATUS_MINT),
            progress_bar: None,
        },
        VaultStatus::Idle => StatusBanner {
            border_color: None,
            progress_bar: None,
        },
    }
}
