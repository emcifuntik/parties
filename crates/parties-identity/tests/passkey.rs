//! The identity key kept in a passkey: from the PRF output to the key.

mod common;

use common::{array, key, list, member, public_key, text, to_hex, vectors};
use parties_identity::passkey::{
    self, HMAC_SECRET_SALT_LEN, PASSKEY_INFO, PRF_INPUT, PRF_OUTPUT_LEN, PasskeyMismatch,
    PrfOutput, RELYING_PARTY_ID, RELYING_PARTY_NAME, USER_HANDLE_LEN, WEBAUTHN_PRF_LABEL,
};
use parties_identity::phrase::RECOVERY_ENTROPY_LEN;
use parties_identity::{Fingerprint, PhraseV2};

#[test]
fn label_and_lengths_are_pinned() {
    assert_eq!(PASSKEY_INFO, b"parties/passkey/identity/v1");
    assert_eq!(PRF_OUTPUT_LEN, 32);
    assert_eq!(RECOVERY_ENTROPY_LEN, 16);
    // What an authenticator keeps a credential under and what it is asked
    // with: a change of either loses every identity kept this way.
    assert_eq!(RELYING_PARTY_ID, "parties.internal");
    assert_eq!(RELYING_PARTY_NAME, "Parties");
    assert_eq!(PRF_INPUT, b"parties/passkey/prf-input/v1");
    assert_eq!(WEBAUTHN_PRF_LABEL, b"WebAuthn PRF");
    assert_eq!(HMAC_SECRET_SALT_LEN, 32);
    assert_eq!(USER_HANDLE_LEN, 16);
}

/// The salt of `hmac-secret` is the hash WebAuthn makes of a PRF input,
/// and an authenticator answers with an HMAC under the secret of the
/// credential: both computed by `tests/vectors/generate.py`.
#[test]
fn the_prf_evaluation_matches_the_vectors() {
    let file = vectors("identity.json");
    let prf = member(&file, "passkey_prf");
    assert_eq!(text(prf, "prf_input").as_bytes(), PRF_INPUT);
    assert_eq!(
        to_hex(&passkey::hmac_secret_salt()),
        text(prf, "hmac_secret_salt")
    );
    let credentials = list(prf, "credentials");
    assert!(credentials.len() >= 3);
    for case in credentials {
        let secret: [u8; 32] = array(case, "credential_secret");
        let output = passkey::prf_output(&secret);
        assert_eq!(to_hex(output.expose()), text(case, "prf_output"));
        // Nothing of it is printed.
        assert_eq!(format!("{output:?}"), "PrfOutput(..)");

        // From the credential to the identity, the whole way.
        let (_, signing_key) = passkey::unlock(output.expose(), None).expect("no record");
        assert_eq!(signing_key.public_key(), public_key(case, "public_key"));
        assert_eq!(
            signing_key.fingerprint().to_string(),
            text(case, "fingerprint")
        );
    }
}

/// The salt, typed in: SHA-256 of the label, a zero byte and the input.
#[test]
fn the_hmac_secret_salt_is_pinned() {
    assert_eq!(
        to_hex(&passkey::hmac_secret_salt()),
        "0c0d9daf5ea4f599c3d0f74da16c0859be08d5d172bc72fc44593f667b91670d"
    );
}

#[test]
fn a_prf_output_has_32_bytes_or_is_none() {
    assert!(PrfOutput::from_slice(&[7; 31]).is_none());
    assert!(PrfOutput::from_slice(&[7; 33]).is_none());
    assert!(PrfOutput::from_slice(&[]).is_none());
    let output = PrfOutput::from_slice(&[7; 32]).expect("32 bytes");
    assert_eq!(output.expose(), &[7; 32]);
    assert_eq!(PrfOutput::new([7; 32]).expose(), output.expose());
}

#[cfg(feature = "os-rng")]
#[test]
fn user_handles_are_random() {
    let first = passkey::new_user_handle();
    let second = passkey::new_user_handle();
    assert_eq!(first.len(), USER_HANDLE_LEN);
    assert_ne!(first, second);
}

