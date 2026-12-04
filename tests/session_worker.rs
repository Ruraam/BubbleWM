//! Process-level tests for the dedicated session worker and its supervisor.

use std::{ffi::OsStr, time::Duration};

use bubblewm::{
    logind::ResolvedLogindSession,
    session_control::{
        SessionIdentity, SessionReady, SessionWorker, private_channel_pair, read_worker_hello,
        spawn_worker_with_channel, write_session_ready,
    },
    session_lifecycle::supervise_session,
};

#[test]
fn worker_handshakes_before_rejecting_an_invalid_invocation() {
    let (mut supervisor, worker_channel) = private_channel_pair().unwrap();
    let worker_path = OsStr::new(env!("CARGO_BIN_EXE_bubblewm-session-worker"));

    let mut worker =
        spawn_worker_with_channel(worker_path, &[], worker_channel).expect("spawn session worker");

    read_worker_hello(&mut supervisor).expect("worker bootstrap handshake");

    // The worker now requires an account and VT before entering the PAM
    // lifecycle. This bootstrap-only invocation intentionally omits them;
    // the test verifies the handshake happens before argument validation.
    drop(supervisor);

    let exit_status = worker.wait().expect("reap session worker");
    assert_eq!(
        exit_status.code(),
        Some(1),
        "worker should reject the incomplete invocation: {exit_status:?}"
    );
}

#[test]
fn supervisor_keeps_worker_channel_open_after_approval() {
    let ready = SessionReady {
        uid: 1000,
        session_id: "c7".into(),
        runtime_dir: "/run/user/1000".into(),
        seat: Some("seat0".into()),
        vt_number: Some(2),
    };
    let mut frame = Vec::new();
    write_session_ready(&mut frame, &ready).unwrap();
    let escaped = frame
        .iter()
        .map(|byte| format!("\\{:03o}", byte))
        .collect::<String>();

    // Simulate a short desktop session. EOF or data on the channel after
    // approval ends the read immediately. A timeout means it remained open.
    let script = format!(
        r#"printf 'BUBWORK1{escaped}' >&3
approval=$(dd bs=1 count=8 <&3 2>/dev/null)
[ "$approval" = BUBOKAY1 ] || exit 3
timeout 0.25s dd bs=1 count=1 <&3 >/dev/null 2>&1
[ "$?" -eq 124 ] || exit 4"#,
    );
    let deadline = Duration::from_secs(5);
    let mut worker = SessionWorker::start(
        OsStr::new("/bin/sh"),
        &["-c".into(), script.into()],
        deadline,
    )
    .expect("start test worker");
    let worker_pid = worker.id() as u32;
    let trusted = ResolvedLogindSession {
        identity: SessionIdentity {
            uid: ready.uid,
            session_id: ready.session_id,
            runtime_dir: ready.runtime_dir,
            seat: ready.seat,
            vt_number: ready.vt_number,
        },
        scope: "session-c7.scope".into(),
    };

    let status = supervise_session(
        &mut worker,
        deadline,
        deadline,
        |pid| {
            assert_eq!(pid, worker_pid);
            Ok(trusted)
        },
        |_, _| Ok(|_| Ok(())),
        |scope, _| {
            assert_eq!(scope, "session-c7.scope");
            Ok(())
        },
    )
    .expect("complete supervised session");
    assert_eq!(
        status, 0,
        "the worker lost its supervisor during the session"
    );
}
