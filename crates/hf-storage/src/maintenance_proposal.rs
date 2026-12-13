//! Acquisition bound to a decoded confirmation proposal; no caller identity is invented.
use crate::{MaintenanceSession, SessionRequest};
use hf_application::{
    ctl::state_recover::{RecoveryFsPort, flow::RecoveryError},
    lease::LeasePort,
};
use hf_domain::ctl::recovery_proposal::RecoveryProposal;
use std::sync::Arc;
impl MaintenanceSession {
    pub fn acquire_proposal(
        proposal: &RecoveryProposal,
        fs: Arc<dyn RecoveryFsPort>,
        leases: Arc<dyn LeasePort>,
    ) -> std::result::Result<Self, RecoveryError> {
        let identity = session_identity;
        Self::acquire(
            &proposal.state_root,
            &SessionRequest {
                root_identity: identity(proposal.root_identity),
                lock_identity: proposal.lock_identity.map(identity),
            },
            fs,
            leases,
        )
        .map_err(|error| match error {
            crate::Error::Busy => RecoveryError::ActiveOwner,
            crate::Error::Replaced | crate::Error::InvalidRoot => RecoveryError::StaleConfirmation,
            _ => RecoveryError::InfrastructureUnavailable,
        })
    }
}

/// The session identity of a proposal identity. The proposal records the device as the signed
/// value `st_dev as i64`; the session compares the unsigned `MetadataExt::dev`. The cast keeps
/// every bit, so a Linux device number above `i32::MAX` survives the conversion unchanged.
pub(crate) fn session_identity(
    id: hf_domain::ctl::recovery_proposal::FileIdentity,
) -> hf_domain::capture::FileIdentity {
    hf_domain::capture::FileIdentity {
        device: id.dev as u64,
        inode: id.ino,
    }
}

#[cfg(test)]
mod tests {
    use super::session_identity;
    use hf_domain::ctl::recovery_proposal::FileIdentity;

    #[test]
    fn wide_and_narrow_device_numbers_keep_their_bits_in_both_directions() {
        let wide = i64::from(u32::MAX) + 42;
        for dev in [7, i64::from(i32::MAX), wide, -5, -1, i64::MIN] {
            let session = session_identity(FileIdentity { dev, ino: 9 });
            assert_eq!(session.device, dev as u64);
            assert_eq!(session.device as i64, dev);
            assert_eq!(session.inode, 9);
        }
    }
}
