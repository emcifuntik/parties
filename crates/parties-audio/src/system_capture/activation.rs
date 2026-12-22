//! From a scope to the parameters of process loopback, and which Windows
//! can do it: pure.
//!
//! Process loopback is activated with a process id and a mode
//! (`AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS`): the stream holds either what the
//! tree of that process plays, or everything but that.
//!
//! | Scope | Process id | Mode |
//! |---|---|---|
//! | [`CaptureScope::System`] | this process | `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` |
//! | [`CaptureScope::ProcessTree`] | the one named | `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` |
//!
//! Excluding the own tree is what keeps the voices the client plays out of
//! the sound it sends. A tree is the process and the processes it started,
//! as the system sees them when they open their streams.
//!
//! # Which Windows
//!
//! | Build | What is known |
//! |---|---|
//! | before 19041 | No process loopback: [`Unsupported::WindowsBuild`], nothing is tried |
//! | 19041 (Windows 10 2004) to 20347, which is every Windows 10 | Not documented. The including mode works there in the field: OBS Studio ships it from build 19041 with the remark that Microsoft says 20348 but it works earlier. For the excluding mode no report either way was found. The C++ client used both without looking at the build. Both are tried; a refused activation is reported as [`Unsupported::Refused`] |
//! | 20348 and later (Windows Server 2022, Windows 11) | Documented by Microsoft for the structure and for both modes. A refused activation is a failure |
//!
//! The limits are per mode ([`minimum_build`]) although they are the same
//! today, because the excluding mode is the one that has not been seen on
//! Windows 10: should it turn out not to exclude there, the voices the
//! client plays would be sent back, and its limit is the one to raise.
//!
//! The build is read with `RtlGetVersion`, which answers with the real
//! build whatever the manifest of the executable declares.

use thiserror::Error;

use super::{CaptureScope, SystemCaptureError};

/// The first build of Windows with process loopback that works: Windows 10
/// 2004.
pub const BUILD_WINDOWS_10_2004: u32 = 19_041;

/// The build from which Microsoft documents process loopback: Windows
/// Server 2022. Every Windows 11 is later, every Windows 10 earlier.
pub const BUILD_DOCUMENTED: u32 = 20_348;

/// Which streams a process-loopback capture holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoopbackMode {
    /// What the target process and the processes it started play
    /// (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`).
    IncludeTargetProcessTree,
    /// Everything but what the target process and the processes it started
    /// play (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`).
    ExcludeTargetProcessTree,
}

/// The parameters of a process-loopback activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActivationTarget {
    /// `TargetProcessId`.
    pub process_id: u32,
    /// `ProcessLoopbackMode`.
    pub mode: LoopbackMode,
}

/// The mode a scope is captured with.
#[must_use]
pub const fn mode_of(scope: CaptureScope) -> LoopbackMode {
    match scope {
        CaptureScope::System => LoopbackMode::ExcludeTargetProcessTree,
        CaptureScope::ProcessTree { .. } => LoopbackMode::IncludeTargetProcessTree,
    }
}

/// The activation parameters for `scope`, in a process whose id is
/// `own_process_id`.
///
/// # Errors
///
/// [`SystemCaptureError::NoSuchProcess`] for the process id 0, which is no
/// process that plays anything (the C++ client used it to mean "the
/// system"; here that is a scope of its own).
pub const fn activation_target(
    scope: CaptureScope,
    own_process_id: u32,
) -> Result<ActivationTarget, SystemCaptureError> {
    match scope {
        CaptureScope::System => Ok(ActivationTarget {
            process_id: own_process_id,
            mode: LoopbackMode::ExcludeTargetProcessTree,
        }),
        CaptureScope::ProcessTree { process_id: 0 } => {
            Err(SystemCaptureError::NoSuchProcess { process_id: 0 })
        }
        CaptureScope::ProcessTree { process_id } => Ok(ActivationTarget {
            process_id,
            mode: LoopbackMode::IncludeTargetProcessTree,
        }),
    }
}

/// Why this system cannot capture the sound of the system at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
#[non_exhaustive]
pub enum Unsupported {
    /// Neither Windows nor macOS.
    #[error("nothing is built for this system")]
    Platform,
    /// The user of a Mac does not let the program record the screen, which
    /// its sound is a part of.
    #[error("the user does not let this program record the screen")]
    NotAllowed,
    /// A Windows older than the first with process loopback.
    #[error("Windows build {build} is older than build {needed}, the first with process loopback")]
    WindowsBuild {
        /// The build of this Windows.
        build: u32,
        /// The first build that can.
        needed: u32,
    },
    /// A Windows between the first build seen to work and the first
    /// documented one refused the activation.
    #[error(
        "Windows build {build} refused process loopback (HRESULT {hresult:#010x}); it is documented from build 20348"
    )]
    Refused {
        /// The build of this Windows.
        build: u32,
        /// What the activation answered.
        hresult: i32,
    },
}

