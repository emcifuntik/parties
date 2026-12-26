//! Which keys can be offered here: a passkey and a hardware key need
//! something of the system that not every system has.

use super::{KeyHome, KeyKind, RestoreIdentity, RestoreMethod};

/// What of the keys that are not on this device the client can ask for on
/// this system. What it cannot is not offered: a card or a button for it
/// would lead to "not available here" and nowhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyOffer {
    pub passkeys: bool,
    pub hardware_keys: bool,
}

impl KeyOffer {
    pub const ALL: Self = Self {
        passkeys: true,
        hardware_keys: true,
    };
    pub const NONE: Self = Self {
        passkeys: false,
        hardware_keys: false,
    };

    pub const fn has(self, kind: KeyKind) -> bool {
        match kind {
            KeyKind::Passkey => self.passkeys,
            KeyKind::HardwareKey => self.hardware_keys,
        }
    }

    /// The places a new key can live in.
    pub fn homes(self) -> impl Iterator<Item = KeyHome> {
        KeyHome::ALL.into_iter().filter(move |home| match home {
            KeyHome::Passkey => self.passkeys,
            KeyHome::Device => true,
            KeyHome::HardwareKey => self.hardware_keys,
        })
    }

    /// The ways `restore` offers that can bring a key back here. The key on
    /// record is brought back by what keeps it and by nothing else: that
    /// way stays, and says what is missing when it is taken.
    pub fn restores(self, restore: &RestoreIdentity) -> Vec<RestoreMethod> {
        let on_record = restore.missing.is_some();
        restore
            .methods()
            .iter()
            .copied()
            .filter(|method| match method {
                _ if on_record => true,
                RestoreMethod::Passkey => self.passkeys,
                RestoreMethod::HardwareKey => self.hardware_keys,
                RestoreMethod::Phrase | RestoreMethod::KeyFile => true,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_system_has_not_is_not_offered() {
        let homes = |offer: KeyOffer| offer.homes().collect::<Vec<_>>();
        assert_eq!(homes(KeyOffer::ALL), KeyHome::ALL);
        assert_eq!(homes(KeyOffer::NONE), [KeyHome::Device]);
        let hardware = KeyOffer {
            passkeys: false,
            hardware_keys: true,
        };
        assert_eq!(homes(hardware), [KeyHome::Device, KeyHome::HardwareKey]);
        assert_eq!(
            hardware.restores(&RestoreIdentity::new()),
            [
                RestoreMethod::Phrase,
                RestoreMethod::KeyFile,
                RestoreMethod::HardwareKey
            ]
        );
        assert_eq!(
            KeyOffer::NONE.restores(&RestoreIdentity::new()),
            [RestoreMethod::Phrase, RestoreMethod::KeyFile]
        );
        let locked = RestoreIdentity::locked("71:08".to_owned(), KeyKind::HardwareKey);
        assert_eq!(
            KeyOffer::NONE.restores(&locked),
            [RestoreMethod::HardwareKey]
        );
        assert!(!hardware.has(KeyKind::Passkey) && hardware.has(KeyKind::HardwareKey));
    }
}
