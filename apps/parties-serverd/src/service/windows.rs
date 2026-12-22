//! The service manager of Windows and the access lists of the data
//! directory: what [`System`] and [`Report`] are on a real machine. As
//! thin as it can be, since no test runs it: a test would install a
//! service.
//!
//! The service manager is spoken to through the crate `windows-service`,
//! whose interface is safe; this program calls no foreign function of its
//! own. Access lists are set with the system's `icacls`, as everywhere in
//! this program ([`crate::private_file`]).

use core::time::Duration;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use tokio::sync::Notify;
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use super::host::{self, Phase, Report};
use super::{
    Definition, PRESHUTDOWN_TIMEOUT, SERVICE_ACCOUNT_SID, SERVICE_DESCRIPTION,
    SERVICE_DISPLAY_NAME, SERVICE_NAME, ServiceError, State, Status, System, SystemError,
};
use crate::cli::Options;
use crate::private_file::windows_acl;
use crate::serve;

/// `ERROR_ACCESS_DENIED`.
const ACCESS_DENIED: i32 = 5;
/// `ERROR_SERVICE_DOES_NOT_EXIST`.
const DOES_NOT_EXIST: i32 = 1060;
/// `ERROR_SERVICE_NOT_ACTIVE`.
const NOT_ACTIVE: i32 = 1062;
/// `ERROR_FAILED_SERVICE_CONTROLLER_CONNECT`: no service manager started
/// this process.
const NOT_A_SERVICE: i32 = 1063;
/// `ERROR_SERVICE_MARKED_FOR_DELETE`.
const MARKED_FOR_DELETE: i32 = 1072;
/// `ERROR_SERVICE_NEVER_STARTED`: the exit code of a service that has not
/// run since the system started.
const NEVER_STARTED: u32 = 1077;

/// The exit code of a server that failed.
const FAILED: u32 = 1;

/// How long the service manager may expect a start to take: an old
/// database is copied and migrated first.
const START_HINT: Duration = Duration::from_secs(120);

/// The error code of the system in `error`.
fn code(error: &windows_service::Error) -> Option<i32> {
    match error {
        windows_service::Error::Winapi(error) => error.raw_os_error(),
        _ => None,
    }
}

/// What an error says. The error of a call to the system says nothing by
/// itself; its cause does.
fn text(error: &windows_service::Error) -> String {
    match error {
        windows_service::Error::Winapi(error) => error.to_string(),
        other => other.to_string(),
    }
}

impl From<windows_service::Error> for SystemError {
    fn from(error: windows_service::Error) -> Self {
        match code(&error) {
            Some(ACCESS_DENIED) => Self::AccessDenied,
            Some(MARKED_FOR_DELETE) => Self::BeingDeleted,
            _ => Self::Other(text(&error)),
        }
    }
}

/// This computer.
pub struct Machine;

/// The service, opened for `access`; `None` when it is not installed.
fn open(access: ServiceAccess) -> Result<Option<Service>, SystemError> {
    let manager = ServiceManager::local_computer(None::<&OsStr>, ServiceManagerAccess::CONNECT)?;
    match manager.open_service(SERVICE_NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(error) if code(&error) == Some(DOES_NOT_EXIST) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The service, which the commands found installed a moment ago.
fn opened(access: ServiceAccess) -> Result<Service, SystemError> {
    open(access)?.ok_or_else(|| SystemError::Other("the service is gone".to_owned()))
}

fn state(status: &ServiceStatus) -> State {
    match status.current_state {
        ServiceState::StartPending => State::Starting,
        ServiceState::Running => State::Running {
            process: status.process_id,
        },
        ServiceState::StopPending => State::Stopping,
        ServiceState::Stopped => State::Stopped {
            exit_code: match status.exit_code {
                ServiceExitCode::Win32(NEVER_STARTED) => 0,
                ServiceExitCode::Win32(code) | ServiceExitCode::ServiceSpecific(code) => code,
            },
        },
        ServiceState::ContinuePending | ServiceState::PausePending | ServiceState::Paused => {
            State::Other
        }
    }
}

/// What is set on a service after it was made.
fn configure(service: &Service, definition: &Definition) -> windows_service::Result<()> {
    service.set_description(SERVICE_DESCRIPTION)?;
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(definition.recovery.reset_after),
        reboot_msg: None,
        command: None,
        actions: Some(
            definition
                .recovery
                .delays
                .iter()
                .map(|&delay| ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay,
                })
                .collect(),
        ),
    })?;
    // Also when the server says itself that it failed.
    service.set_failure_actions_on_non_crash_failures(true)?;
    service.set_preshutdown_timeout(PRESHUTDOWN_TIMEOUT)
}

