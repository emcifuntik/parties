//! Ways to break a program that leave pieces of memory where addresses are
//! expected, and to stop the loader of the system.

/// Words of a stack: 48 bytes of a text.
#[cfg(target_arch = "x86_64")]
const WORDS: usize = 6;

/// Jumps to where nothing is while `text` lies on top of the stack.
#[cfg(target_arch = "x86_64")]
pub fn jump_above(text: &[u8]) {
    let mut words = [0_u64; WORDS];
    for (word, bytes) in words.iter_mut().zip(text.chunks_exact(8)) {
        *word = u64::from_ne_bytes(bytes.try_into().expect("eight bytes"));
    }
    #[allow(unsafe_code)]
    // SAFETY: none, on purpose: the system ends the program.
    unsafe {
        push_and_jump(words.as_ptr());
    }
}

/// The words lie right above the address this function would return to, so
/// that whoever takes them for such addresses comes to the calls behind them.
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[unsafe(naked)]
// SAFETY: none, on purpose: nothing is at the address it jumps to.
unsafe extern "sysv64" fn push_and_jump(words: *const u64) {
    std::arch::naked_asm!(
        "push [rdi + 40]",
        "push [rdi + 32]",
        "push [rdi + 24]",
        "push [rdi + 16]",
        "push [rdi + 8]",
        "push [rdi]",
        "mov eax, 16",
        "jmp rax",
    )
}

/// An address made of the first six bytes of a text.
#[cfg(target_arch = "x86_64")]
pub fn address_of(text: &str) -> u64 {
    let mut bytes = [0; 8];
    bytes[..6].copy_from_slice(&text.as_bytes()[..6]);
    u64::from_le_bytes(bytes)
}

/// Calls whatever is at `address`, which is nothing.
#[cfg(target_arch = "x86_64")]
pub fn call(address: u64) {
    #[allow(unsafe_code)]
    // SAFETY: none, on purpose, as in `jump_above`.
    let nothing = unsafe { std::mem::transmute::<u64, extern "C" fn()>(address) };
    nothing();
}

/// No four bytes of `secret` in a row are in `told`, neither as they are nor
/// as a number in hexadecimal or decimal digits, in either order.
#[cfg(target_arch = "x86_64")]
pub fn assert_holds_no_word_of(told: &str, secret: &[u8]) {
    let told = told.to_lowercase();
    for piece in secret.windows(4) {
        let piece: [u8; 4] = piece.try_into().expect("four bytes");
        let (little, big) = (u32::from_le_bytes(piece), u32::from_be_bytes(piece));
        for form in [
            format!("{little:x}"),
            format!("{big:x}"),
            little.to_string(),
            big.to_string(),
            String::from_utf8_lossy(&piece).to_lowercase(),
        ] {
            assert!(!told.contains(&form), "{form:?} in {told}");
        }
    }
}

/// Takes the locks of the loader on another thread, for good.
#[cfg(target_os = "linux")]
pub fn hold_the_loader() {
    use std::ffi::{c_int, c_void};
    use std::sync::Barrier;

    static HELD: Barrier = Barrier::new(2);

    #[allow(unsafe_code)]
    // SAFETY: called by the loader alone; it touches none of its arguments.
    unsafe extern "C" fn each(_: *mut libc::dl_phdr_info, _: usize, _: *mut c_void) -> c_int {
        HELD.wait();
        loop {
            std::thread::park();
        }
    }
    std::thread::spawn(|| {
        #[allow(unsafe_code)]
        // SAFETY: the function is one for this call and needs no argument.
        unsafe {
            libc::dl_iterate_phdr(Some(each), std::ptr::null_mut());
        }
    });
    HELD.wait();
}
