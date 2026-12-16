//! The text form of a join code: everything a new person needs to reach a
//! party and to join it, in one code
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 5.2).
//!
//! # What a code holds
//!
//! The bits below, most significant first, cut into symbols of five bits;
//! the last symbol is filled up with zero bits. Six check symbols follow.
//!
//! | Bits | Field | |
//! |---|---|---|
//! | 5 | Version | [`CODE_VERSION`]: the first symbol of every code, `1` |
//! | 2 | Kind of host | 0 an IPv4 address, 1 an IPv6 address, 2 a DNS name; 3 is not used |
//! | 1 | Has a secret | 0 for a code that only says where a party is and which key it has |
//! | 32, 128, or 8 + 6 per character | Host | The address in network order; or the length of the name (1 to 253) and its characters, each as its place in [`NAME_ALPHABET`] |
//! | 16 | Port | 1 to 65535 |
//! | 50 | Secret | Only with the flag: the ten symbols of a [`JoinCode`] |
//! | 256 | Server key | The whole Ed25519 key, not a hash of it |
//! | 0 to 4 | Padding | Zero |
//! | 30 | Check | Six symbols, see below |
//!
//! | Host | With a secret | Without |
//! |---|---|---|
//! | IPv4 address | 79 symbols, 94 characters as written | 69 symbols |
//! | IPv6 address | 98 symbols, 117 characters | 88 symbols |
//! | A name of `n` characters | `ceil((338 + 6n) / 5) + 6` symbols: 94 for the 17 of `voice.example.org` | ten fewer |
//!
//! The longest code, with a name of 253 characters, has
//! [`MAX_CODE_SYMBOLS`] symbols.
//!
//! # How it is written and read
//!
//! The symbols are those of the secret ([`JOIN_CODE_ALPHABET`], Crockford's
//! Base32), written in groups of five with a hyphen between two groups.
//! Reading ignores case, hyphens and white space anywhere (a code pasted
//! from a message may be broken over lines), takes `O` for `0` and `I` and
//! `L` for `1`, and refuses everything else. A code has exactly one bit
//! pattern for what it holds: padding that is not zero, a name that is an
//! address, a kind that is not used and symbols after the end are refused.
//!
//! # The check
//!
//! The six check symbols are the checksum of Bech32 (BIP-173: a BCH code
//! over the field of 32 elements) with a constant of its own. It refuses
//! every code in which one symbol was replaced by another, and every code
//! in which two neighbouring symbols changed places, at every length a code
//! can have; the tests go through all of them. Among other mistakes it
//! lets one in about 2^30 pass. A typing mistake is therefore told before
//! anything is sent anywhere.
//!
//! # The server key
//!
//! The code carries the key itself, 256 bits, as a join link does. A client
//! refuses a server that presents another key inside the TLS handshake,
//! before it has sent anything. Carrying a shortened hash instead would
//! make the code shorter and the check a search problem: whoever can try
//! 2^n keys finds one that fits n bits of hash. With the whole key there is
//! nothing to search for short of the private key itself.

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use zeroize::{Zeroize, Zeroizing};

use super::{
    Host, HostKind, JOIN_CODE_ALPHABET, JOIN_CODE_LEN, JoinCode, JoinLink, LINK_SCHEME, LinkError,
    MAX_NAME_LEN, symbol_value,
};
use crate::keys::{KeyError, PUBLIC_KEY_LEN, PublicKey};

/// The version of the code format this crate writes and reads: the value of
/// the first symbol.
pub const CODE_VERSION: u8 = 1;

/// Symbols in one written group.
pub const CODE_GROUP_LEN: usize = 5;

/// Check symbols at the end of a code.
pub const CODE_CHECK_SYMBOLS: usize = 6;

/// The characters a DNS name in a code is made of, in value order.
pub const NAME_ALPHABET: &[u8; 38] = b"abcdefghijklmnopqrstuvwxyz0123456789-.";

/// Bits of the fields.
const VERSION_BITS: u32 = 5;
const KIND_BITS: u32 = 2;
const FLAG_BITS: u32 = 1;
const NAME_LEN_BITS: u32 = 8;
const NAME_CHAR_BITS: u32 = 6;
const PORT_BITS: u32 = 16;
const SYMBOL_BITS: u32 = 5;