/// `HKDF-SHA256(prf_output, info = "parties/passkey/identity/v1")` cut to 16
/// bytes, then the version 2 derivation: computed by
/// `tests/vectors/generate.py`.
#[test]
fn passkey_derivation_matches_the_vectors() {
    let file = vectors("identity.json");
    let cases = list(&file, "passkey");
    assert!(cases.len() >= 3);
    for case in cases {
        let prf_output: [u8; 32] = array(case, "prf_output");

        let phrase = passkey::recovery_phrase(&prf_output);
        assert_eq!(to_hex(phrase.entropy()), text(case, "entropy"));
        assert_eq!(phrase.word_count(), 12);
        assert_eq!(phrase.expose().as_str(), text(case, "phrase"));

        let (unlocked_phrase, signing_key) = passkey::unlock(&prf_output, None).expect("no record");
        assert_eq!(unlocked_phrase.entropy(), phrase.entropy());
        assert_eq!(signing_key.public_key(), public_key(case, "public_key"));
        assert_eq!(
            signing_key.fingerprint().to_string(),
            text(case, "fingerprint")
        );
    }
}

/// "The identity still has a recovery phrase": the words shown for a
/// passkey-born identity restore the same key without the passkey.
#[test]
fn the_phrase_of_a_passkey_identity_restores_the_same_key() {
    let prf_output = [0x42; 32];
    let (phrase, signing_key) = passkey::unlock(&prf_output, None).expect("no record");
    let written_down = phrase.expose();

    let restored = PhraseV2::parse(&written_down).expect("valid phrase");
    assert_eq!(
        restored.signing_key().public_key(),
        signing_key.public_key()
    );
}

#[test]
fn same_passkey_same_identity_other_passkey_other_identity() {
    let (_, first) = passkey::unlock(&[1; 32], None).expect("no record");
    let (_, again) = passkey::unlock(&[1; 32], None).expect("no record");
    let (_, other) = passkey::unlock(&[2; 32], None).expect("no record");
    assert_eq!(first.public_key(), again.public_key());
    assert_ne!(first.public_key(), other.public_key());

    // One changed bit of the PRF output is another identity.
    let mut flipped = [1u8; 32];
    flipped[31] ^= 0x80;
    let (_, flipped) = passkey::unlock(&flipped, None).expect("no record");
    assert_ne!(first.public_key(), flipped.public_key());
}

/// Section 7.3: the client refuses a derived key that is not the one on
/// record, instead of silently becoming a different identity.
#[test]
fn unlock_checks_the_expected_fingerprint() {
    let prf_output = [0x42; 32];
    let (_, signing_key) = passkey::unlock(&prf_output, None).expect("no record");
    let expected = signing_key.fingerprint();

    let (_, again) = passkey::unlock(&prf_output, Some(&expected)).expect("the recorded identity");
    assert_eq!(again.public_key(), signing_key.public_key());

    // The provider returned something else (a defect, another passkey).
    let error = passkey::unlock(&[0x43; 32], Some(&expected))
        .err()
        .expect("another identity");
    assert_eq!(error.expected, expected);
    assert_ne!(error.found, expected);
    let (_, actual) = passkey::unlock(&[0x43; 32], None).expect("no record");
    assert_eq!(error.found, actual.fingerprint());

    // The record names some unrelated identity.
    let unrelated: Fingerprint = key(9).fingerprint();
    assert_eq!(
        passkey::unlock(&prf_output, Some(&unrelated)).err(),
        Some(PasskeyMismatch {
            expected: unrelated,
            found: expected
        })
    );
}

#[test]
fn mismatch_message_names_fingerprints_only() {
    let expected = key(9).fingerprint();
    let error = passkey::unlock(&[0x42; 32], Some(&expected))
        .err()
        .expect("another identity");
    let message = error.to_string();
    assert!(message.contains(&expected.to_string()));
    assert!(message.contains(&error.found.to_string()));
}
