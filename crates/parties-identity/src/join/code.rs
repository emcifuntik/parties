//! The text form of a join code: everything a new person needs to reach a
//! party and to join it, in one code
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 5.5).
//!
//! # What a code holds
//!
//! A code is a string of bytes, written in base64url. The bytes are the
//! bits below, most significant first; the last byte of the fields is
//! filled up with zero bits, and three check bytes follow.
//!
//! | Bits | Field | |
//! |---|---|---|
//! | 5 | Version | [`CODE_VERSION`], 2: the first five bits of every code |
//! | 2 | Kind of host | 0 an IPv4 address, 1 an IPv6 address, 2 a DNS name; 3 is not used |
//! | 1 | Has a secret | 0 for a code that only says where a party is and which key it has |
//! | 32, 128, or 8 + 6 per character | Host | The address in network order; or the length of the name (1 to 253) and its characters, each as its place in [`NAME_ALPHABET`] |
//! | 16 | Port | 1 to 65535 |
//! | 50 | Secret | Only with the flag: the ten symbols of a [`JoinCode`], five bits each |
//! | 128 | Key hash | The [`KeyHash`] of the server's identity key |
//! | 0 to 7 | Padding | Zero |
//! | 24 | Check | Three bytes, most significant first, see below |
//!
//! | Host | With a secret | Without |
//! |---|---|---|
//! | IPv4 address | 33 bytes, 44 characters | 26 bytes, 35 characters |
//! | IPv6 address | 45 bytes, 60 characters | 38 bytes, 51 characters |
//! | A name of 1 character | 30 bytes, 40 characters | 24 bytes, 32 characters |
//! | A name of 15 characters | 41 bytes, 55 characters | 35 bytes, 47 characters |
//! | A name of 63 characters | 77 bytes, 103 characters | 71 bytes, 95 characters |
//! | A name of 253 characters | 219 bytes, 292 characters | 213 bytes, 284 characters |
//!
//! A name of `n` characters with a secret takes `ceil((210 + 6n) / 8) + 3`
//! bytes, and `b` bytes are written in `ceil(4b / 3)` characters. The
//! shortest code has [`MIN_CODE_LEN`] characters and the longest
//! [`MAX_CODE_LEN`].
//!
//! # How it is written and read
//!
//! The characters are those of base64url (RFC 4648 section 5,
//! [`CODE_ALPHABET`]): `A-Z a-z 0-9 - _`, six bits each. A code is written
//! in one piece, without padding and without groups. The first character
//! is `E` for an address and `F` for a name: the version and the first bit
//! of the kind of host.
//!
//! Reading ignores white space anywhere, line breaks included: a program
//! that wraps a long word does not break a code. At the end, one or two
//! `=` are ignored: the padding some base64 tools add. Nothing else is
//! forgiven: upper and lower case are different characters, and no
//! character is read as another. A code has exactly one text for what it
//! holds: unused bits that are not zero, a name that is an address, a kind
//! that is not used and bytes after the end are refused.
//!
//! # The check
//!
//! The three check bytes are the CRC-24 of OpenPGP's ASCII armor (RFC 4880
//! section 6.1: polynomial `0x864CFB`, start value `0xB704CE`) over all
//! bytes before them, the version included.
//!
//! What it guarantees: every change that stays within 24 neighbouring bits
//! of the bytes is noticed. That covers one character replaced by another
//! (6 bits), two neighbouring characters that changed places (12 bits), and
//! any change within four neighbouring characters; the tests go through
//! every place of the longest code. A code that lost or gained characters
//! after its third is refused as well, for certain: the first two bytes say
//! how long the code is.
//!
//! What is only probable: of all other mistakes (wrong characters far
//! apart, a character lost among the first three) about one in 2^24, 17
//! million, passes the check. Such a code names another address, another
//! secret or another key hash than the one that was handed out, and joins
//! nothing: the check is there so that a typing mistake is told before
//! anything is sent, not to keep anybody out.
//!
//! # The server key
//!
//! The code carries the 128-bit [`KeyHash`] of the key, not the key: a
//! client accepts, inside the TLS handshake and before it has sent
//! anything, exactly a server whose key has that hash, and then pins the
//! whole key. What the 128 bits are worth is said at [`KeyHash`].
//!
//! # Earlier forms
//!
//! Two earlier forms are not read, and are told apart from a typing
//! mistake. Ten symbols of Crockford's Base32 were the whole code once and
//! are its secret now ([`JoinCode`]); they are shorter than any code and
//! come back as [`CodeError::TooShort`], for the caller to recognise with
//! [`JoinCode::parse`]. The form of version 1, in Base32 with the whole
//! key, written `1XXXX-XXXXX-...`, is [`CodeError::EarlierForm`].

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use zeroize::{Zeroize, Zeroizing};

