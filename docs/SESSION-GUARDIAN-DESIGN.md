# Session guardian design

## Decision

`bubblewm-session` starts a privileged guardian in a transient
`bubblewm-guardian-<worker-pid>.service` before approving the worker. The
guardian runs in its own systemd cgroup, outside the greeter service and the
logind user-session scope. It watches a private Unix socket owned by the
login supervisor.

A worker-side socket monitor is still required: it provides prompt PAM
cleanup and process-group termination. It is not the crash-recovery authority,
because a worker cannot reliably stop its own logind scope.

## Trust and ownership

- The supervisor remains the only component that resolves logind identity and
  chooses the scope to clean up.
- The guardian accepts a scope only over its private inherited control channel,
  after the supervisor has independently resolved and validated it.
- The guardian validates the scope syntax again. It never accepts a scope name
  from argv, the worker, an environment variable, or a user-facing request.
- The guardian runs as root and must remain outside the target
  `session-*.scope`. It must not inherit the worker's PAM handle, password
  descriptor, worker control socket, or arbitrary greeter descriptors.
- The worker continues to own PAM. Neither the supervisor nor guardian closes
  the worker's PAM session on its behalf.

## Arm and shutdown protocol

1. The supervisor starts the worker and receives its bounded metadata frame.
   It resolves the worker PID through libsystemd and verifies the exact
   `SessionIdentity` match.
2. Before sending approval, the supervisor opens a Linux pidfd for that exact
   worker process, atomically records the verified scope, worker PID and UID
   on the root-owned VT recovery path, and starts the guardian through
   `systemd-run --pipe`. It
   passes a private Unix socket and a duplicate of its per-VT lock file. The
   pidfd is transferred with `SCM_RIGHTS`.
3. The supervisor sends one bounded arm message containing only the validated
   logind scope name. The guardian validates the message and scope, retains
   the pidfd, matches the scope against the recovery record, and acknowledges
   that it is armed.
4. Only after the guardian's acknowledgement does the supervisor send
   `BUBOKAY1` to the worker. Thus the compositor cannot start without an
   armed crash-recovery path.
5. On ordinary logout, the worker terminates its managed process group, closes
   PAM, and exits. The supervisor reaps it, stops the retained logind scope,
   confirms that the scope is inactive, then sends an explicit normal-complete
   message to the guardian. The guardian runs the socket cleanup helper,
   clears the pending marker, and exits.
6. If the PAM worker is killed by a signal, the supervisor reaps it and sends
   a worker-crash message. The guardian checks the worker pidfd, stops the
   remaining scope, then runs socket cleanup before clearing the marker.
   A worker killed abruptly cannot call `pam_close_session`.
7. If the supervisor disappears without sending a completion message, the
   guardian observes EOF/hangup. It waits on the worker pidfd for a bounded
   PAM-cleanup grace period. Once the worker exits, it stops the validated
   logind scope and waits for `ActiveState=inactive` before running the same
   socket cleanup helper and clearing the marker.
8. If the worker is still alive after the ten-second grace period, the
   guardian logs the timeout and sends `SIGKILL` using the worker's pidfd.
   It then stops the scope. A worker terminated this way cannot complete
   `pam_close_session`.

The guardian uses the same bounded scope-stop operation as the supervisor.
An inactive scope satisfies cleanup. After a failed stop attempt, the guardian
keeps the VT lock and pending marker and retries after two seconds. Successive
failures double the retry delay up to 30 seconds. A successful retry or an
independently stopped scope lets the guardian finish socket cleanup and clear
the marker.

## Failure handling and race rules

- Guardian startup, pidfd creation/transfer, arm acknowledgement, or protocol
  validation failure is fail-closed: do not approve the worker; close its
  control channel and let its pre-compositor PAM cleanup path run.
- The guardian must not stop the scope while the worker is still expected to
  close PAM, except after the explicit bounded emergency deadline.
- The normal-completion message is sent only after the supervisor has confirmed
  the scope inactive. If the supervisor crashes between scope stop and that
  message, the guardian repeats the idempotent inactive check.
- Both processes hold the same exclusive `flock` on
  `/run/bubblewm/ttyN.lock`. Before launching BubbleGreeter, `serve` waits
  for the lock and checks the pending record. If the guardian died, the new
  lock owner uses `/run/bubblewm/ttyN.pending` to resume cleanup. It retains
  the lock until the scope is inactive and socket cleanup completes, then
  clears the marker and removes the record. PID 1 manages the guardian and
  collects its transient unit after it exits.
- The login supervisor starts in its own process group. The PAM worker
  inherits that group, so a hangup on the service's foreground VT does not
  interrupt PAM cleanup when the main service process dies.
