//! Recovery phrases: the official BIP-39 vectors and the version 2
//! derivation.

mod common;

use common::{array, bytes, list, public_key, text, to_hex, vectors};
use parties_identity::phrase::{
    BIP39_ROUNDS, BIP39_SEED_LEN, PHRASE_V2_INFO, RECOVERY_ENTROPY_LEN,
};
use parties_identity::{PhraseError, PhraseV2, PhraseVersion};

const ABOUT: &str = "abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon about";

/// Twelve words without a valid BIP-39 checksum.
const ABANDON: &str = "abandon abandon abandon abandon abandon abandon \
                       abandon abandon abandon abandon abandon abandon";

// ---------------------------------------------------------------------------
// Constants that are part of the derivation
// ---------------------------------------------------------------------------

#[test]
fn derivation_constants_are_pinned() {
    assert_eq!(PHRASE_V2_INFO, b"parties/phrase/identity/v2");
    assert_eq!(BIP39_ROUNDS, 2048);
    assert_eq!(BIP39_SEED_LEN, 64);
    assert_eq!(RECOVERY_ENTROPY_LEN, 16);
    assert_eq!(PhraseVersion::V2.number(), 2);
    assert_eq!(PhraseVersion::from_number(2), Some(PhraseVersion::V2));
    for other in [0, 1, 3] {
        assert_eq!(PhraseVersion::from_number(other), None);
    }
}

// ---------------------------------------------------------------------------
// BIP-39: the official vectors (passphrase "TREZOR")
// ---------------------------------------------------------------------------

#[test]
fn official_bip39_vectors() {
    let file = vectors("bip39.json");
    let passphrase = text(&file, "passphrase");
    assert_eq!(passphrase, "TREZOR");
    let cases = list(&file, "cases");
    assert!(cases.len() >= 4);

    for case in cases {
        let entropy = bytes(case, "entropy");
        let phrase_text = text(case, "phrase");
        let seed: [u8; 64] = array(case, "seed");

        let phrase = PhraseV2::from_entropy(&entropy).expect("valid entropy length");
        assert_eq!(phrase.expose().as_str(), phrase_text);
        assert_eq!(phrase.entropy(), entropy);
        assert_eq!(phrase.word_count(), phrase_text.split(' ').count());
        assert_eq!(*phrase.bip39_seed(passphrase), seed, "{phrase_text}");

        let parsed = PhraseV2::parse(phrase_text).expect("valid phrase");
        assert_eq!(parsed.entropy(), entropy);
        assert_eq!(*parsed.bip39_seed(passphrase), seed);
    }
}

#[test]
fn bip39_covers_every_standard_length() {
    for (length, words) in [(16, 12), (20, 15), (24, 18), (28, 21), (32, 24)] {
        let entropy: Vec<u8> = (0..length).map(|byte| byte as u8 ^ 0xA5).collect();
        let phrase = PhraseV2::from_entropy(&entropy).expect("valid entropy length");
        assert_eq!(phrase.word_count(), words);
        let text = phrase.expose();
        assert_eq!(text.split(' ').count(), words);
        let parsed = PhraseV2::parse(&text).expect("the phrase it wrote");
        assert_eq!(parsed.entropy(), entropy);
    }
}

#[test]
fn entropy_of_other_lengths_is_refused() {
    for length in [0, 1, 15, 17, 18, 31, 33, 64] {
        let entropy = vec![0u8; length];
        assert_eq!(
            PhraseV2::from_entropy(&entropy).err(),
            Some(PhraseError::EntropyLength { found: length })
        );
    }
}

// ---------------------------------------------------------------------------
// Version 2: BIP-39 seed with the empty passphrase, then HKDF
// ---------------------------------------------------------------------------

