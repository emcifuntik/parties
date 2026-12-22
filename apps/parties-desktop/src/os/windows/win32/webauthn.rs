//! The passkeys and security keys of Windows: the calls into
//! `webauthn.dll`.
//!
//! The library is loaded when it is first needed and never at start: a
//! system without it runs the client, and says that it has no passkeys.
//! Its functions are found by name; the structures they take are the ones
//! of `windows-sys`.
//!
//! Two calls open a dialog of the system and block until it is answered:
//! [`make_credential`] and [`get_assertion`]. The dialog belongs to the
//! client's window. Neither may run on the window's thread, which has to
//! go on answering the system while its own dialog is open.
//!
//! Every function here is safe to call. What it hands to the library
//! lives on its own stack until the call returned; what the library
//! hands back is read once, copied, and freed with the library's own
//! function before the function returns. A structure the library
//! answered with says its version in its first field, and only the
//! fields of that version are read.
//!
//! **Nothing in this module has run in a test, and nothing here may**: a
//! call opens a dialog on the user's screen and waits for their touch.

use core::ffi::{CStr, c_void};
use core::ptr;
use std::sync::OnceLock;

use parties_ui::window::NativeWindow;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Networking::WindowsWebServices::{
    WEBAUTHN_ASSERTION, WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
    WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY, WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_6, WEBAUTHN_CLIENT_DATA,
    WEBAUTHN_CLIENT_DATA_CURRENT_VERSION, WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256,
    WEBAUTHN_COSE_ALGORITHM_RSASSA_PKCS1_V1_5_WITH_SHA256, WEBAUTHN_COSE_CREDENTIAL_PARAMETER,
    WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION, WEBAUTHN_COSE_CREDENTIAL_PARAMETERS,
    WEBAUTHN_CREDENTIAL_ATTESTATION, WEBAUTHN_CREDENTIAL_EX,
    WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION, WEBAUTHN_CREDENTIAL_LIST,
    WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY, WEBAUTHN_EXTENSION, WEBAUTHN_EXTENSIONS,
    WEBAUTHN_EXTENSIONS_IDENTIFIER_HMAC_SECRET, WEBAUTHN_HASH_ALGORITHM_SHA_256,
    WEBAUTHN_HMAC_SECRET_SALT, WEBAUTHN_HMAC_SECRET_SALT_VALUES, WEBAUTHN_RP_ENTITY_INFORMATION,
    WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION, WEBAUTHN_USER_ENTITY_INFORMATION,
    WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
    WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows_sys::core::{BOOL, GUID, HRESULT, PCWSTR, w};
use zeroize::Zeroizing;

/// The longest credential id that is taken from the system: what WebAuthn
/// allows one to be.
pub const MAX_CREDENTIAL_ID_BYTES: usize = 1023;

/// The most credentials one request names as "not on this authenticator
/// again". An identity has a handful of keys.
pub const MAX_EXCLUDED_CREDENTIALS: usize = 64;

/// The most extension outputs of an answer that are looked at. An
/// authenticator returns a few.
const MAX_EXTENSIONS: usize = 16;

/// The longest name of an error that is read from the library. Its names
/// are the ones of the web's exceptions, a word or two.
const MAX_ERROR_NAME: usize = 64;

/// The length of the secret an authenticator returns for one salt.
pub const SECRET_LEN: usize = 32;

type GetApiVersionNumber = unsafe extern "system" fn() -> u32;
type MakeCredential = unsafe extern "system" fn(
    HWND,
    *const WEBAUTHN_RP_ENTITY_INFORMATION,
    *const WEBAUTHN_USER_ENTITY_INFORMATION,
    *const WEBAUTHN_COSE_CREDENTIAL_PARAMETERS,
    *const WEBAUTHN_CLIENT_DATA,
    *const WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS,
    *mut *mut WEBAUTHN_CREDENTIAL_ATTESTATION,
) -> HRESULT;
type GetAssertion = unsafe extern "system" fn(
    HWND,
    PCWSTR,
    *const WEBAUTHN_CLIENT_DATA,
    *const WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    *mut *mut WEBAUTHN_ASSERTION,
) -> HRESULT;
type FreeAttestation = unsafe extern "system" fn(*const WEBAUTHN_CREDENTIAL_ATTESTATION);
type FreeAssertion = unsafe extern "system" fn(*const WEBAUTHN_ASSERTION);
type GetCancellationId = unsafe extern "system" fn(*mut GUID) -> HRESULT;
type CancelCurrentOperation = unsafe extern "system" fn(*const GUID) -> HRESULT;
type GetErrorName = unsafe extern "system" fn(HRESULT) -> PCWSTR;

/// The functions of `webauthn.dll`, found once. The library stays loaded
/// for the life of the process, so the pointers stay good.
struct Api {
    version: u32,
    make: MakeCredential,
    get: GetAssertion,
    free_attestation: FreeAttestation,
    free_assertion: FreeAssertion,
    cancellation_id: GetCancellationId,
    cancel: CancelCurrentOperation,
    error_name: GetErrorName,
}

static API: OnceLock<Option<Api>> = OnceLock::new();

/// Finds one function of the library by its name.
///
/// # Safety
///
/// `library` is a handle `LoadLibraryExW` returned and that was not
/// freed, and `T` is the type of a pointer to the function the library
/// exports under `name`, with the signature its header declares.
unsafe fn export<T: Copy>(library: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: the caller gives a loaded library; `name` is NUL-terminated
    // and outlives the call.
    let found = unsafe { GetProcAddress(library, name.as_ptr().cast()) }?;
    // A pointer to a function is one address, whatever its signature.
    if size_of::<T>() != size_of_val(&found) {
        return None;
    }
    // SAFETY: both are pointers to functions and as large as each other
    // (checked above); the caller says that `T` is the signature of this
    // export.
    Some(unsafe { core::mem::transmute_copy(&found) })
}

/// Loads the library and finds its functions, once. `None` on a system
/// that has no `webauthn.dll`, or one so old that a function is missing.
fn api() -> Option<&'static Api> {
    API.get_or_init(|| {
        // SAFETY: the name is a NUL-terminated literal; the file handle is
        // the null the function asks for; the flag restricts the search
        // to the system's own directory, so no library of this name from
        // anywhere else is loaded.
        let library = unsafe {
            LoadLibraryExW(
                w!("webauthn.dll"),
                ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if library.is_null() {
            return None;
        }
        // SAFETY: `library` was loaded just now and is never freed. Each
        // type is the signature `webauthn.h` declares for the export of
        // that name (the same ones `windows-sys` declares).
        let (version, make, get, free_attestation, free_assertion, cancellation_id, cancel, name) = unsafe {
            (
                export::<GetApiVersionNumber>(library, c"WebAuthNGetApiVersionNumber")?,
                export::<MakeCredential>(library, c"WebAuthNAuthenticatorMakeCredential")?,
                export::<GetAssertion>(library, c"WebAuthNAuthenticatorGetAssertion")?,
                export::<FreeAttestation>(library, c"WebAuthNFreeCredentialAttestation")?,
                export::<FreeAssertion>(library, c"WebAuthNFreeAssertion")?,
                export::<GetCancellationId>(library, c"WebAuthNGetCancellationId")?,
                export::<CancelCurrentOperation>(library, c"WebAuthNCancelCurrentOperation")?,
                export::<GetErrorName>(library, c"WebAuthNGetErrorName")?,
            )
        };
        // SAFETY: the function takes nothing and returns a number.
        let version = unsafe { version() };
        Some(Api {
            version,
            make,
            get,
            free_attestation,
            free_assertion,
            cancellation_id,
            cancel,
            error_name: name,
        })
    })
    .as_ref()
}

/// The version of the passkey interface of this system
/// (`WebAuthNGetApiVersionNumber`), or `None` when it has none.
#[must_use]
pub fn api_version() -> Option<u32> {
    api().map(|api| api.version)
}

/// A request that can be ended from another thread.
#[derive(Clone, Copy)]
pub struct Cancellation(GUID);

impl core::fmt::Debug for Cancellation {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Cancellation")
    }
}

/// A new id to end one request with, or `None` when the system gives
/// none: the request then runs until the user answers it.
#[must_use]
pub fn new_cancellation() -> Option<Cancellation> {
    let api = api()?;
    let mut id = GUID {
        data1: 0,
        data2: 0,
        data3: 0,
        data4: [0; 8],
    };
    // SAFETY: `id` is a valid place for one GUID for the length of the
    // call.
    let code = unsafe { (api.cancellation_id)(&raw mut id) };
    (code >= 0).then_some(Cancellation(id))
}

/// Ends the request that was started with `cancellation`, if it is still
/// under way: its call returns as if the user had closed the dialog.
pub fn cancel(cancellation: &Cancellation) {
    if let Some(api) = api() {
        // SAFETY: the pointer is to a GUID that outlives the call. An id
        // of a request that is over ends nothing.
        unsafe { (api.cancel)(&raw const cancellation.0) };
    }
}

/// Why a call did not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The system has no passkey interface.
    Unavailable,
    /// The system refused or the user did: the code of the system, and
    /// the name the library has for it.
    Failed { code: HRESULT, name: String },
    /// The request cannot be put into the system's structures, or the
    /// answer is not what its version says.
    Malformed,
}