- The guardian must use a bounded systemd client invocation, no shell, a
  minimal environment, and the same strict scope-name validation as the
  supervisor.
- The guardian must close all unrelated file descriptors and must not share
  the worker's control socket. The only transferred process handle is the
  worker pidfd.
- The socket cleanup helper runs under the UID and primary group of the
  session user. The guardian takes the UID from the independently resolved
  logind identity and gives the helper a bounded time to finish.

## Limits and validation

This implementation requires systemd and Linux pidfd support. Scope recovery
needs a working system manager. If the guardian dies, the supervisor can
resume from the root-owned recovery record once it acquires the VT lock.
A legacy marker without the matching record still blocks the greeter.

The graphical Debian 13 VM tests used `KillUserProcesses=no` and sent
`SIGKILL` to the PAM worker, the per-login supervisor, and the main process
of `bubblewm-session@2.service` in separate runs. The guardian stopped the
logind scope, including a child in a separate process group, before
BubbleGreeter returned and accepted another login. The worker crash test also
confirmed that the old socket files were removed while the user runtime
directory stayed active.

For the emergency path, a debugger held the PAM worker stopped while the
per-login supervisor was killed. In the Debian VM, the guardian forced
the worker to exit after 10 seconds. The scope became inactive, the socket
files were removed, and a new login from BubbleGreeter answered both
Wayland and IPC requests.

A separate Debian VM test killed the guardian with `SIGKILL` while systemd
stop requests for the scope were failing. The supervisor took the VT lock
and resumed from the saved record. BubbleGreeter stayed absent during the
outage and came back once the supervisor had stopped the scope and removed
the old sockets. Login and logout then succeeded.

In a second run, the test also killed the main BubbleSession process after
it had taken over cleanup. Systemd automatically restarted the service.
The new process read the same pending record and held the VT while the
stop fault remained active. After the fault was lifted, the new process
stopped the scope and removed the stale sockets before launching
BubbleGreeter. Login and normal logout both succeeded.

A hard-reset test kept the scope active and the guardian retrying until
QEMU reset the Debian VM. At the next boot, the old scope, residual
process, socket files and `/run` recovery record were gone. BubbleSession
started automatically, and BubbleGreeter accepted a new login followed
by a normal logout.

In another hard-reset test, QEMU reset the guest while the Wayland desktop
was active with a Foot window open and both socket listeners running. At the
next boot, BubbleGreeter appeared automatically. Before any new login,
the old session, scope, sockets, Wayland lock and recovery record were
absent. Reconnection and normal logout succeeded.

A third reset test paused the PAM worker inside `pam_open_session`, with
a test hook immediately after `pam_systemd`. The old logind scope was
active at reset, before the compositor launched or BubbleSession armed
its recovery record. The next boot started BubbleGreeter automatically.
The old scope and session were gone, and a new login and logout succeeded.

A fourth reset test paused the worker inside `pam_close_session`, before
`pam_systemd` released the session. The probe recreated abandoned socket
files after the compositor exited. At reset, the scope, stale sockets,
Wayland lock and pending recovery record were still present. They were
absent when BubbleGreeter appeared at the next boot. Reconnection and
normal logout succeeded.

Another reset test paused the actual compositor immediately after its IPC
socket began listening. The Wayland socket and logind scope were active,
and the compositor had yet to report readiness. At the next boot,
BubbleGreeter started automatically and the old scope, sockets, Wayland
lock and recovery record were absent. A new login and normal logout
succeeded with the regular compositor.

The shutdown reset test requested logout through the compositor and paused
it just before it unlinked its IPC socket. The Wayland and IPC socket files,
Wayland lock and logind scope were still present when QEMU reset the guest.
BubbleGreeter started automatically with the old state gone. A fresh login
and normal logout succeeded.

The post-logout greeter reset test paused BubbleGreeter after it opened the
seat with libseat and before it reported readiness. The previous desktop
scope and sockets had already been cleaned by that point. After the hard
reset, BubbleGreeter started automatically, the old state was still absent,
and a new login and logout succeeded.

The greeter shutdown reset test submitted a login and paused BubbleGreeter
just before it closed the seat with libseat. At reset, the greeter scope
was active and the desktop PAM worker had yet to start. At the next boot,
BubbleGreeter started automatically in a new scope. The previous scope
and any Wayland or BubbleWM IPC socket paths were absent before sign-in.
The new desktop login and its normal logout succeeded.

The authentication reset test paused the worker in `pam_authenticate`.
The worker still belonged to the BubbleSession service cgroup and logind
had yet to create a desktop session or scope. After the QEMU hard reset,
BubbleGreeter came up automatically, accepted a fresh login, and returned
after a normal logout.
