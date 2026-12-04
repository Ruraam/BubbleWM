//! Testable orchestration for one privileged BubbleWM login session.
//!
//! This layer owns the ordering between worker metadata, trusted logind
//! identity, guardian arming, approval, worker/PAM completion and scope cleanup.
//! OS-facing operations are injected so the complete state machine can be
//! tested without PAM, root privileges or a running systemd instance.

use std::{io, os::unix::process::ExitStatusExt, process::ExitStatus, time::Duration};

use crate::{
    logind::ResolvedLogindSession,
    session_control::{SessionReady, SessionWorker, validate_session_ready_against},
    session_guardian::GuardianCompletion,
};

/// The narrow worker interface required by the session supervisor.
pub trait SessionWorkerLifecycle {
    fn id(&self) -> libc::pid_t;
    fn receive_session_ready(&mut self, timeout: Duration) -> io::Result<SessionReady>;
    fn approve_session(&mut self) -> io::Result<()>;
    /// Wait for the approved session to finish while keeping its channel open.
    fn wait(&mut self) -> io::Result<ExitStatus>;
}

impl SessionWorkerLifecycle for SessionWorker {
    fn id(&self) -> libc::pid_t {
        SessionWorker::id(self)
    }

    fn receive_session_ready(&mut self, timeout: Duration) -> io::Result<SessionReady> {
        SessionWorker::receive_session_ready(self, timeout)
    }

    fn approve_session(&mut self) -> io::Result<()> {
        SessionWorker::approve_session(self)
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        SessionWorker::wait(self)
    }
}