/// What a new credential is made with.
#[derive(Debug)]
pub struct NewCredential<'a> {
    /// The window the dialog belongs to.
    pub window: Option<NativeWindow>,
    pub relying_party_id: &'a str,
    pub relying_party_name: &'a str,
    pub user_handle: &'a [u8],
    pub user_name: &'a str,
    /// The client data, as JSON.
    pub client_data: &'a [u8],
    /// Only an authenticator apart from this device.
    pub cross_platform: bool,
    /// Credentials whose authenticator makes no further one.
    pub exclude: &'a [Vec<u8>],
    /// The version of the options this system understands.
    pub options_version: u32,
    pub timeout_ms: u32,
    pub cancellation: Option<Cancellation>,
}

/// What the system made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attested {
    pub credential_id: Vec<u8>,
    /// The version of the structure the system answered with.
    pub version: u32,
    /// What the authenticator said of "hmac-secret", when it said
    /// anything.
    pub hmac_secret: Option<bool>,
    /// Whether the credential has the PRF, when the system says.
    pub prf_enabled: Option<bool>,
    /// Whether the credential is discoverable, when the system says.
    pub resident_key: Option<bool>,
    /// The transport that was used, when the system says.
    pub transport: Option<u32>,
}

/// What a credential is asked with.
#[derive(Debug)]
pub struct Asked<'a> {
    /// The window the dialog belongs to.
    pub window: Option<NativeWindow>,
    pub relying_party_id: &'a str,
    /// The client data, as JSON.
    pub client_data: &'a [u8],
    /// Only an authenticator apart from this device.
    pub cross_platform: bool,
    /// The one credential that may answer; `None` lets the user choose.
    pub allow: Option<&'a [u8]>,
    /// The input of the PRF. The system hashes it into the salt.
    pub prf_input: &'a [u8],
    /// The version of the options this system understands.
    pub options_version: u32,
    pub timeout_ms: u32,
    pub cancellation: Option<Cancellation>,
}

