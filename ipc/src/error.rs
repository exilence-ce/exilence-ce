//! [`IpcError`], the error of every core call.

use std::fmt;

use wire::v1::ErrorReason;

use crate::message::{Message, MessageKey};

/// Why a core call failed. The UI uses it only for inline form errors (Group
/// name and password, Profile name); everything else reaches the user through
/// the core's notifications and toasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IpcError {
    /// A GGG request would exceed the rate limit (F7).
    RateLimited { seconds_left: u64 },
    /// poe.ninja answered `429 Too Many Requests`.
    NinjaRateLimited,
    /// The operation slot is taken, e.g. by a running Snapshot.
    Busy,
    /// A Snapshot cannot start: the session is not ready, the league has
    /// no tabs, or prices of the price league are missing or updating (F3).
    NotReady,
    /// The backend cannot be reached.
    Offline,
    /// The Login is no longer valid; the user has to sign in again.
    SessionExpired,
    /// The same account connected elsewhere (F13, D25).
    Superseded,
    /// A form field holds an invalid value.
    Validation { field: Field, key: MessageKey },
    /// The backend refused the call, for the reason of its `ErrorDetail`.
    Backend { reason: ErrorReason },
    /// Anything else; the correlation ID finds it in the log (F20).
    Internal { correlation_id: String },
}

/// A form field with inline validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    GroupName,
    GroupPassword,
    /// The Profile dialog (F2).
    ProfileName,
    ProfileLeague,
    ProfilePriceLeague,
    /// Settings (F4, F5, F17).
    AutoSnapshotMinutes,
    PriceThreshold,
    TotalPriceThreshold,
    UiScale,
    GlassOpacity,
    /// The item table's page size (F11).
    ItemTablePageSize,
    /// The custom-price dialog (F6).
    CustomPrice,
}

/// The message of a backend refusal.
fn backend_message(reason: ErrorReason) -> MessageKey {
    match reason {
        ErrorReason::SessionExpired => MessageKey::ErrorSessionExpired,
        ErrorReason::Superseded => MessageKey::ErrorSuperseded,
        ErrorReason::GggRefreshFailed => MessageKey::ErrorGggRefreshFailed,
        ErrorReason::GroupNameTaken => MessageKey::ErrorGroupNameTaken,
        ErrorReason::GroupNotFound => MessageKey::ErrorGroupNotFound,
        ErrorReason::WrongPassword => MessageKey::ErrorWrongPassword,
        ErrorReason::NotInGroup => MessageKey::ErrorNotInGroup,
        ErrorReason::GggAuthFailed => MessageKey::ErrorGggAuthFailed,
        ErrorReason::Unspecified | ErrorReason::InvalidArgument => MessageKey::ErrorBackend,
    }
}

impl IpcError {
    /// The message the UI shows for this error.
    pub fn message(&self) -> Message {
        match self {
            Self::RateLimited { seconds_left } => {
                Message::new(MessageKey::ErrorRateLimited).arg("seconds", *seconds_left)
            }
            Self::NinjaRateLimited => MessageKey::ErrorNinjaRateLimited.into(),
            Self::Busy => MessageKey::ErrorBusy.into(),
            Self::NotReady => MessageKey::ErrorNotReady.into(),
            Self::Offline => MessageKey::ErrorOffline.into(),
            Self::SessionExpired => MessageKey::ErrorSessionExpired.into(),
            Self::Superseded => MessageKey::ErrorSuperseded.into(),
            Self::Validation { key, .. } => (*key).into(),
            Self::Backend { reason } => backend_message(*reason).into(),
            Self::Internal { correlation_id } => Message::new(MessageKey::ErrorInternal)
                .arg("correlation_id", correlation_id.as_str()),
        }
    }
}

/// For logs, which are English only (F20); never shown to the user.
impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RateLimited { seconds_left } => write!(f, "rate limited for {seconds_left} s"),
            Self::NinjaRateLimited => {
                f.write_str("rate limited by poe.ninja (429 Too Many Requests)")
            }
            Self::Busy => f.write_str("busy"),
            Self::NotReady => f.write_str("not ready for a Snapshot"),
            Self::Offline => f.write_str("offline"),
            Self::SessionExpired => f.write_str("session expired"),
            Self::Superseded => f.write_str("superseded"),
            Self::Validation { field, key } => write!(f, "invalid {field:?}: {}", key.id()),
            Self::Backend { reason } => write!(f, "backend refused: {reason:?}"),
            Self::Internal { correlation_id } => write!(f, "internal error {correlation_id}"),
        }
    }
}

impl std::error::Error for IpcError {}
