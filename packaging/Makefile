# BubbleWM staged installation.
#
# Build with:  make -f packaging/Makefile
# Stage with:  make -f packaging/Makefile install DESTDIR=/tmp/bubblewm-root
#
# The package builder must own the staged files as root:root when producing a
# system package. bubblewm-session is intentionally NOT setuid: it must only
# be started by a privileged system supervisor.

CARGO ?= cargo
BINARY_DIR ?= target/release
PREFIX ?= /usr
BINDIR ?= $(PREFIX)/bin
LIBEXECDIR ?= $(PREFIX)/libexec
SYSTEMDUNITDIR ?= $(PREFIX)/lib/systemd/system
SYSCONFDIR ?= /etc
PAMDIR ?= $(SYSCONFDIR)/pam.d
DESTDIR ?=

.PHONY: all install stage install-pam clean

all:
	$(CARGO) build --locked --release --bin bubblewm --bin bubblewm-session --bin bubblewm-session-worker --bin bubblewm-greeter --bin bubblewm-config

install: all
	$(MAKE) -f packaging/Makefile stage

stage:
	@test -n "$(DESTDIR)" || test ! -e "$(PAMDIR)/bubblewm" || { echo "Refusing to overwrite $(PAMDIR)/bubblewm; use a reviewed package upgrade or install-pam after manual review" >&2; exit 1; }
	@test -n "$(DESTDIR)" || test ! -e "$(PAMDIR)/bubblewm-greeter" || { echo "Refusing to overwrite $(PAMDIR)/bubblewm-greeter" >&2; exit 1; }
	install -D -m 0755 $(BINARY_DIR)/bubblewm "$(DESTDIR)$(BINDIR)/bubblewm"
	install -D -m 0755 $(BINARY_DIR)/bubblewm-session "$(DESTDIR)$(BINDIR)/bubblewm-session"
	install -D -m 0755 $(BINARY_DIR)/bubblewm-session-worker "$(DESTDIR)$(LIBEXECDIR)/bubblewm-session-worker"
	install -D -m 0755 $(BINARY_DIR)/bubblewm-greeter "$(DESTDIR)$(LIBEXECDIR)/bubblewm-greeter"
	install -D -m 0755 $(BINARY_DIR)/bubblewm-config "$(DESTDIR)$(BINDIR)/bubblewm-config"
	install -D -m 0755 bubble-settings/main.py "$(DESTDIR)$(LIBEXECDIR)/bubble-settings/main.py"
	install -D -m 0644 bubble-settings/preview.py "$(DESTDIR)$(LIBEXECDIR)/bubble-settings/preview.py"
	ln -sfn "$(LIBEXECDIR)/bubble-settings/main.py" "$(DESTDIR)$(BINDIR)/bubble-settings"
	install -D -m 0644 bubble-settings/io.github.ruraam.BubbleSettings.desktop "$(DESTDIR)$(PREFIX)/share/applications/io.github.ruraam.BubbleSettings.desktop"
	install -D -m 0644 packaging/session.toml "$(DESTDIR)$(SYSCONFDIR)/bubblewm/session.toml"
	install -D -m 0644 packaging/pam/bubblewm.debian "$(DESTDIR)$(PAMDIR)/bubblewm"
	install -D -m 0644 packaging/pam/bubblewm-greeter.debian "$(DESTDIR)$(PAMDIR)/bubblewm-greeter"
	install -D -m 0644 packaging/systemd/bubblewm-session@.service "$(DESTDIR)$(SYSTEMDUNITDIR)/bubblewm-session@.service"

# For a live host only: install the reviewed Debian PAM profile without
# replacing an administrator-managed service. Package builders should use
# DESTDIR with the normal install target instead.
install-pam:
	@test -n "$(DESTDIR)" || { \
		test ! -e "$(PAMDIR)/bubblewm" || { echo "Refusing to overwrite $(PAMDIR)/bubblewm" >&2; exit 1; }; \
	}
	install -D -m 0644 packaging/pam/bubblewm.debian "$(DESTDIR)$(PAMDIR)/bubblewm"

clean:
	$(CARGO) clean