use super::key_hash::KEY_HASH_LEN;
use super::{
    Host, HostKind, JOIN_CODE_LEN, JoinCode, JoinLink, KeyHash, LINK_SCHEME, LinkError,
    MAX_NAME_LEN, symbol_value,
};

/// The version of the code format this crate writes and reads: the value of
/// the first five bits.
pub const CODE_VERSION: u8 = 2;

/// The characters of a code, in value order: base64url.
pub const CODE_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Check bytes at the end of a code.
pub const CODE_CHECK_LEN: usize = 3;

/// The characters a DNS name in a code is made of, in value order.
pub const NAME_ALPHABET: &[u8; 38] = b"abcdefghijklmnopqrstuvwxyz0123456789-.";

/// Bits of the fields.
const VERSION_BITS: u32 = 5;
const KIND_BITS: u32 = 2;
const FLAG_BITS: u32 = 1;
const NAME_LEN_BITS: u32 = 8;
const NAME_CHAR_BITS: u32 = 6;
const PORT_BITS: u32 = 16;
const SECRET_SYMBOL_BITS: u32 = 5;

/// Bits of one character.
const CHARACTER_BITS: usize = 6;

/// The kinds of host.
const KIND_V4: u64 = 0;
const KIND_V6: u64 = 1;
const KIND_NAME: u64 = 2;

/// Bits of the host of each kind.
const V4_BITS: usize = 32;
const V6_BITS: usize = 128;

/// Bits of a name of `len` characters: its length and its characters.
const fn name_bits(len: usize) -> usize {
    NAME_LEN_BITS as usize + NAME_CHAR_BITS as usize * len
}

/// Bytes of a code whose host takes `host_bits`: the fields, filled up to
/// a whole byte, and the check.
const fn code_bytes(host_bits: usize, secret: bool) -> usize {
    let secret_bits = if secret {
        SECRET_SYMBOL_BITS as usize * JOIN_CODE_LEN
    } else {
        0
    };
    let bits = (VERSION_BITS + KIND_BITS + FLAG_BITS + PORT_BITS) as usize
        + host_bits
        + secret_bits
        + 8 * KEY_HASH_LEN;
    bits.div_ceil(8) + CODE_CHECK_LEN
}

/// Characters that `bytes` bytes are written in.
const fn characters_of(bytes: usize) -> usize {
    (bytes * 8).div_ceil(CHARACTER_BITS)
}

/// Bytes of the longest code: a name of 253 characters and a secret.
pub const MAX_CODE_BYTES: usize = code_bytes(name_bits(MAX_NAME_LEN), true);

/// Characters of the longest code.
pub const MAX_CODE_LEN: usize = characters_of(MAX_CODE_BYTES);

/// Characters of the shortest code: a name of one character and no secret.
pub const MIN_CODE_LEN: usize = characters_of(code_bytes(name_bits(1), false));

/// Longest text that is read as a code, in bytes: the longest code, and
/// room for the white space of a pasted message.
pub const MAX_CODE_TEXT_LEN: usize = 1024;

/// How many `=` are ignored at the end of a code: the most a base64 tool
/// adds.
const MAX_PADDING: usize = 2;

/// The generator of the check, with its highest bit: CRC-24 of OpenPGP.
const CHECK_GENERATOR: u32 = 0x186_4CFB;

/// What the check starts from.
const CHECK_START: u32 = 0xB7_04CE;

/// The symbols a code of version 1 had at least and at most: the form in
/// Crockford's Base32 that carried the whole key.
const EARLIER_MIN_SYMBOLS: usize = 65;
const EARLIER_MAX_SYMBOLS: usize = 378;