/// The kinds of host.
const KIND_V4: u64 = 0;
const KIND_V6: u64 = 1;
const KIND_NAME: u64 = 2;

/// Symbols of the longest code: a name of 253 characters and a secret.
pub const MAX_CODE_SYMBOLS: usize = {
    let bits = 5 + 2 + 1 + 8 + 6 * MAX_NAME_LEN + 16 + 5 * JOIN_CODE_LEN + 8 * PUBLIC_KEY_LEN;
    bits.div_ceil(5) + CODE_CHECK_SYMBOLS
};

/// Symbols of the shortest code: a name of one character and no secret.
pub const MIN_CODE_SYMBOLS: usize = {
    let bits = 5 + 2 + 1 + 8 + 6 + 16 + 8 * PUBLIC_KEY_LEN;
    bits.div_ceil(5) + CODE_CHECK_SYMBOLS
};

/// Longest text that is read as a code, in bytes: the longest code with its
/// hyphens, and room for the white space of a pasted message.
pub const MAX_CODE_TEXT_LEN: usize = 1024;

/// What the check symbols of a valid code add up to. Bech32 uses 1; a
/// constant of its own keeps the two apart.
const CHECK_CONSTANT: u32 = 0x104A_4331;

/// The generator of the Bech32 checksum (BIP-173).
const CHECK_GENERATOR: [u32; 5] = [
    0x3b6a_57b2,
    0x2650_8e6d,
    0x1ea1_19fa,
    0x3d42_33dd,
    0x2a14_62b3,
];

/// Why a text was not accepted as a join code.
///
/// No variant carries any part of the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    /// Longer than [`MAX_CODE_TEXT_LEN`], or more symbols than a code has.
    #[error("the join code is too long")]
    TooLong,
    /// Fewer symbols than the shortest code has.
    #[error("the join code is not complete")]
    TooShort,
    /// A character that is neither a symbol of the alphabet, a hyphen nor
    /// white space.
    #[error("character {position} of the join code is not allowed")]
    Character {
        /// Position among the characters that are not hyphens or white
        /// space, counted from 1.
        position: usize,
    },
    /// The first symbol is not the version this crate reads: the start was
    /// mistyped, or the code is of a later format.
    #[error(
        "the join code does not start with 1: it was mistyped, or made by a newer version of Parties"
    )]
    Version,
    /// The check symbols do not fit the rest: a typing mistake.
    #[error("the join code has a typing mistake")]
    Check,
    /// The check fits and the content does not make sense: a kind of host
    /// that is not used, padding that is not zero, a length that does not
    /// fit what the code says it holds, a character of a name that is not
    /// one.
    #[error("the join code is damaged")]
    Format,
    /// The host is not valid, or is an address that is not the address of
    /// one host.
    #[error("the join code's address is not valid")]
    Host,
    /// The port is 0.
    #[error("the join code's port is not valid")]
    Port,
    /// The server key is not valid.
    #[error("join code: {0}")]
    Key(#[from] KeyError),
}