/// What a credential answered.
pub struct Asserted {
    pub credential_id: Vec<u8>,
    /// The version of the structure the system answered with.
    pub version: u32,
    /// The secret of the PRF, when the credential gave one of the right
    /// length.
    pub secret: Option<Zeroizing<[u8; SECRET_LEN]>>,
    /// How long the secret was that the credential gave, when it gave
    /// one.
    pub secret_len: Option<u32>,
    /// The transport that was used, when the system says.
    pub transport: Option<u32>,
}

impl core::fmt::Debug for Asserted {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Never the secret.
        f.debug_struct("Asserted")
            .field("credential_id_len", &self.credential_id.len())
            .field("version", &self.version)
            .field("secret_len", &self.secret_len)
            .field("transport", &self.transport)
            .finish()
    }
}

/// A text as the system reads it: UTF-16 with a NUL at its end.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .filter(|unit| *unit != 0)
        .chain([0])
        .collect()
}

fn len32(bytes: &[u8]) -> Result<u32, CallError> {
    u32::try_from(bytes.len()).map_err(|_| CallError::Malformed)
}

/// The window the dialog of the system belongs to: the client's own, or
/// the one in front when the client has none.
fn owner(window: Option<NativeWindow>) -> HWND {
    window.map_or_else(
        || {
            // SAFETY: no precondition; null when no window is in front,
            // which the library takes as "no owner".
            unsafe { GetForegroundWindow() }
        },
        |window| window as HWND,
    )
}

