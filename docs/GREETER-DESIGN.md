# BubbleGreeter

BubbleGreeter is BubbleSession's graphical login screen. It uses the native
DRM backend on a dedicated, active virtual terminal. See
[the Debian VM setup](../packaging/README.md#run-the-graphical-login-in-a-debian-vm)
for how to install and launch it.

## Process and credential boundaries

- The root supervisor starts outside the user's session scope. Its
  configuration selects the VT and explicitly lists eligible accounts.
- A short-lived root helper opens the separate `bubblewm-greeter` PAM service
  to register the locked `bubble-greeter` system account with logind.
  BubbleGreeter runs under that account and uses libseat to acquire the
  display and input devices. It exposes no Wayland or desktop IPC socket.
- BubbleGreeter sends the selected username through an inherited anonymous
  pipe. The supervisor reads at most one bounded account identifier and
  checks it against the configured list. A second anonymous pipe carries
  the password directly from the screen to the PAM worker. The supervisor
  hands off its read descriptor without reading or buffering the password.
- The screen masks input and clears its bounded password buffer after
  submission. The process disables core dumps. The credential travels only
  in the inherited pipe and is absent from arguments, environment, and logs.

## Handoff and logout

On submission, the greeter exits and its helper closes the seat session.
The supervisor then invokes the fixed `bubblewm-session run` command on the
same VT. The worker authenticates the selected user with the normal
`bubblewm` PAM service. The supervisor verifies logind metadata before
the worker launches BubbleWM with the authenticated user's rights.

Failed attempts apply a retry delay and return to the screen with a generic
error. On normal logout the worker closes PAM, and the supervisor finishes
cleaning up the user scope before opening a fresh greeter. Logout is available
in the desktop menu and through **Super+Shift+Escape**.

The initial scope is one VT on a systemd-logind system. The opt-in systemd
unit starts the supervisor at graphical boot. When an idle greeter loses its
supervisor, it notices the closed password pipe and exits. Recovery from a
supervisor crash during an active desktop session, multi-seat operation and
additional distribution profiles need separate validation.