/// Why a text was not accepted as a join code.
///
/// No variant carries any part of the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    /// Longer than [`MAX_CODE_TEXT_LEN`], more characters than a code has,
    /// or more than this code says it has.
    #[error("the join code is too long")]
    TooLong,
    /// Fewer characters than the shortest code has, or fewer than this
    /// code says it has: it is not all there.
    #[error("the join code is not complete")]
    TooShort,
    /// A character that is neither one of the alphabet nor white space, or
    /// an `=` that is not at the end.
    #[error("character {position} of the join code is not allowed")]
    Character {
        /// Position among the characters that are not white space, counted
        /// from 1.
        position: usize,
    },
    /// The first five bits are not the version this crate reads: the start
    /// was mistyped, or the code is of a later format.
    #[error(
        "the join code does not start as one: it was mistyped, or made by a newer version of Parties"
    )]
    Version,
    /// A code of version 1: Base32, written `1XXXX-XXXXX-...`, with the
    /// whole key. That form is no longer read.
    #[error("this is a join code of an earlier form, which is no longer read")]
    EarlierForm,
    /// The check bytes do not fit the rest: a typing mistake.
    #[error("the join code has a typing mistake")]
    Check,
    /// The check fits and the content does not make sense: a kind of host
    /// that is not used, padding that is not zero, a character of a name
    /// that is not one.
    #[error("the join code is damaged")]
    Format,
    /// The host is not valid, or is an address that is not the address of
    /// one host.
    #[error("the join code's address is not valid")]
    Host,
    /// The port is 0.
    #[error("the join code's port is not valid")]
    Port,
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

/// The check state after `bytes`, continued from `state`.
fn check_state(mut state: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        state ^= u32::from(byte) << 16;
        for _ in 0..8 {
            state <<= 1;
            if state & 0x100_0000 != 0 {
                state ^= CHECK_GENERATOR;
            }
        }
    }
    state & 0xFF_FFFF
}

/// The three check bytes of `fields`.
fn check_bytes(fields: &[u8]) -> [u8; CODE_CHECK_LEN] {
    let [_, high, middle, low] = check_state(CHECK_START, fields).to_be_bytes();
    [high, middle, low]
}

/// Writes fields of bits as bytes. The bytes of a code with a secret are
/// secret, so they are wiped when dropped, and the room for all of them is
/// taken up front: nothing is copied by growing.
struct Writer {
    bytes: Zeroizing<Vec<u8>>,
    /// The bits of the byte that is being filled, and how many.
    partial: u8,
    filled: u32,
}

impl Writer {
    fn new() -> Self {
        Self {
            bytes: Zeroizing::new(Vec::with_capacity(MAX_CODE_BYTES)),
            partial: 0,
            filled: 0,
        }
    }

