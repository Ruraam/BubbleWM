/* LD_PRELOAD hooks, used only by the VM wrappers to pause at real lifecycle boundaries. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <libseat.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

static int mode_is(const char *name)
{
    const char *mode = getenv("BUBBLEWM_VM_PAUSE");
    return mode != NULL && strcmp(mode, name) == 0;
}

int listen(int fd, int backlog)
{
    int (*real_listen)(int, int) = dlsym(RTLD_NEXT, "listen");
    int status = real_listen(fd, backlog);
    struct sockaddr_un address = {0};
    socklen_t size = sizeof(address);
    if (status == 0 && mode_is("compositor-start") &&
        getsockname(fd, (struct sockaddr *)&address, &size) == 0 &&
        address.sun_family == AF_UNIX && strstr(address.sun_path, "/bubblewm/control.sock")) {
        fprintf(stderr, "bubblewm-vm-startup-pause: IPC socket listening (pid=%ld)\n", (long)getpid());
        sleep(25);
    }
    return status;
}

int unlink(const char *path)
{
    int (*real_unlink)(const char *) = dlsym(RTLD_NEXT, "unlink");
    const char *runtime = getenv("XDG_RUNTIME_DIR");
    char armed[sizeof(((struct sockaddr_un *)0)->sun_path) + 40];
    if (mode_is("compositor-stop") && runtime && strstr(path, "/bubblewm/control.sock") &&
        snprintf(armed, sizeof(armed), "%s/bubblewm-vm-stop-armed", runtime) < (int)sizeof(armed) &&
        access(armed, F_OK) == 0) {
        fprintf(stderr, "bubblewm-vm-shutdown-pause: holding compositor before unlink of %s (pid=%ld)\n", path, (long)getpid());
        sleep(25);
    }
    return real_unlink(path);
}

struct libseat *libseat_open_seat(const struct libseat_seat_listener *listener, void *data)
{
    struct libseat *(*real_open)(const struct libseat_seat_listener *, void *) =
        dlsym(RTLD_NEXT, "libseat_open_seat");
    struct libseat *seat = real_open(listener, data);
    if (seat && mode_is("greeter-start")) {
        fprintf(stderr, "bubblewm-vm-greeter-start-pause: libseat open returned (pid=%ld)\n", (long)getpid());
        sleep(25);
    }
    return seat;
}

int libseat_close_seat(struct libseat *seat)
{
    int (*real_close)(struct libseat *) = dlsym(RTLD_NEXT, "libseat_close_seat");
    if (mode_is("greeter-stop") &&
        access("/run/bubblewm-vm-greeter-stop-reset/armed", F_OK) == 0) {
        fprintf(stderr, "bubblewm-vm-greeter-stop-pause: holding greeter before libseat close (pid=%ld)\n", (long)getpid());
        sleep(25);
    }
    return real_close(seat);
}
