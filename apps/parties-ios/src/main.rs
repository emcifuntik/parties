//! The Parties client for iOS. What it does is in the library; the bundle
//! around it is made by `bundle.sh`.

/// Never returns: UIKit runs the application from here to its end.
#[cfg(target_os = "ios")]
fn main() {
    parties_ios::ios::run();
}

#[cfg(not(target_os = "ios"))]
fn main() -> std::process::ExitCode {
    eprintln!("This is the Parties client for iOS, and it runs there alone.");
    std::process::ExitCode::FAILURE
}