/// Why a text was accepted neither as a join code nor as a join link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// It does not start with `parties:` and is not a join code.
    #[error(transparent)]
    Code(#[from] CodeError),
    /// It starts with `parties:` and is not a join link.
    #[error(transparent)]
    Link(#[from] LinkError),
}

/// The checksum state after `symbols`, continued from `state`.
fn polymod(mut state: u32, symbols: &[u8]) -> u32 {
    for &symbol in symbols {
        let top = state >> 25;
        state = ((state & 0x01ff_ffff) << 5) ^ u32::from(symbol & 0x1F);
        for (bit, generator) in CHECK_GENERATOR.iter().enumerate() {
            if (top >> bit) & 1 == 1 {
                state ^= generator;
            }
        }
    }
    state
}

/// The six check symbols of `payload`.
fn check_symbols(payload: &[u8]) -> [u8; CODE_CHECK_SYMBOLS] {
    let state = polymod(polymod(1, payload), &[0; CODE_CHECK_SYMBOLS]) ^ CHECK_CONSTANT;
    let mut check = [0; CODE_CHECK_SYMBOLS];
    for (place, symbol) in check.iter_mut().enumerate() {
        let shift = SYMBOL_BITS * (CODE_CHECK_SYMBOLS - 1 - place) as u32;
        *symbol = ((state >> shift) & 0x1F) as u8;
    }
    check
}

/// Whether the last six of `symbols` are the check symbols of the rest.
fn check_fits(symbols: &[u8]) -> bool {
    polymod(1, symbols) == CHECK_CONSTANT
}

/// Writes fields of bits as symbols of five bits. The symbols of a code
/// with a secret are secret, so they are wiped when dropped, and the room
/// for all of them is taken up front: nothing is copied by growing.
struct Writer {
    symbols: Zeroizing<Vec<u8>>,
    /// The bits of the symbol that is being filled, and how many.
    partial: u8,
    filled: u32,
}

impl Writer {
    fn new() -> Self {
        Self {
            symbols: Zeroizing::new(Vec::with_capacity(MAX_CODE_SYMBOLS)),
            partial: 0,
            filled: 0,
        }
    }

    /// Appends the low `bits` bits of `value`, most significant first.
    fn put(&mut self, value: u64, bits: u32) {
        for bit in (0..bits).rev() {
            self.partial = (self.partial << 1) | u8::from((value >> bit) & 1 == 1);
            self.filled += 1;
            if self.filled == SYMBOL_BITS {
                self.symbols.push(self.partial);
                self.partial = 0;
                self.filled = 0;
            }
        }
    }

    fn put_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.put(u64::from(byte), 8);
        }
    }

    /// Fills the last symbol up with zero bits and appends the check.
    fn finish(mut self) -> Zeroizing<Vec<u8>> {
        if self.filled > 0 {
            self.put(0, SYMBOL_BITS - self.filled);
        }
        let check = check_symbols(&self.symbols);
        self.symbols.extend_from_slice(&check);
        self.partial.zeroize();
        self.symbols
    }
}

/// Reads fields of bits out of symbols of five bits.
struct Reader<'a> {
    symbols: &'a [u8],
    /// The next bit, counted from the first bit of the first symbol.
    at: usize,
}

impl Reader<'_> {
    /// The next `bits` bits, most significant first; `None` when the
    /// symbols end before that.
    fn take(&mut self, bits: u32) -> Option<u64> {
        let mut value = 0;
        for _ in 0..bits {
            let symbol = *self.symbols.get(self.at / SYMBOL_BITS as usize)?;
            let shift = SYMBOL_BITS as usize - 1 - self.at % SYMBOL_BITS as usize;
            value = (value << 1) | u64::from((symbol >> shift) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn take_bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        for byte in &mut bytes {
            *byte = u8::try_from(self.take(8)?).ok()?;
        }
        Some(bytes)
    }

    /// Whether what is left is the padding of the last symbol: fewer than
    /// five bits, all zero.
    fn ends_with_padding(mut self) -> bool {
        let left = self.symbols.len() * SYMBOL_BITS as usize - self.at;
        left < SYMBOL_BITS as usize && self.take(left as u32) == Some(0)
    }
}

/// The symbols a text holds: its characters without hyphens and white
/// space, each as its value. Wiped when dropped: they may hold a secret.
fn symbols_of(text: &str) -> Result<Zeroizing<Vec<u8>>, CodeError> {
    if text.len() > MAX_CODE_TEXT_LEN {
        return Err(CodeError::TooLong);
    }
    let mut symbols = Zeroizing::new(Vec::with_capacity(MAX_CODE_SYMBOLS));
    for character in text.chars() {
        if character == '-' || character.is_whitespace() {
            continue;
        }
        let position = symbols.len() + 1;
        let value = u8::try_from(character)
            .ok()
            .and_then(symbol_value)
            .ok_or(CodeError::Character { position })?;
        if symbols.len() == MAX_CODE_SYMBOLS {
            return Err(CodeError::TooLong);
        }
        symbols.push(value);
    }
    Ok(symbols)
}

/// Whether a text is meant as a join link: it starts with the scheme and a
/// colon, in any case.
fn starts_as_link(text: &str) -> bool {
    text.split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(LINK_SCHEME))
}

