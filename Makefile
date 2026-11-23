# vpaper - rice your apps with your wallpaper's colors
#
#   make                       build (with the GTK 4 window if GTK 4 is there to build against)
#   make tui                   build without the window: no GTK needed
#   make gui                   build with the window (needs GTK 4's development files)
#   make install               install for your user  (~/.local)
#   sudo make install          install system-wide    (/usr)

CARGO   ?= cargo
BIN     := vpaper
TARGET  := target/release/$(BIN)

ifeq ($(shell id -u),0)
PREFIX  ?= /usr
else
PREFIX  ?= $(HOME)/.local
endif
BINDIR  ?= $(PREFIX)/bin

# Under sudo, compile as the user who ran sudo: target/ stays theirs and
# their Rust toolchain (e.g. rustup's ~/.cargo/bin) is the one used.
ifneq ($(SUDO_USER),)
SUDO_HOME := $(shell getent passwd $(SUDO_USER) | cut -d: -f6)
AS_USER   := sudo -u $(SUDO_USER) env HOME=$(SUDO_HOME) PATH=$(SUDO_HOME)/.cargo/bin:$(PATH)
endif

# the window, if GTK 4 can be built against (GUI=0 or GUI=1 to decide yourself)
GUI ?= $(shell pkg-config --exists gtk4 2>/dev/null && echo 1 || echo 0)
ifeq ($(GUI),1)
FEATURES := --features gui
endif

.PHONY: all build tui gui run test install uninstall dist clean help

all: build

build: ## Build an optimized binary (with the window if GTK 4 is there)
ifneq ($(SUDO_USER),)
	@if [ -d target ]; then chown -R $(SUDO_USER): target; fi
endif
	@if [ "$(GUI)" = 1 ]; then echo "building with the GTK 4 window"; else echo "building the terminal version (no GTK 4 found: install libgtk-4-dev, or gtk4 on Arch, for the window)"; fi
	$(AS_USER) $(CARGO) build --release $(FEATURES)

tui: ## Build without the GTK window (no GTK needed)
	$(MAKE) build GUI=0

gui: ## Build with the GTK 4 window
	$(MAKE) build GUI=1

run: ## Build and run (pass options with ARGS="--tui -b material")
	$(CARGO) run --release $(FEATURES) -- $(ARGS)

test: ## Run unit tests
	$(CARGO) test $(FEATURES)

install: build ## Install the binary (sudo: /usr, else ~/.local)
	install -Dm755 $(TARGET) $(DESTDIR)$(BINDIR)/$(BIN)
	@echo "installed $(DESTDIR)$(BINDIR)/$(BIN)"

uninstall: ## Remove the binary (keeps your backups in ~/.local/share/vpaper)
	rm -f $(DESTDIR)$(BINDIR)/$(BIN)

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
DIST    := vpaper-$(VERSION)-$(shell uname -m)-linux

dist: ## Make release tarballs (with and without the window) in target/
	$(MAKE) build GUI=1
	rm -rf target/$(DIST) && mkdir -p target/$(DIST)
	install -m755 $(TARGET) target/$(DIST)/vpaper && strip target/$(DIST)/vpaper
	install -m644 README.md target/$(DIST)/
	tar -C target -czf target/$(DIST).tar.gz $(DIST)
	$(MAKE) build GUI=0
	rm -rf target/$(DIST)-tui && mkdir -p target/$(DIST)-tui
	install -m755 $(TARGET) target/$(DIST)-tui/vpaper && strip target/$(DIST)-tui/vpaper
	install -m644 README.md target/$(DIST)-tui/
	tar -C target -czf target/$(DIST)-tui.tar.gz $(DIST)-tui
	cd target && sha256sum $(DIST).tar.gz > $(DIST).tar.gz.sha256 && sha256sum $(DIST)-tui.tar.gz > $(DIST)-tui.tar.gz.sha256
	@echo "made target/$(DIST).tar.gz and target/$(DIST)-tui.tar.gz"

clean: ## Remove build artifacts
ifneq ($(SUDO_USER),)
	rm -rf target
else
	$(CARGO) clean
endif

help: ## Show this help
	@grep -E '^[a-z]+:.*## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "} {printf "  \033[36m%-10s\033[0m %s\n", $$1, $$2}'