#[test]
fn v2_derivation_matches_the_vectors() {
    let file = vectors("identity.json");
    for case in list(&file, "v2") {
        let phrase_text = text(case, "phrase");
        let phrase = PhraseV2::from_entropy(&bytes(case, "entropy")).expect("entropy");
        assert_eq!(phrase.expose().as_str(), phrase_text);

        let bip39_seed: [u8; 64] = array(case, "bip39_seed");
        assert_eq!(*phrase.bip39_seed(""), bip39_seed, "{phrase_text}");

        let key = phrase.signing_key();
        assert_eq!(to_hex(key.to_seed().as_slice()), text(case, "seed"));
        assert_eq!(key.public_key(), public_key(case, "public_key"));
        assert_eq!(key.fingerprint().to_string(), text(case, "fingerprint"));

        // The same through the text.
        let parsed = PhraseV2::parse(phrase_text).expect("phrase");
        assert_eq!(parsed.signing_key().public_key(), key.public_key());
        assert_eq!(parsed.expose().as_str(), phrase_text);
    }
}

#[test]
fn v2_reading_ignores_case_and_spacing() {
    let phrase = PhraseV2::parse(ABOUT).expect("phrase");
    for typed in [
        ABOUT.to_ascii_uppercase(),
        format!("  {ABOUT}  "),
        ABOUT.replace(' ', "\n"),
        ABOUT.replace(' ', " \t "),
        ABOUT.replace(' ', "\u{a0}"),
        ABOUT.replace("about", "About"),
    ] {
        let again = PhraseV2::parse(&typed).expect("same phrase, typed differently");
        assert_eq!(again.entropy(), phrase.entropy(), "{typed:?}");
        assert_eq!(again.expose().as_str(), ABOUT);
    }
}

#[test]
fn v2_reading_refuses_wrong_phrases() {
    let error = |text: &str| PhraseV2::parse(text).err();

    assert_eq!(error(ABANDON), Some(PhraseError::Checksum));
    // Two words swapped: every word is valid, the checksum is not.
    let swapped = "winner legal thank year wave sausage worth useful legal winner thank yellow";
    assert_eq!(error(swapped), Some(PhraseError::Checksum));

    assert_eq!(error(""), Some(PhraseError::WordCount { found: 0 }));
    assert_eq!(error("   "), Some(PhraseError::WordCount { found: 0 }));
    assert_eq!(error("abandon"), Some(PhraseError::WordCount { found: 1 }));
    let eleven = ABOUT.rsplit_once(' ').expect("words").0;
    assert_eq!(error(eleven), Some(PhraseError::WordCount { found: 11 }));
    let thirteen = format!("{ABOUT} abandon");
    assert_eq!(error(&thirteen), Some(PhraseError::WordCount { found: 13 }));
    let many = ["abandon"; 25].join(" ");
    assert_eq!(error(&many), Some(PhraseError::WordCount { found: 25 }));
    let very_many = ["abandon"; 1000].join(" ");
    assert_eq!(
        error(&very_many),
        Some(PhraseError::WordCount { found: 1000 })
    );

    let misspelt = ABOUT.replace("about", "abuot");
    assert_eq!(
        error(&misspelt),
        Some(PhraseError::UnknownWord { position: 12 })
    );
    let comma = ABOUT.replacen(' ', ", ", 1);
    assert_eq!(
        error(&comma),
        Some(PhraseError::UnknownWord { position: 1 })
    );
    assert_eq!(
        error("12345"),
        Some(PhraseError::UnknownWord { position: 1 })
    );
}

#[cfg(feature = "os-rng")]
#[test]
fn generated_phrases_have_twelve_words_and_differ() {
    let first = PhraseV2::generate();
    let second = PhraseV2::generate();
    assert_eq!(first.word_count(), 12);
    assert_eq!(first.entropy().len(), RECOVERY_ENTROPY_LEN);
    assert_ne!(first.entropy(), second.entropy());

    let text = first.expose();
    let parsed = PhraseV2::parse(&text).expect("a generated phrase has a valid checksum");
    assert_eq!(parsed.entropy(), first.entropy());
    assert_eq!(
        parsed.signing_key().public_key(),
        first.signing_key().public_key()
    );
}