impl JoinLink {
    /// The symbols of the code, check included.
    fn code_symbols(&self) -> Zeroizing<Vec<u8>> {
        let mut writer = Writer::new();
        writer.put(u64::from(CODE_VERSION), VERSION_BITS);
        let secret = u64::from(self.join_code.is_some());
        match &self.host.0 {
            HostKind::Ip(IpAddr::V4(address)) => {
                writer.put(KIND_V4, KIND_BITS);
                writer.put(secret, FLAG_BITS);
                writer.put_bytes(&address.octets());
            }
            HostKind::Ip(IpAddr::V6(address)) => {
                writer.put(KIND_V6, KIND_BITS);
                writer.put(secret, FLAG_BITS);
                writer.put_bytes(&address.octets());
            }
            HostKind::Name(name) => {
                writer.put(KIND_NAME, KIND_BITS);
                writer.put(secret, FLAG_BITS);
                // A name is at most 253 characters of the name alphabet:
                // `Host` holds no other.
                writer.put(name.len() as u64, NAME_LEN_BITS);
                for character in name.bytes() {
                    let value = NAME_ALPHABET
                        .iter()
                        .position(|&known| known == character)
                        .unwrap_or(0);
                    writer.put(value as u64, NAME_CHAR_BITS);
                }
            }
        }
        writer.put(u64::from(self.port), PORT_BITS);
        if let Some(code) = &self.join_code {
            for &symbol in &code.symbols {
                writer.put(u64::from(symbol), SYMBOL_BITS);
            }
        }
        writer.put_bytes(self.server_key.as_bytes());
        writer.finish()
    }

    /// Writes the symbols as text, with or without hyphens between groups.
    fn write_code(&self, grouped: bool) -> Zeroizing<String> {
        let symbols = self.code_symbols();
        // Sized up front, so that no partial copy is left behind by a
        // reallocation.
        let mut text = Zeroizing::new(String::with_capacity(
            symbols.len() + symbols.len() / CODE_GROUP_LEN,
        ));
        for (place, &symbol) in symbols.iter().enumerate() {
            if grouped && place > 0 && place % CODE_GROUP_LEN == 0 {
                text.push('-');
            }
            text.push(char::from(JOIN_CODE_ALPHABET[usize::from(symbol & 0x1F)]));
        }
        text
    }