/// Reads a NUL-terminated string of the library, up to `max` units.
fn read_wide(text: PCWSTR, max: usize) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut units = Vec::new();
    for index in 0..max {
        // SAFETY: `text` is not null and points to a NUL-terminated
        // UTF-16 string (the library documents its error names and its
        // extension identifiers as such). Every unit before the NUL is
        // readable, and the loop stops at the NUL.
        let unit = unsafe { text.add(index).read() };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

impl Api {
    fn failure(&self, code: HRESULT) -> CallError {
        // SAFETY: takes a number and returns a pointer to a constant
        // string of the library, or null.
        let name = unsafe { (self.error_name)(code) };
        CallError::Failed {
            code,
            name: read_wide(name, MAX_ERROR_NAME),
        }
    }
}

/// The client data of a request in the structure the library takes. The
/// structure points into `json`, which the caller keeps until the call
/// returned.
fn client_data(json: &[u8]) -> Result<WEBAUTHN_CLIENT_DATA, CallError> {
    Ok(WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: len32(json)?,
        pbClientDataJSON: json.as_ptr().cast_mut(),
        pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
    })
}

/// What an authenticator said of "hmac-secret" among the extension
/// outputs of a new credential.
fn hmac_secret_output(extensions: WEBAUTHN_EXTENSIONS) -> Option<bool> {
    if extensions.pExtensions.is_null() {
        return None;
    }
    let count = (extensions.cExtensions as usize).min(MAX_EXTENSIONS);
    for index in 0..count {
        // SAFETY: the library says that `pExtensions` points to
        // `cExtensions` entries, and `index` is below that count. The
        // entries live until the structure they came with is freed, which
        // happens after this function returned.
        let extension = unsafe { extensions.pExtensions.add(index).read() };
        let name = read_wide(extension.pwszExtensionIdentifier, MAX_ERROR_NAME);
        if name != "hmac-secret" {
            continue;
        }
        if extension.pvExtension.is_null() || extension.cbExtension as usize != size_of::<BOOL>() {
            return None;
        }
        // SAFETY: not null, and as large as one BOOL (checked above),
        // which is what the header gives as the output of this extension
        // for a new credential. Read unaligned: the library makes no
        // promise about where it put it.
        let on = unsafe { extension.pvExtension.cast::<BOOL>().read_unaligned() };
        return Some(on != 0);
    }
    None
}

/// Copies `len` bytes the library handed out, when they are no more than
/// `max`.
fn copy_bytes(bytes: *const u8, len: u32, max: usize) -> Option<Vec<u8>> {
    let len = len as usize;
    if bytes.is_null() || len == 0 || len > max {
        return None;
    }
    // SAFETY: the library says that the pointer leads to `len` bytes,
    // which live until the structure they came with is freed; that
    // happens after the copy.
    Some(unsafe { core::slice::from_raw_parts(bytes, len) }.to_vec())
}