    /// Appends the low `bits` bits of `value`, most significant first.
    fn put(&mut self, value: u64, bits: u32) {
        for bit in (0..bits).rev() {
            self.partial = (self.partial << 1) | u8::from((value >> bit) & 1 == 1);
            self.filled += 1;
            if self.filled == 8 {
                self.bytes.push(self.partial);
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

    /// Fills the last byte up with zero bits and appends the check.
    fn finish(mut self) -> Zeroizing<Vec<u8>> {
        if self.filled > 0 {
            self.put(0, 8 - self.filled);
        }
        let check = check_bytes(&self.bytes);
        self.bytes.extend_from_slice(&check);
        self.partial.zeroize();
        self.bytes
    }
}

/// Reads fields of bits out of bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    /// The next bit, counted from the first bit of the first byte.
    at: usize,
}

impl Reader<'_> {
    /// The next `bits` bits, most significant first; `None` when the bytes
    /// end before that.
    fn take(&mut self, bits: u32) -> Option<u64> {
        let mut value = 0;
        for _ in 0..bits {
            let byte = *self.bytes.get(self.at / 8)?;
            let shift = 7 - self.at % 8;
            value = (value << 1) | u64::from((byte >> shift) & 1);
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

    /// Whether what is left is the padding of the last byte: fewer than
    /// eight bits, all zero.
    fn ends_with_padding(mut self) -> bool {
        let left = self.bytes.len() * 8 - self.at;
        left < 8 && self.take(left as u32) == Some(0)
    }
}

/// The value of one character of a code, or `None` if it is not in the
/// alphabet.
const fn character_value(character: u8) -> Option<u8> {
    match character {
        b'A'..=b'Z' => Some(character - b'A'),
        b'a'..=b'z' => Some(character - b'a' + 26),
        b'0'..=b'9' => Some(character - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// The characters a text holds, each as its six bits: the text without
/// white space and without `=` at its end. Wiped when dropped: they may
/// hold a secret.
fn characters_in(text: &str) -> Result<Zeroizing<Vec<u8>>, CodeError> {
    if text.len() > MAX_CODE_TEXT_LEN {
        return Err(CodeError::TooLong);
    }
    let mut values = Zeroizing::new(Vec::with_capacity(MAX_CODE_LEN));
    let mut padding = 0;
    for character in text.chars() {
        if character.is_whitespace() {
            continue;
        }
        let position = values.len() + padding + 1;
        if character == '=' {
            // Padding stands at the end, and there is never more of it
            // than two.
            if values.is_empty() || padding == MAX_PADDING {
                return Err(CodeError::Character { position });
            }
            padding += 1;
            continue;
        }
        let value = u8::try_from(character)
            .ok()
            .and_then(character_value)
            // A character after the padding is no character of the code.
            .filter(|_| padding == 0)
            .ok_or(CodeError::Character { position })?;
        if values.len() == MAX_CODE_LEN {
            return Err(CodeError::TooLong);
        }
        values.push(value);
    }
    Ok(values)
}

/// The bytes that characters of six bits spell. `None` when they spell no
/// whole bytes: bits are left over that are not zero, or a whole character
/// is.
fn bytes_of(characters: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_CODE_BYTES));
    let mut pending: u32 = 0;
    let mut bits = 0;
    for &character in characters {
        pending = (pending << CHARACTER_BITS) | u32::from(character & 0x3F);
        bits += CHARACTER_BITS;
        if bits >= 8 {
            bits -= 8;
            bytes.push((pending >> bits) as u8);
            pending &= (1 << bits) - 1;
        }
    }
    let whole = bits < CHARACTER_BITS && pending == 0;
    pending.zeroize();
    whole.then_some(bytes)
}

/// How many characters a code has whose first sixteen bits are `start`:
/// the kind of its host, whether it has a secret, and the length of a
/// name say so. `None` when they name no length: a kind that is not used,
/// or a name of no length a name can have.
fn length_named_by(start: u16) -> Option<usize> {
    let kind = u64::from((start >> 9) & 0b11);
    let secret = (start >> 8) & 1 == 1;
    let host_bits = match kind {
        KIND_V4 => V4_BITS,
        KIND_V6 => V6_BITS,
        KIND_NAME => {
            let len = usize::from(start & 0xFF);
            if len == 0 || len > MAX_NAME_LEN {
                return None;
            }
            name_bits(len)
        }
        _ => return None,
    };
    Some(characters_of(code_bytes(host_bits, secret)))
}

/// Whether a text is a join code of version 1: symbols of Crockford's
/// Base32 as that form read them, hyphens and white space and nothing
/// else, as many symbols as such a code had, and `1` as the first.
fn is_earlier_form(text: &str) -> bool {
    let mut symbols = 0;
    let mut first = None;
    for character in text.chars() {
        if character == '-' || character.is_whitespace() {
            continue;
        }
        let Some(value) = u8::try_from(character).ok().and_then(symbol_value) else {
            return false;
        };
        first.get_or_insert(value);
        symbols += 1;
    }
    first == Some(1) && (EARLIER_MIN_SYMBOLS..=EARLIER_MAX_SYMBOLS).contains(&symbols)
}

/// Whether a text is meant as a join link: it starts with the scheme and a
/// colon, in any case.
fn starts_as_link(text: &str) -> bool {
    text.split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(LINK_SCHEME))
}

impl JoinLink {
    /// The bits of the host in a code.
    fn host_bits(&self) -> usize {
        match &self.host.0 {
            HostKind::Ip(IpAddr::V4(_)) => V4_BITS,
            HostKind::Ip(IpAddr::V6(_)) => V6_BITS,
            HostKind::Name(name) => name_bits(name.len()),
        }
    }

    /// The bytes of the code, check included.
    fn code_bytes(&self) -> Zeroizing<Vec<u8>> {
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
                writer.put(u64::from(symbol), SECRET_SYMBOL_BITS);
            }
        }
        writer.put_bytes(self.key_hash.as_bytes());
        writer.finish()
    }

    /// The join code: base64url in one piece, as it is shown, sent and
    /// stored. With a secret this is a credential; the copy is wiped when
    /// dropped.
    ///
    /// ```
    /// use parties_identity::{Host, JoinCode, JoinLink, SigningKey};
    ///
    /// let server = SigningKey::from_seed(&[7; 32]).public_key();
    /// let secret: JoinCode = "7KQ2M-9X01T".parse()?;
    /// let link = JoinLink::new(Host::parse("192.0.2.7")?, 7800, Some(secret), server)?;
    ///
    /// let code = link.to_code();
    /// assert_eq!(code.len(), 44);
    /// assert_eq!(JoinLink::parse_code(&code)?, link);
    /// // A chat program broke the line, and a tool padded the end.
    /// let pasted = format!("{}\n{}==", &code[..30], &code[30..]);
    /// assert_eq!(JoinLink::parse_code(&pasted)?, link);
    /// // The link is another spelling of the same thing.
    /// assert_eq!(JoinLink::read(&link.to_uri())?, JoinLink::read(&code)?);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn to_code(&self) -> Zeroizing<String> {
        let bytes = self.code_bytes();
        // Sized up front, so that no partial copy is left behind by a
        // reallocation.
        let mut text = Zeroizing::new(String::with_capacity(characters_of(bytes.len())));
        let mut pending: u32 = 0;
        let mut bits = 0;
        for &byte in bytes.iter() {
            pending = (pending << 8) | u32::from(byte);
            bits += 8;
            while bits >= CHARACTER_BITS {
                bits -= CHARACTER_BITS;
                text.push(char::from(
                    CODE_ALPHABET[((pending >> bits) & 0x3F) as usize],
                ));
                pending &= (1 << bits) - 1;
            }
        }
        if bits > 0 {
            // The last character: what is left, filled up with zero bits.
            let last = (pending << (CHARACTER_BITS - bits)) & 0x3F;
            text.push(char::from(CODE_ALPHABET[last as usize]));
        }
        pending.zeroize();
        text
    }