impl System for Machine {
    fn status(&self) -> Result<Option<Status>, SystemError> {
        let Some(service) = open(ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG)? else {
            return Ok(None);
        };
        let status = service.query_status()?;
        let config = service.query_config()?;
        Ok(Some(Status {
            state: state(&status),
            account: config
                .account_name
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            // The whole command line, as it was registered.
            command_line: config.executable_path.to_string_lossy().into_owned(),
        }))
    }

    fn create(&self, definition: &Definition) -> Result<(), SystemError> {
        let manager = ServiceManager::local_computer(
            None::<&OsStr>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )?;
        // The path and the arguments are quoted where they need it: a path
        // with a space and no quotes would let `C:\Program.exe` run.
        let service = manager.create_service(
            &ServiceInfo {
                name: SERVICE_NAME.into(),
                display_name: SERVICE_DISPLAY_NAME.into(),
                service_type: ServiceType::OWN_PROCESS,
                start_type: ServiceStartType::AutoStart,
                error_control: ServiceErrorControl::Normal,
                executable_path: definition.executable.clone(),
                launch_arguments: definition.arguments.iter().map(OsString::from).collect(),
                dependencies: Vec::new(),
                account_name: Some(definition.account.into()),
                // A virtual account has none.
                account_password: None,
            },
            // Starting is what a failure action does.
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::DELETE,
        )?;
        if let Err(error) = configure(&service, definition) {
            let _ = service.delete();
            return Err(error.into());
        }
        Ok(())
    }

    fn delete(&self) -> Result<(), SystemError> {
        Ok(opened(ServiceAccess::DELETE)?.delete()?)
    }

    fn start(&self) -> Result<(), SystemError> {
        opened(ServiceAccess::START)?
            .start::<&OsStr>(&[])
            // "Access is denied" is about the program here, which the
            // account of the service cannot read; not about the caller.
            .map_err(|error| {
                SystemError::Other(format!(
                    "Windows cannot start the service's program: {}",
                    text(&error)
                ))
            })
    }