/// Makes a credential: opens the dialog of the system and blocks until it
/// is answered.
///
/// The credential is discoverable, verifies its user, and is asked for
/// the "hmac-secret" extension (and for the PRF, from the version of the
/// options that has it).
///
/// # Errors
///
/// A [`CallError`].
pub fn make_credential(request: &NewCredential<'_>) -> Result<Attested, CallError> {
    let api = api().ok_or(CallError::Unavailable)?;
    let window = owner(request.window);
    let relying_party_id = wide(request.relying_party_id);
    let relying_party_name = wide(request.relying_party_name);
    let user_name = wide(request.user_name);
    let relying_party = WEBAUTHN_RP_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
        pwszId: relying_party_id.as_ptr(),
        pwszName: relying_party_name.as_ptr(),
        pwszIcon: ptr::null(),
    };
    let user = WEBAUTHN_USER_ENTITY_INFORMATION {
        dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
        cbId: len32(request.user_handle)?,
        pbId: request.user_handle.as_ptr().cast_mut(),
        pwszName: user_name.as_ptr(),
        pwszIcon: ptr::null(),
        pwszDisplayName: user_name.as_ptr(),
    };
    // The key pair of the credential signs nothing this client reads:
    // whichever of the two common algorithms the authenticator has.
    let algorithm = |algorithm| WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
        dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
        pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
        lAlg: algorithm,
    };
    let mut algorithms = [
        algorithm(WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256),
        algorithm(WEBAUTHN_COSE_ALGORITHM_RSASSA_PKCS1_V1_5_WITH_SHA256),
    ];
    let parameters = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS {
        cCredentialParameters: 2,
        pCredentialParameters: algorithms.as_mut_ptr(),
    };
    let client = client_data(request.client_data)?;

    let mut hmac_secret: BOOL = 1;
    let mut extension = WEBAUTHN_EXTENSION {
        pwszExtensionIdentifier: WEBAUTHN_EXTENSIONS_IDENTIFIER_HMAC_SECRET,
        cbExtension: size_of::<BOOL>() as u32,
        pvExtension: (&raw mut hmac_secret).cast(),
    };

    let mut excluded = Vec::new();
    for id in request.exclude.iter().take(MAX_EXCLUDED_CREDENTIALS) {
        excluded.push(WEBAUTHN_CREDENTIAL_EX {
            dwVersion: WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION,
            cbId: len32(id)?,
            pbId: id.as_ptr().cast_mut(),
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            dwTransports: 0,
        });
    }
    let mut excluded_entries: Vec<*mut WEBAUTHN_CREDENTIAL_EX> =
        excluded.iter_mut().map(ptr::from_mut).collect();
    let mut exclude_list = WEBAUTHN_CREDENTIAL_LIST {
        cCredentials: excluded_entries.len() as u32,
        ppCredentials: excluded_entries.as_mut_ptr(),
    };
    let mut cancellation = request.cancellation.map(|cancellation| cancellation.0);

    // A field of a later version than `dwVersion` names is not read by
    // the library; every field that is not named here is zero, which is
    // "not asked" for each of them.
    let options = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
        dwVersion: request.options_version,
        dwTimeoutMilliseconds: request.timeout_ms,
        Extensions: WEBAUTHN_EXTENSIONS {
            cExtensions: 1,
            pExtensions: &raw mut extension,
        },
        dwAuthenticatorAttachment: if request.cross_platform {
            WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM
        } else {
            WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY
        },
        bRequireResidentKey: 1,
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        dwAttestationConveyancePreference: WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
        pCancellationId: cancellation.as_mut().map_or(ptr::null_mut(), ptr::from_mut),
        pExcludeCredentialList: if excluded_entries.is_empty() {
            ptr::null_mut()
        } else {
            &raw mut exclude_list
        },
        bEnablePrf: BOOL::from(
            request.options_version >= WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_6,
        ),
        ..Default::default()
    };

    let mut attestation: *mut WEBAUTHN_CREDENTIAL_ATTESTATION = ptr::null_mut();
    // SAFETY: every pointer is to a value of this stack frame, or into a
    // buffer one of them owns (`relying_party_id`, `relying_party_name`,
    // `user_name`, `algorithms`, `excluded`, `excluded_entries`, and what
    // the caller lent: the user handle, the client data and the excluded
    // ids), all of which outlive the call; the library reads them and
    // does not keep them. Every string is NUL-terminated. Each structure
    // says its own version, and `options` says the one the caller chose
    // for this system, so the library reads no field it does not know.
    // `attestation` is a valid place for one pointer. `window` is a
    // handle of this process or null.
    let code = unsafe {
        (api.make)(
            window,
            &raw const relying_party,
            &raw const user,
            &raw const parameters,
            &raw const client,
            &raw const options,
            &raw mut attestation,
        )
    };
    if code < 0 {
        return Err(api.failure(code));
    }
    if attestation.is_null() {
        return Err(CallError::Malformed);
    }
    // SAFETY: the call succeeded and gave a structure, which is this
    // function's until it is freed below. Its first field is its
    // version, and the fields up to the credential id are in every
    // version.
    let (version, id, id_len) = unsafe {
        (
            (&raw const (*attestation).dwVersion).read(),
            (&raw const (*attestation).pbCredentialId).read(),
            (&raw const (*attestation).cbCredentialId).read(),
        )
    };
    let credential_id = copy_bytes(id, id_len, MAX_CREDENTIAL_ID_BYTES);
    // SAFETY: as above; each field is read only when the version the
    // structure states has it (`webauthn.h`: the extensions from 2, the
    // transport from 3, the resident key from 4, the PRF from 5).
    let (extensions, transport, resident_key, prf_enabled) = unsafe {
        (
            (version >= 2).then(|| (&raw const (*attestation).Extensions).read()),
            (version >= 3).then(|| (&raw const (*attestation).dwUsedTransport).read()),
            (version >= 4).then(|| (&raw const (*attestation).bResidentKey).read() != 0),
            (version >= 5).then(|| (&raw const (*attestation).bPrfEnabled).read() != 0),
        )
    };
    let hmac_secret = extensions.and_then(hmac_secret_output);
    // SAFETY: the structure came from the library's own call above, was
    // not freed, and nothing of it is read after this.
    unsafe { (api.free_attestation)(attestation) };
    Ok(Attested {
        credential_id: credential_id.ok_or(CallError::Malformed)?,
        version,
        hmac_secret,
        prf_enabled,
        resident_key,
        transport,
    })
}