    /// Reads a join code as a person pastes or types it. The format is in
    /// the module documentation of [`crate::join::code`].
    ///
    /// # Errors
    ///
    /// A [`CodeError`]. A typing mistake is [`CodeError::Check`], or
    /// [`CodeError::Version`] when it is in the first character. A code
    /// that was cut off is [`CodeError::TooShort`].
    pub fn parse_code(text: &str) -> Result<Self, CodeError> {
        let characters = characters_in(text)?;
        if characters.len() < MIN_CODE_LEN {
            return Err(CodeError::TooShort);
        }
        // Before the check: a later format may check itself another way.
        if characters[0] >> 1 != CODE_VERSION {
            return Err(if is_earlier_form(text) {
                CodeError::EarlierForm
            } else {
                CodeError::Version
            });
        }
        // The first sixteen bits say how long the code is: one that lost
        // its end is not called a typing mistake.
        let start = (u16::from(characters[0]) << 10)
            | (u16::from(characters[1]) << 4)
            | (u16::from(characters[2]) >> 2);
        if let Some(named) = length_named_by(start) {
            if characters.len() < named {
                return Err(CodeError::TooShort);
            }
            if characters.len() > named {
                return Err(CodeError::TooLong);
            }
        }
        // Bits left over that are not zero: only a wrong last character
        // makes them.
        let bytes = bytes_of(&characters).ok_or(CodeError::Check)?;
        let (fields, check) = bytes
            .split_last_chunk::<CODE_CHECK_LEN>()
            .ok_or(CodeError::TooShort)?;
        if check_bytes(fields) != *check {
            return Err(CodeError::Check);
        }
        let mut reader = Reader {
            bytes: fields,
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
                    .take(SECRET_SYMBOL_BITS)
                    .and_then(|symbol| u8::try_from(symbol).ok())
                    .ok_or(CodeError::Format)?;
            }
            Some(code)
        } else {
            None
        };
        let hash: [u8; KEY_HASH_LEN] = reader.take_bytes().ok_or(CodeError::Format)?;
        if !reader.ends_with_padding() {
            return Err(CodeError::Format);
        }
        Ok(Self {
            host,
            port,
            join_code,
            key_hash: KeyHash::from_bytes(hash),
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

    /// The number of characters of [`JoinLink::to_code`].
    #[must_use]
    pub fn code_len(&self) -> usize {
        characters_of(code_bytes(self.host_bits(), self.join_code.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check without its start value: what a change of bytes adds to
    /// the state, whatever the code is. The check is linear, so a change
    /// is noticed exactly when this is not zero, and it depends on the
    /// change and on how far from the end it is, and on nothing else.
    fn effect(change: &[u8]) -> u32 {
        // Zero bytes in front leave the state at zero: they are skipped,
        // which is all that keeps these tests short.
        let first = change.iter().position(|byte| *byte != 0);
        check_state(0, first.map_or(&[], |first| &change[first..]))
    }

    /// The bytes of the longest code, all zero but for `pattern`, whose
    /// lowest bit is `end` bits before the end.
    fn change(pattern: u32, end: usize) -> Vec<u8> {
        let mut bytes = vec![0_u8; MAX_CODE_BYTES];
        for bit in 0..32 {
            if (pattern >> bit) & 1 == 1 {
                let at = MAX_CODE_BYTES * 8 - 1 - end - bit;
                bytes[at / 8] |= 1 << (7 - at % 8);
            }
        }
        bytes
    }

    #[test]
    fn the_bounds_are_what_the_documentation_says() {
        assert_eq!(MIN_CODE_LEN, 32);
        assert_eq!(MAX_CODE_BYTES, 219);
        assert_eq!(MAX_CODE_LEN, 292);
        // The longest code is read, with a line break after every
        // character of it.
        const { assert!(2 * MAX_CODE_LEN < MAX_CODE_TEXT_LEN) };
        // Every character of a name has a value that fits six bits.
        const { assert!(NAME_ALPHABET.len() <= 1 << NAME_CHAR_BITS) };
        // The first three characters hold the sixteen bits that say how
        // long a code is.
        const { assert!(3 * CHARACTER_BITS >= 16) };
    }

    #[test]
    fn the_check_is_the_crc_24_of_openpgp() {
        // The check value of the catalogue of CRCs for CRC-24/OPENPGP.
        assert_eq!(check_state(CHECK_START, b"123456789"), 0x21_CF02);
        assert_eq!(check_bytes(b"123456789"), [0x21, 0xCF, 0x02]);
        // The state of nothing is the start value.
        assert_eq!(check_state(CHECK_START, b""), CHECK_START);
    }

    #[test]
    fn check_bytes_fit_what_they_were_made_for() {
        for fields in [&[0x10_u8, 0, 31, 7][..], &[1; 80], &[]] {
            let mut bytes = fields.to_vec();
            bytes.extend_from_slice(&check_bytes(fields));
            // Fields and check together leave nothing.
            assert_eq!(check_state(CHECK_START, &bytes), 0);
        }
    }

    /// The proof behind "every single wrong character is refused": a
    /// character is six neighbouring bits, and where they lie in the bytes
    /// depends on the length of the code. Every change of six bits at
    /// every bit of the longest code is tried: that is every character of
    /// every code.
    #[test]
    fn every_change_of_one_character_is_noticed_at_every_place() {
        for end in 0..=MAX_CODE_BYTES * 8 - CHARACTER_BITS {
            for difference in 1..64 {
                assert_ne!(
                    effect(&change(difference, end)),
                    0,
                    "{end} bits before the end, difference {difference}"
                );
            }
        }
    }

    /// Two neighbours that change places change both characters by the
    /// same difference. Every such change at every bit is tried.
    #[test]
    fn every_swap_of_two_neighbours_is_noticed_at_every_place() {
        for end in 0..=MAX_CODE_BYTES * 8 - 2 * CHARACTER_BITS {
            for difference in 1..64 {
                assert_ne!(
                    effect(&change((difference << CHARACTER_BITS) | difference, end)),
                    0,
                    "{end} bits before the end, difference {difference}"
                );
            }
        }
    }

    /// What the generator promises: any change within 24 neighbouring
    /// bits. All of them are too many to try at every place; all of them
    /// at some places, and some of them at every place, are tried.
    #[test]
    fn a_change_within_twenty_four_bits_is_noticed() {
        for end in [0, 1, 7, 8, 24, 100] {
            for pattern in 1..1_u32 << 16 {
                // The pattern with its ends set spans the whole window.
                assert_ne!(effect(&change(pattern, end)), 0, "{pattern:#x} at {end}");
                let wide = (1 << 23) | (pattern << 1) | 1;
                assert_ne!(effect(&change(wide, end)), 0, "{wide:#x} at {end}");
            }
        }
        for end in 0..=MAX_CODE_BYTES * 8 - 24 {
            for pattern in [0xFF_FFFF, 0x80_0001, 0xAA_AAAA, 0x86_4CFB, 0xB7_04CE] {
                assert_ne!(effect(&change(pattern, end)), 0, "{pattern:#x} at {end}");
            }
        }
        // One bit more, and there is a change that passes: the generator
        // itself. The promise ends where the documentation says it does.
        assert_eq!(effect(&change(CHECK_GENERATOR, 0)), 0);
    }

    #[test]
    fn bits_are_written_and_read_most_significant_first() {
        let mut writer = Writer::new();
        writer.put(0b1_0110, 5);
        writer.put(0b11, 2);
        writer.put(0xABCD, 16);
        let bytes = writer.finish();
        // 23 bits: three bytes, the last with one bit of padding.
        assert_eq!(bytes.len(), 3 + CODE_CHECK_LEN);
        assert_eq!(bytes[0], 0b1011_0111);
        let mut reader = Reader {
            bytes: &bytes[..3],
            at: 0,
        };
        assert_eq!(reader.take(5), Some(0b1_0110));
        assert_eq!(reader.take(2), Some(0b11));
        assert_eq!(reader.take(16), Some(0xABCD));
        assert!(reader.ends_with_padding());
        let mut short = Reader {
            bytes: &bytes[..1],
            at: 0,
        };
        assert_eq!(short.take(9), None);
    }

    #[test]
    fn characters_spell_bytes_only_when_nothing_is_left_over() {
        // "TWFu" is "Man"; "TWE" is "Ma" with two zero bits left over.
        let values = |text: &str| -> Vec<u8> {
            text.bytes()
                .map(|character| character_value(character).expect("a character"))
                .collect()
        };
        assert_eq!(bytes_of(&values("TWFu")).as_deref(), Some(&b"Man".to_vec()));
        assert_eq!(bytes_of(&values("TWE")).as_deref(), Some(&b"Ma".to_vec()));
        assert_eq!(bytes_of(&values("TQ")).as_deref(), Some(&b"M".to_vec()));
        // Bits left over that are not zero, and a whole character left
        // over.
        assert!(bytes_of(&values("TWF")).is_none());
        assert!(bytes_of(&values("TR")).is_none());
        assert!(bytes_of(&values("TWFuA")).is_none());
        // Every character has the value of its place in the alphabet.
        for (place, character) in CODE_ALPHABET.iter().enumerate() {
            assert_eq!(character_value(*character), u8::try_from(place).ok());
        }
        assert_eq!(character_value(b'='), None);
        assert_eq!(character_value(b'+'), None);
        assert_eq!(character_value(b'/'), None);
    }

    #[test]
    fn the_start_of_a_code_names_its_length() {
        let start = |kind: u16, secret: u16, len: u16| -> u16 {
            (u16::from(CODE_VERSION) << 11) | (kind << 9) | (secret << 8) | len
        };
        // The byte after the first is part of an address: it says nothing
        // about the length.
        for octet in [0, 1, 255] {
            assert_eq!(length_named_by(start(0, 1, octet)), Some(44));
            assert_eq!(length_named_by(start(0, 0, octet)), Some(35));
            assert_eq!(length_named_by(start(1, 1, octet)), Some(60));
            assert_eq!(length_named_by(start(1, 0, octet)), Some(51));
        }
        assert_eq!(length_named_by(start(2, 1, 1)), Some(40));
        assert_eq!(length_named_by(start(2, 0, 1)), Some(MIN_CODE_LEN));
        assert_eq!(length_named_by(start(2, 1, 15)), Some(55));
        assert_eq!(length_named_by(start(2, 1, 63)), Some(103));
        assert_eq!(length_named_by(start(2, 1, 253)), Some(MAX_CODE_LEN));
        // No length: a name of no length, and a kind that is not used.
        assert_eq!(length_named_by(start(2, 1, 0)), None);
        assert_eq!(length_named_by(start(2, 1, 254)), None);
        assert_eq!(length_named_by(start(3, 0, 7)), None);
    }
}