/// Runs the privileged half of the worker/logind session lifecycle.
///
/// The worker's metadata is treated as an untrusted claim. The resolver must
/// obtain identity independently from logind using the worker PID. Approval
/// is sent only after an exact identity match and a guardian acknowledgement.
/// The guardian recovers a signaled worker's scope. For an ordinary exit, the
/// supervisor stops the scope before reporting completion.
///
/// On every early return the caller still owns the worker; dropping the real
/// `SessionWorker` closes its private channel and performs bounded cleanup.
pub fn supervise_session<W, Resolve, Arm, Complete, Stop>(
    worker: &mut W,
    metadata_timeout: Duration,
    scope_stop_timeout: Duration,
    resolve_session: Resolve,
    arm_guardian: Arm,
    stop_scope: Stop,
) -> Result<i32, String>
where
    W: SessionWorkerLifecycle,
    Resolve: FnOnce(u32) -> io::Result<ResolvedLogindSession>,
    Arm: FnOnce(libc::pid_t, &ResolvedLogindSession) -> io::Result<Complete>,
    Complete: FnOnce(GuardianCompletion) -> io::Result<()>,
    Stop: FnOnce(&str, Duration) -> io::Result<()>,
{
    let ready = worker
        .receive_session_ready(metadata_timeout)
        .map_err(|error| format!("le worker n'a pas fourni de métadonnées valides: {error}"))?;

    let worker_pid = u32::try_from(worker.id())
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| "identifiant de processus worker invalide".to_owned())?;

    // The resolver must inspect the worker PID, never the supervisor PID.
    let trusted = resolve_session(worker_pid)
        .map_err(|error| format!("impossible de vérifier la session logind du worker: {error}"))?;

    validate_session_ready_against(&ready, &trusted.identity)
        .map_err(|error| format!("identité de session refusée: {error}"))?;

    let complete = arm_guardian(worker.id(), &trusted)
        .map_err(|error| format!("impossible d'armer le guardian de session: {error}"))?;

    worker
        .approve_session()
        .map_err(|error| format!("impossible d'autoriser le démarrage de la session: {error}"))?;

    // The worker treats a closed channel as supervisor failure. Keep it open
    // throughout the desktop session, whose duration is controlled by the user.
    let status = worker
        .wait()
        .map_err(|error| format!("impossible d'attendre le nettoyage PAM du worker: {error}"))?;

    if let Some(signal) = status.signal() {
        eprintln!("bubblewm-session: le worker PAM a été arrêté par le signal {signal}");
        complete(GuardianCompletion::WorkerCrashed).map_err(|error| {
            format!("échec de la récupération après le crash du worker PAM: {error}")
        })?;
        return Ok(1);
    }

    // The worker has now exited. Stop the trusted scope from outside it.
    stop_scope(&trusted.scope, scope_stop_timeout).map_err(|error| {
        format!(
            "impossible de terminer le scope logind {}: {error}",
            trusted.scope
        )
    })?;
    complete(GuardianCompletion::ScopeStopped)
        .map_err(|error| format!("impossible de terminer le guardian de session: {error}"))?;

    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_control::SessionIdentity;
    use std::{cell::RefCell, io, os::unix::process::ExitStatusExt, rc::Rc};

    struct MockWorker {
        events: Rc<RefCell<Vec<&'static str>>>,
        ready: io::Result<SessionReady>,
        approval: io::Result<()>,
        exit_status: io::Result<ExitStatus>,
        pid: libc::pid_t,
    }

    impl SessionWorkerLifecycle for MockWorker {
        fn id(&self) -> libc::pid_t {
            self.pid
        }

        fn receive_session_ready(&mut self, timeout: Duration) -> io::Result<SessionReady> {
            assert_eq!(timeout, Duration::from_secs(10));
            self.events.borrow_mut().push("metadata");
            std::mem::replace(
                &mut self.ready,
                Err(io::Error::other("metadata already consumed")),
            )
        }

        fn approve_session(&mut self) -> io::Result<()> {
            self.events.borrow_mut().push("approve");
            std::mem::replace(
                &mut self.approval,
                Err(io::Error::other("approval already consumed")),
            )
        }

        fn wait(&mut self) -> io::Result<ExitStatus> {
            self.events.borrow_mut().push("wait");
            std::mem::replace(
                &mut self.exit_status,
                Err(io::Error::other("worker already waited")),
            )
        }
    }

    fn sample_ready() -> SessionReady {
        SessionReady {
            uid: 1000,
            session_id: "c7".into(),
            runtime_dir: "/run/user/1000".into(),
            seat: Some("seat0".into()),
            vt_number: Some(2),
        }
    }

    fn trusted(ready: &SessionReady) -> ResolvedLogindSession {
        ResolvedLogindSession {
            identity: SessionIdentity {
                uid: ready.uid,
                session_id: ready.session_id.clone(),
                runtime_dir: ready.runtime_dir.clone(),
                seat: ready.seat.clone(),
                vt_number: ready.vt_number,
            },
            scope: format!("session-{}.scope", ready.session_id),
        }
    }

    fn mock_worker(events: Rc<RefCell<Vec<&'static str>>>) -> MockWorker {
        MockWorker {
            events,
            ready: Ok(sample_ready()),
            approval: Ok(()),
            exit_status: Ok(ExitStatus::from_raw(0)),
            pid: 4242,
        }
    }

    #[test]
    fn successful_lifecycle_arms_before_approval_and_disarms_after_scope_cleanup() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        let expected = trusted(&sample_ready());

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |pid| {
                assert_eq!(pid, 4242);
                events.borrow_mut().push("resolve");
                Ok(expected)
            },
            |pid, session| {
                assert_eq!(pid, 4242);
                assert_eq!(session.scope, "session-c7.scope");
                events.borrow_mut().push("arm");
                Ok(|completion| {
                    assert_eq!(completion, GuardianCompletion::ScopeStopped);
                    events.borrow_mut().push("complete");
                    Ok(())
                })
            },
            |scope, timeout| {
                assert_eq!(scope, "session-c7.scope");
                assert_eq!(timeout, Duration::from_secs(15));
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert_eq!(result.unwrap(), 0);
        assert_eq!(
            *events.borrow(),
            [
                "metadata",
                "resolve",
                "arm",
                "approve",
                "wait",
                "stop_scope",
                "complete"
            ]
        );
    }

    #[test]
    fn guardian_arm_failure_never_approves_the_worker() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| Ok(trusted(&sample_ready())),
            |_, _| -> io::Result<fn(GuardianCompletion) -> io::Result<()>> {
                events.borrow_mut().push("arm");
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "guardian unavailable",
                ))
            },
            |_, _| panic!("supervisor must not stop an unapproved session"),
        );

        assert!(result.unwrap_err().contains("guardian"));
        assert_eq!(*events.borrow(), ["metadata", "arm"]);
    }

    #[test]
    fn metadata_failure_never_resolves_or_approves_a_session() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.ready = Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "worker exited",
        ));

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("métadonnées"));
        assert_eq!(*events.borrow(), ["metadata"]);
    }

    #[test]
    fn logind_lookup_failure_never_approves_or_stops_an_untrusted_scope() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |pid| {
                assert_eq!(pid, 4242);
                events.borrow_mut().push("resolve");
                Err(io::Error::new(io::ErrorKind::NotFound, "no logind session"))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("logind"));
        assert_eq!(*events.borrow(), ["metadata", "resolve"]);
    }

    #[test]
    fn mismatched_worker_identity_is_rejected_before_approval() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        let mut identity = trusted(&sample_ready());
        identity.identity.uid = 1001;

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(identity)
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("identité"));
        assert_eq!(*events.borrow(), ["metadata", "resolve"]);
    }

    #[test]
    fn approval_failure_does_not_wait_or_stop_scope() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.approval = Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "supervisor channel closed",
        ));

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("autoriser"));
        assert_eq!(*events.borrow(), ["metadata", "resolve", "approve"]);
    }

    #[test]
    fn nonzero_worker_exit_still_stops_the_trusted_scope() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.exit_status = Ok(ExitStatus::from_raw(7 << 8));

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |scope, _| {
                assert_eq!(scope, "session-c7.scope");
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert_eq!(result.unwrap(), 7);
        assert_eq!(
            *events.borrow(),
            ["metadata", "resolve", "approve", "wait", "stop_scope"]
        );
    }

    #[test]
    fn scope_stop_failure_is_reported_after_worker_and_pam_cleanup() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "scope remained active",
                ))
            },
        );

        assert!(result.unwrap_err().contains("scope logind"));
        assert_eq!(
            *events.borrow(),
            ["metadata", "resolve", "approve", "wait", "stop_scope"]
        );
    }

    #[test]
    fn invalid_worker_pid_fails_before_logind_lookup() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.pid = 0;

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("processus worker"));
        assert_eq!(*events.borrow(), ["metadata"]);
    }

    #[test]
    fn worker_wait_failure_never_stops_the_logind_scope() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.exit_status = Err(io::Error::new(io::ErrorKind::Other, "waitpid failed"));

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("nettoyage PAM"));
        assert_eq!(*events.borrow(), ["metadata", "resolve", "approve", "wait"]);
    }

    #[test]
    fn signaled_worker_exit_hands_scope_cleanup_to_guardian() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.exit_status = Ok(ExitStatus::from_raw(libc::SIGTERM));

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| {
                Ok(|completion| {
                    assert_eq!(completion, GuardianCompletion::WorkerCrashed);
                    events.borrow_mut().push("guardian_recovery");
                    Ok(())
                })
            },
            |_, _| panic!("the guardian must stop the scope after a worker crash"),
        );

        assert_eq!(result.unwrap(), 1);
        assert_eq!(
            *events.borrow(),
            [
                "metadata",
                "resolve",
                "approve",
                "wait",
                "guardian_recovery"
            ]
        );
    }

    #[test]
    fn negative_worker_pid_fails_before_logind_lookup() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut worker = mock_worker(events.clone());
        worker.pid = -1;

        let result = supervise_session(
            &mut worker,
            Duration::from_secs(10),
            Duration::from_secs(15),
            |_| {
                events.borrow_mut().push("resolve");
                Ok(trusted(&sample_ready()))
            },
            |_, _| Ok(|_| Ok(())),
            |_, _| {
                events.borrow_mut().push("stop_scope");
                Ok(())
            },
        );

        assert!(result.unwrap_err().contains("processus worker"));
        assert_eq!(*events.borrow(), ["metadata"]);
    }
}
