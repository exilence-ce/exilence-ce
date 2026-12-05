//! Slice names, the [`Event`] enum and the [`Slice`] trait.

use crate::slices::*;

/// A state slice: pushed whole as an [`Event`].
pub trait Slice: Clone + Default + PartialEq + 'static {
    /// The name of this slice.
    const NAME: SliceName;

    /// This slice in `slices`.
    fn get(slices: &Slices) -> &Self;

    /// This slice in `slices`, mutably.
    fn get_mut(slices: &mut Slices) -> &mut Self;
}

/// Declares [`SliceName`], [`Event`], [`Slices`] and the [`Slice`] impls from
/// one list of `Variant => field: Type`.
macro_rules! slices {
    ($($variant:ident => $field:ident: $ty:ty,)*) => {
        /// The name of a state slice.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum SliceName {
            $($variant,)*
        }

        impl SliceName {
            /// Every slice, in declaration order.
            pub const ALL: &[SliceName] = &[$(SliceName::$variant,)*];
        }

        /// What the core pushes to its subscribers: one slice, whole, or a toast.
        #[derive(Clone, Debug, PartialEq)]
        pub enum Event {
            $($variant($ty),)*
            Toast(Toast),
        }

        impl Event {
            /// The slice this event carries; `None` for a toast.
            pub const fn slice(&self) -> Option<SliceName> {
                match self {
                    $(Event::$variant(_) => Some(SliceName::$variant),)*
                    Event::Toast(_) => None,
                }
            }
        }

        /// Every slice; the core's whole state.
        #[derive(Clone, Debug, Default, PartialEq)]
        pub struct Slices {
            $(pub $field: $ty,)*
        }

        impl Slices {
            /// The event carrying the current value of slice `name`.
            pub fn event(&self, name: SliceName) -> Event {
                match name {
                    $(SliceName::$variant => Event::$variant(self.$field.clone()),)*
                }
            }
        }

        $(
            impl Slice for $ty {
                const NAME: SliceName = SliceName::$variant;

                fn get(slices: &Slices) -> &Self {
                    &slices.$field
                }

                fn get_mut(slices: &mut Slices) -> &mut Self {
                    &mut slices.$field
                }
            }
        )*
    };
}

slices! {
    Session => session: Session,
    Status => status: Status,
    RateLimit => rate_limit: RateLimit,
    Profiles => profiles: Profiles,
    Prices => prices: Prices,
    NetWorth => net_worth: NetWorth,
    Items => items: Items,
    Charts => charts: Charts,
    Group => group: Group,
    Notifications => notifications: Notifications,
    Settings => settings: Settings,
    Update => update: Update,
    LegacyImport => legacy_import: LegacyImport,
}