/// The first build on which `mode` is tried.
#[must_use]
pub const fn minimum_build(mode: LoopbackMode) -> u32 {
    match mode {
        LoopbackMode::IncludeTargetProcessTree | LoopbackMode::ExcludeTargetProcessTree => {
            BUILD_WINDOWS_10_2004
        }
    }
}

/// Whether a Windows of build `build` is worth trying `mode` on.
///
/// # Errors
///
/// [`Unsupported::WindowsBuild`] when it is too old.
pub const fn check_build(build: u32, mode: LoopbackMode) -> Result<(), Unsupported> {
    let needed = minimum_build(mode);
    if build < needed {
        Err(Unsupported::WindowsBuild { build, needed })
    } else {
        Ok(())
    }
}

/// The error for an activation that answered `hresult` on a Windows of
/// build `build` (`None` when the build could not be read): "this Windows
/// cannot" below the documented build, "it failed" from it on.
#[must_use]
pub const fn activation_refused(build: Option<u32>, hresult: i32) -> SystemCaptureError {
    match build {
        Some(build) if build < BUILD_DOCUMENTED => {
            SystemCaptureError::Unsupported(Unsupported::Refused { build, hresult })
        }
        _ => SystemCaptureError::Failed {
            stage: super::Stage::Activate,
            hresult,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::Stage;
    use super::*;

    const OWN: u32 = 4_242;

    #[test]
    fn the_system_scope_excludes_the_own_process_tree() {
        assert_eq!(
            activation_target(CaptureScope::System, OWN),
            Ok(ActivationTarget {
                process_id: OWN,
                mode: LoopbackMode::ExcludeTargetProcessTree,
            })
        );
        assert_eq!(
            mode_of(CaptureScope::System),
            LoopbackMode::ExcludeTargetProcessTree
        );
    }

    #[test]
    fn a_process_scope_includes_the_tree_of_that_process() {
        let scope = CaptureScope::ProcessTree { process_id: 1_234 };
        assert_eq!(
            activation_target(scope, OWN),
            Ok(ActivationTarget {
                process_id: 1_234,
                mode: LoopbackMode::IncludeTargetProcessTree,
            })
        );
        assert_eq!(mode_of(scope), LoopbackMode::IncludeTargetProcessTree);
    }

    #[test]
    fn the_own_process_can_be_captured_as_a_tree() {
        // Not the same as the system scope: this is what the process
        // itself plays.
        assert_eq!(
            activation_target(CaptureScope::ProcessTree { process_id: OWN }, OWN),
            Ok(ActivationTarget {
                process_id: OWN,
                mode: LoopbackMode::IncludeTargetProcessTree,
            })
        );
    }

    #[test]
    fn process_zero_is_no_target() {
        assert_eq!(
            activation_target(CaptureScope::ProcessTree { process_id: 0 }, OWN),
            Err(SystemCaptureError::NoSuchProcess { process_id: 0 })
        );
    }

    #[test]
    fn builds_before_windows_10_2004_are_not_tried() {
        for mode in [
            LoopbackMode::IncludeTargetProcessTree,
            LoopbackMode::ExcludeTargetProcessTree,
        ] {
            // Windows 10 1909.
            assert_eq!(
                check_build(18_363, mode),
                Err(Unsupported::WindowsBuild {
                    build: 18_363,
                    needed: 19_041,
                })
            );
            assert_eq!(check_build(19_041, mode), Ok(()));
            // The last Windows 10, Server 2022, the first Windows 11.
            assert_eq!(check_build(19_045, mode), Ok(()));
            assert_eq!(check_build(20_348, mode), Ok(()));
            assert_eq!(check_build(22_000, mode), Ok(()));
        }
    }

    #[test]
    fn a_refusal_below_the_documented_build_means_unsupported() {
        // `E_NOTIMPL`.
        let hresult = 0x8000_4001_u32 as i32;
        assert_eq!(
            activation_refused(Some(19_045), hresult),
            SystemCaptureError::Unsupported(Unsupported::Refused {
                build: 19_045,
                hresult,
            })
        );
        for build in [Some(20_348), Some(26_200), None] {
            assert_eq!(
                activation_refused(build, hresult),
                SystemCaptureError::Failed {
                    stage: Stage::Activate,
                    hresult,
                }
            );
        }
    }

    #[test]
    fn the_messages_name_the_build_and_the_answer() {
        let refused = Unsupported::Refused {
            build: 19_045,
            hresult: 0x8000_4001_u32 as i32,
        };
        assert_eq!(
            refused.to_string(),
            "Windows build 19045 refused process loopback (HRESULT 0x80004001); it is documented from build 20348"
        );
        let old = Unsupported::WindowsBuild {
            build: 18_363,
            needed: 19_041,
        };
        assert_eq!(
            old.to_string(),
            "Windows build 18363 is older than build 19041, the first with process loopback"
        );
    }
}