    fn stop(&self) -> Result<(), SystemError> {
        match opened(ServiceAccess::STOP)?.stop() {
            Ok(_) => Ok(()),
            // It stopped by itself meanwhile.
            Err(error) if code(&error) == Some(NOT_ACTIVE) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn strangers(&self, dir: &Path) -> Result<Vec<String>, SystemError> {
        match windows_acl::strangers(dir, &[SERVICE_ACCOUNT_SID]) {
            Ok(found) => Ok(found.iter().map(ToString::to_string).collect()),
            Err(problem) => Err(SystemError::Other(format!(
                "{}: whose it is cannot be told: {problem}",
                dir.display()
            ))),
        }
    }

    fn give_data_dir(&self, dir: &Path, account: &str) -> Result<(), SystemError> {
        windows_acl::give_directory(dir, account, &[SERVICE_ACCOUNT_SID]).map_err(|problem| {
            SystemError::Other(format!(
                "{}: the access list cannot be set: {problem}",
                dir.display()
            ))
        })
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The service manager, told through the handle it gave this process.
struct Manager(ServiceStatusHandle);

impl Report for Manager {
    fn report(&self, phase: Phase) {
        let status = service_status(phase);
        if let Err(error) = self.0.set_service_status(status) {
            tracing::error!(error = %text(&error), ?phase, "the service manager cannot be told");
        }
    }
}

/// `phase` in the words of the service manager.
fn service_status(phase: Phase) -> ServiceStatus {
    let (current_state, checkpoint, wait_hint) = match phase {
        Phase::Starting => (ServiceState::StartPending, 1, START_HINT),
        Phase::Running => (ServiceState::Running, 0, Duration::ZERO),
        Phase::Stopping => (ServiceState::StopPending, 1, PRESHUTDOWN_TIMEOUT),
        Phase::Stopped { .. } => (ServiceState::Stopped, 0, Duration::ZERO),
    };
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        // The earlier of the two notices of a shutdown: the later one gives
        // five seconds. Nothing is taken while the server starts or stops.
        controls_accepted: if phase == Phase::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: if phase == (Phase::Stopped { failed: true }) {
            ServiceExitCode::ServiceSpecific(FAILED)
        } else {
            ServiceExitCode::NO_ERROR
        },
        checkpoint,
        wait_hint,
        process_id: None,
    }
}

/// The command line of this process, for [`service_main`], which the
/// system calls without it.
static OPTIONS: OnceLock<Options> = OnceLock::new();

define_windows_service!(ffi_service_main, service_main);

/// `service run`: hands this thread to the service manager, which calls
/// [`service_main`] on another; returns when the service has stopped.
///
/// # Errors
///
/// [`ServiceError::NotFromConsole`] when this process is not a service.
pub fn run(options: &Options) -> Result<(), ServiceError> {
    OPTIONS.get_or_init(|| options.clone());
    service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(|error| {
        if code(&error) == Some(NOT_A_SERVICE) {
            ServiceError::NotFromConsole
        } else {
            SystemError::from(error).into()
        }
    })
}

/// The service. The arguments are those of `sc start PartiesServer …`; the
/// server takes none.
fn service_main(_: Vec<OsString>) {
    let stop = Arc::new(Notify::new());
    let asked = Arc::clone(&stop);
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Preshutdown => {
            // Kept for whoever waits later: none is lost.
            asked.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    // Without a handle there is nobody to tell: the process ends, which is
    // a failure to the service manager.
    let Ok(handle) = service_control_handler::register(SERVICE_NAME, handler) else {
        return;
    };
    let options = OPTIONS.get().cloned().unwrap_or_default();
    host::serve(
        &options,
        &Manager(handle),
        |config, log| {
            serve::init_file_logging(config, log);
            // Standard error leads nowhere: a panic would leave no trace.
            std::panic::set_hook(Box::new(|panic| tracing::error!("{panic}")));
        },
        stop.notified(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_manager_hears_each_phase_in_its_own_words() {
        let starting = service_status(Phase::Starting);
        assert_eq!(starting.current_state, ServiceState::StartPending);
        assert!(starting.controls_accepted.is_empty());
        assert!(starting.checkpoint > 0 && starting.wait_hint > Duration::ZERO);

        let running = service_status(Phase::Running);
        assert_eq!(running.current_state, ServiceState::Running);
        assert_eq!(
            running.controls_accepted,
            ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN
        );
        assert_eq!(running.checkpoint, 0);

        let stopping = service_status(Phase::Stopping);
        assert_eq!(stopping.current_state, ServiceState::StopPending);
        assert!(stopping.controls_accepted.is_empty());

        let stopped = service_status(Phase::Stopped { failed: false });
        assert_eq!(stopped.current_state, ServiceState::Stopped);
        assert_eq!(stopped.exit_code, ServiceExitCode::NO_ERROR);
        let failed = service_status(Phase::Stopped { failed: true });
        assert_eq!(failed.current_state, ServiceState::Stopped);
        // Not 0: this is what makes the recovery actions run.
        assert_eq!(failed.exit_code, ServiceExitCode::ServiceSpecific(1));

        // And back: what the commands see.
        assert_eq!(state(&failed), State::Stopped { exit_code: 1 });
        assert_eq!(state(&stopped), State::Stopped { exit_code: 0 });
        let never = ServiceStatus {
            exit_code: ServiceExitCode::Win32(NEVER_STARTED),
            ..stopped
        };
        assert_eq!(state(&never), State::Stopped { exit_code: 0 });
    }

    /// Started by hand (by this test) and not by the service manager, the
    /// process is told what to do instead.
    #[test]
    fn a_process_that_is_no_service_is_told_so() {
        assert!(matches!(
            run(&Options::default()),
            Err(ServiceError::NotFromConsole)
        ));
    }
}