    /// The join code as people see it: uppercase, in groups of five. With a
    /// secret this is a credential; the copy is wiped when dropped.
    ///
    /// ```
    /// use parties_identity::{Host, JoinCode, JoinLink, SigningKey};
    ///
    /// let server = SigningKey::from_seed(&[7; 32]).public_key();
    /// let secret: JoinCode = "7KQ2M-9X01T".parse()?;
    /// let link = JoinLink::new(Host::parse("192.0.2.7")?, 7800, Some(secret), server)?;
    ///
    /// let code = link.to_code();
    /// assert_eq!(code.len(), 94);
    /// assert!(code.starts_with("1"));
    /// assert_eq!(JoinLink::parse_code(&code)?, link);
    /// // The link is another spelling of the same thing.
    /// assert_eq!(JoinLink::read(&link.to_uri())?, JoinLink::read(&code)?);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn to_code(&self) -> Zeroizing<String> {
        self.write_code(true)
    }

    /// The join code without hyphens: the form a server sends. The copy is
    /// wiped when dropped.
    #[must_use]
    pub fn to_code_compact(&self) -> Zeroizing<String> {
        self.write_code(false)
    }

    /// Reads a join code as a person types or pastes it. The format is in
    /// the module documentation of [`crate::join::code`].
    ///
    /// # Errors
    ///
    /// A [`CodeError`]. A typing mistake is [`CodeError::Check`], or
    /// [`CodeError::Version`] when it is in the first symbol.
    pub fn parse_code(text: &str) -> Result<Self, CodeError> {
        let symbols = symbols_of(text)?;
        if symbols.len() < MIN_CODE_SYMBOLS {
            return Err(CodeError::TooShort);
        }
        // Before the check: a later format may check itself another way.
        if symbols[0] != CODE_VERSION {
            return Err(CodeError::Version);
        }
        if !check_fits(&symbols) {
            return Err(CodeError::Check);
        }
        let payload = &symbols[..symbols.len() - CODE_CHECK_SYMBOLS];
        let mut reader = Reader {
            symbols: payload,
            at: VERSION_BITS as usize,
        };

        let kind = reader.take(KIND_BITS).ok_or(CodeError::Format)?;
        let has_secret = reader.take(FLAG_BITS).ok_or(CodeError::Format)? == 1;
        let host = match kind {
            KIND_V4 => {
                let octets: [u8; 4] = reader.take_bytes().ok_or(CodeError::Format)?;
                Host::from_ip(IpAddr::V4(Ipv4Addr::from(octets))).map_err(|_| CodeError::Host)?
            }
            KIND_V6 => {
                let octets: [u8; 16] = reader.take_bytes().ok_or(CodeError::Format)?;
                Host::from_ip(IpAddr::V6(Ipv6Addr::from(octets))).map_err(|_| CodeError::Host)?
            }
            KIND_NAME => {
                let len = reader
                    .take(NAME_LEN_BITS)
                    .and_then(|len| usize::try_from(len).ok())
                    .ok_or(CodeError::Format)?;
                if len == 0 || len > MAX_NAME_LEN {
                    return Err(CodeError::Host);
                }
                let mut name = String::with_capacity(len);
                for _ in 0..len {
                    let value = reader.take(NAME_CHAR_BITS).ok_or(CodeError::Format)?;
                    let character = usize::try_from(value)
                        .ok()
                        .and_then(|value| NAME_ALPHABET.get(value))
                        .ok_or(CodeError::Format)?;
                    name.push(char::from(*character));
                }
                let host = Host::parse(&name).map_err(|_| CodeError::Host)?;
                // A name that reads as an address has the code of that
                // address: one host, one code.
                if host.name().is_none() {
                    return Err(CodeError::Format);
                }
                host
            }
            _ => return Err(CodeError::Format),
        };
        let port = reader
            .take(PORT_BITS)
            .and_then(|port| u16::try_from(port).ok())
            .ok_or(CodeError::Format)?;
        if port == 0 {
            return Err(CodeError::Port);
        }
        let join_code = if has_secret {
            let mut code = JoinCode {
                symbols: [0; JOIN_CODE_LEN],
            };
            for symbol in &mut code.symbols {
                *symbol = reader
                    .take(SYMBOL_BITS)
                    .and_then(|symbol| u8::try_from(symbol).ok())
                    .ok_or(CodeError::Format)?;
            }
            Some(code)
        } else {
            None
        };
        let key: [u8; PUBLIC_KEY_LEN] = reader.take_bytes().ok_or(CodeError::Format)?;
        let server_key = PublicKey::from_bytes(&key)?;
        if !reader.ends_with_padding() {
            return Err(CodeError::Format);
        }
        Ok(Self {
            host,
            port,
            join_code,
            server_key,
        })
    }

    /// Reads what a person was handed, in either spelling: a join code, or
    /// a `parties://` link. Leading and trailing white space is ignored. A
    /// text that starts with `parties:` is read as a link and as nothing
    /// else, so that its error says what is wrong with the link.
    ///
    /// # Errors
    ///
    /// A [`ReadError`] with the error of the spelling the text starts as.
    pub fn read(text: &str) -> Result<Self, ReadError> {
        let text = text.trim();
        if starts_as_link(text) {
            Ok(Self::parse(text)?)
        } else {
            Ok(Self::parse_code(text)?)
        }
    }
}