/// Asks a credential for the secret of the PRF: opens the dialog of the
/// system and blocks until it is answered. The user is verified.
///
/// # Errors
///
/// A [`CallError`].
pub fn get_assertion(request: &Asked<'_>) -> Result<Asserted, CallError> {
    let api = api().ok_or(CallError::Unavailable)?;
    let window = owner(request.window);
    let relying_party_id = wide(request.relying_party_id);
    let client = client_data(request.client_data)?;

    let mut allowed = match request.allow {
        Some(id) => Some(WEBAUTHN_CREDENTIAL_EX {
            dwVersion: WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION,
            cbId: len32(id)?,
            pbId: id.as_ptr().cast_mut(),
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            dwTransports: 0,
        }),
        None => None,
    };
    let has_allowed = allowed.is_some();
    let mut allowed_entry: *mut WEBAUTHN_CREDENTIAL_EX =
        allowed.as_mut().map_or(ptr::null_mut(), ptr::from_mut);
    let mut allow_list = WEBAUTHN_CREDENTIAL_LIST {
        cCredentials: 1,
        ppCredentials: &raw mut allowed_entry,
    };
    // The input of the PRF, which the library hashes into the salt of
    // "hmac-secret" itself (the flag that says "these are salts already"
    // is not set).
    let mut salt = WEBAUTHN_HMAC_SECRET_SALT {
        cbFirst: len32(request.prf_input)?,
        pbFirst: request.prf_input.as_ptr().cast_mut(),
        cbSecond: 0,
        pbSecond: ptr::null_mut(),
    };
    let mut salts = WEBAUTHN_HMAC_SECRET_SALT_VALUES {
        pGlobalHmacSalt: &raw mut salt,
        cCredWithHmacSecretSaltList: 0,
        pCredWithHmacSecretSaltList: ptr::null_mut(),
    };
    let mut cancellation = request.cancellation.map(|cancellation| cancellation.0);

    // A field of a later version than `dwVersion` names is not read by
    // the library; every field that is not named here is zero, which is
    // "not asked" for each of them.
    let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
        dwVersion: request.options_version,
        dwTimeoutMilliseconds: request.timeout_ms,
        dwAuthenticatorAttachment: if request.cross_platform {
            WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM
        } else {
            WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY
        },
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
        pCancellationId: cancellation.as_mut().map_or(ptr::null_mut(), ptr::from_mut),
        pAllowCredentialList: if has_allowed {
            &raw mut allow_list
        } else {
            ptr::null_mut()
        },
        pHmacSecretSaltValues: if request.options_version
            >= WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6
        {
            &raw mut salts
        } else {
            ptr::null_mut()
        },
        ..Default::default()
    };

    let mut assertion: *mut WEBAUTHN_ASSERTION = ptr::null_mut();
    // SAFETY: every pointer is to a value of this stack frame, or into a
    // buffer one of them owns or the caller lent (`relying_party_id`,
    // the client data, the allowed id, the input of the PRF), all of
    // which outlive the call; the library reads them and does not keep
    // them. The string is NUL-terminated. `options` says the version the
    // caller chose for this system, so the library reads no field it
    // does not know. `assertion` is a valid place for one pointer.
    // `window` is a handle of this process or null.
    let code = unsafe {
        (api.get)(
            window,
            relying_party_id.as_ptr(),
            &raw const client,
            &raw const options,
            &raw mut assertion,
        )
    };
    if code < 0 {
        return Err(api.failure(code));
    }
    if assertion.is_null() {
        return Err(CallError::Malformed);
    }
    // SAFETY: the call succeeded and gave a structure, which is this
    // function's until it is freed below. Its first field is its
    // version, and the credential is in every version.
    let (version, credential) = unsafe {
        (
            (&raw const (*assertion).dwVersion).read(),
            (&raw const (*assertion).Credential).read(),
        )
    };
    let credential_id = copy_bytes(credential.pbId, credential.cbId, MAX_CREDENTIAL_ID_BYTES);
    // SAFETY: as above; each field is read only when the version the
    // structure states has it (`webauthn.h`: the secret from 3, the
    // transport from 4).
    let (secret_place, transport) = unsafe {
        (
            (version >= 3).then(|| (&raw const (*assertion).pHmacSecret).read()),
            (version >= 4).then(|| (&raw const (*assertion).dwUsedTransport).read()),
        )
    };
    let mut secret = None;
    let mut secret_len = None;
    if let Some(place) = secret_place.filter(|place| !place.is_null()) {
        // SAFETY: not null, and the library says it points to one
        // structure of this kind, which lives until the assertion is
        // freed.
        let given = unsafe { place.read() };
        if !given.pbFirst.is_null() {
            secret_len = Some(given.cbFirst);
            if given.cbFirst as usize == SECRET_LEN {
                let mut copy = Zeroizing::new([0_u8; SECRET_LEN]);
                // SAFETY: `pbFirst` is not null and leads to `cbFirst`
                // bytes, which is `SECRET_LEN` (checked above); the copy
                // is as long, and the two do not overlap: one is the
                // library's, the other this function's. The library's
                // bytes are this function's to write until the assertion
                // is freed, and are wiped before that.
                unsafe {
                    ptr::copy_nonoverlapping(given.pbFirst, copy.as_mut_ptr(), SECRET_LEN);
                    ptr::write_bytes(given.pbFirst, 0, SECRET_LEN);
                }
                secret = Some(copy);
            }
        }
    }
    // SAFETY: the structure came from the library's own call above, was
    // not freed, and nothing of it is read after this.
    unsafe { (api.free_assertion)(assertion) };
    Ok(Asserted {
        credential_id: credential_id.ok_or(CallError::Malformed)?,
        version,
        secret,
        secret_len,
        transport,
    })
}