impl JoinLink {
    /// The number of symbols of [`JoinLink::to_code_compact`].
    #[must_use]
    pub fn code_len(&self) -> usize {
        let host = match &self.host.0 {
            HostKind::Ip(IpAddr::V4(_)) => 32,
            HostKind::Ip(IpAddr::V6(_)) => 128,
            HostKind::Name(name) => 8 + 6 * name.len(),
        };
        let secret = if self.join_code.is_some() {
            5 * JOIN_CODE_LEN
        } else {
            0
        };
        let bits = 5 + 2 + 1 + host + 16 + secret + 8 * PUBLIC_KEY_LEN;
        bits.div_ceil(5) + CODE_CHECK_SYMBOLS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checksum without its starting value: what a change of symbols
    /// adds to the state, whatever the code is. A change is noticed exactly
    /// when this is not zero.
    fn effect(change: &[u8]) -> u32 {
        polymod(0, change)
    }

    #[test]
    fn the_bounds_are_what_the_documentation_says() {
        assert_eq!(MIN_CODE_SYMBOLS, 65);
        assert_eq!(MAX_CODE_SYMBOLS, 378);
        // The longest code as written, with its hyphens, is read.
        const { assert!(MAX_CODE_SYMBOLS + MAX_CODE_SYMBOLS / CODE_GROUP_LEN < MAX_CODE_TEXT_LEN) };
        // Every character of a name has a value that fits six bits.
        const { assert!(NAME_ALPHABET.len() <= 1 << NAME_CHAR_BITS) };
    }

    #[test]
    fn check_symbols_fit_what_they_were_made_for() {
        for payload in [&[1_u8, 0, 31, 7][..], &[1; 80], &[]] {
            let mut symbols = payload.to_vec();
            symbols.extend_from_slice(&check_symbols(payload));
            assert!(check_fits(&symbols));
        }
    }

    /// The proof behind "every single wrong symbol is refused": the check
    /// is linear, so whether a change is noticed depends on the change and
    /// on how far from the end it is, and on nothing else. Every change of
    /// one symbol at every place of the longest code is tried.
    #[test]
    fn every_change_of_one_symbol_is_noticed_at_every_length() {
        for place in 0..MAX_CODE_SYMBOLS {
            let mut change = vec![0_u8; MAX_CODE_SYMBOLS];
            for difference in 1..32 {
                change[place] = difference;
                assert_ne!(effect(&change), 0, "place {place}, difference {difference}");
            }
        }
    }

    /// Two neighbours that change places change both symbols by the same
    /// difference. Every such change at every place is tried.
    #[test]
    fn every_swap_of_two_neighbours_is_noticed_at_every_length() {
        for place in 0..MAX_CODE_SYMBOLS - 1 {
            let mut change = vec![0_u8; MAX_CODE_SYMBOLS];
            for difference in 1..32 {
                change[place] = difference;
                change[place + 1] = difference;
                assert_ne!(effect(&change), 0, "place {place}, difference {difference}");
            }
        }
    }

    /// More than the format promises, and worth knowing that it holds: any
    /// two wrong symbols close to each other are noticed too.
    #[test]
    fn two_wrong_symbols_within_a_group_are_noticed() {
        for place in (0..MAX_CODE_SYMBOLS - CODE_GROUP_LEN).step_by(29) {
            for gap in 1..CODE_GROUP_LEN {
                let mut change = vec![0_u8; MAX_CODE_SYMBOLS];
                for first in 1..32 {
                    for second in 1..32 {
                        change[place] = first;
                        change[place + gap] = second;
                        assert_ne!(effect(&change), 0, "place {place}, gap {gap}");
                    }
                }
            }
        }
    }

    #[test]
    fn bits_are_written_and_read_most_significant_first() {
        let mut writer = Writer::new();
        writer.put(0b1_0110, 5);
        writer.put(0b11, 2);
        writer.put(0xABCD, 16);
        let symbols = writer.finish();
        // 23 bits: five symbols, the last with two bits of padding.
        assert_eq!(symbols.len(), 5 + CODE_CHECK_SYMBOLS);
        assert_eq!(symbols[0], 0b1_0110);
        let mut reader = Reader {
            symbols: &symbols[..5],
            at: 0,
        };
        assert_eq!(reader.take(5), Some(0b1_0110));
        assert_eq!(reader.take(2), Some(0b11));
        assert_eq!(reader.take(16), Some(0xABCD));
        assert!(reader.ends_with_padding());
        let mut short = Reader {
            symbols: &symbols[..1],
            at: 0,
        };
        assert_eq!(short.take(6), None);
    }
}
