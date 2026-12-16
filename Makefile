EXECUTABLE_NAME := krsh
PROGRAM_NAME := kryshell

# Building as root/administrator asks for confirmation first. Set ALLOW_ROOT=1 to skip.
# `make install` builds as the current user and only escalates for copying the binary:
#   Windows:       UAC prompt
#   Linux / macOS: first of doas, sudo, run0, pkexec (override with ESCALATE=<tool>)

.PHONY: debug release install remove clean run check-elevation

# --------------------------------------------------
# Windows
# --------------------------------------------------

ifeq ($(OS),Windows_NT)

PS := powershell -NoProfile -ExecutionPolicy Bypass

check-elevation:
	@$(PS) -File scripts/check-elevation.ps1

debug: check-elevation
	@echo Building in Debug mode...
	@cargo build
	@echo Build complete! Copying to project root...
	@$(PS) -Command "Copy-Item 'target/debug/$(EXECUTABLE_NAME).exe' './$(EXECUTABLE_NAME).exe' -Force"
	@echo Done!

release: check-elevation
	@echo Building in Release mode...
	@cargo build --release
	@echo Build complete! Copying to project root...
	@$(PS) -Command "Copy-Item 'target/release/$(EXECUTABLE_NAME).exe' './$(EXECUTABLE_NAME).exe' -Force"
	@echo Done!

run: debug
	./$(EXECUTABLE_NAME).exe

install: release
	@$(PS) -File scripts/install.ps1 -Executable $(EXECUTABLE_NAME) -Program $(PROGRAM_NAME) -Source "target/release/$(EXECUTABLE_NAME).exe"

remove:
	@$(PS) -File scripts/install.ps1 -Executable $(EXECUTABLE_NAME) -Program $(PROGRAM_NAME) -Uninstall

clean:
	@echo Cleaning build artifacts...
	@cargo clean
	@echo Removing exe from project root...
	@$(PS) -Command "Remove-Item -Force './$(EXECUTABLE_NAME).exe' -ErrorAction SilentlyContinue; Remove-Item -Force './$(EXECUTABLE_NAME)' -ErrorAction SilentlyContinue; exit 0"
	@echo Done!

# --------------------------------------------------
# Linux / macOS
# --------------------------------------------------

else

PREFIX ?= /usr/local
BINDIR := $(DESTDIR)$(PREFIX)/bin
# Register in /etc/shells (needed for chsh), except when staging into a DESTDIR.
REGISTER_SHELL := $(if $(DESTDIR),,--register-shell)

check-elevation:
	@sh scripts/check-elevation.sh

debug: check-elevation
	@echo Building in Debug mode...
	@cargo build
	@echo Build complete! Copying to project root...
	@cp "target/debug/$(EXECUTABLE_NAME)" "./$(EXECUTABLE_NAME)"
	@echo Done!

release: check-elevation
	@echo Building in Release mode...
	@cargo build --release
	@echo Build complete! Copying to project root...
	@cp "target/release/$(EXECUTABLE_NAME)" "./$(EXECUTABLE_NAME)"
	@echo Done!

run: debug
	./$(EXECUTABLE_NAME)

install: release
	@sh scripts/install.sh install "$(CURDIR)/target/release/$(EXECUTABLE_NAME)" "$(BINDIR)" $(REGISTER_SHELL)

remove:
	@sh scripts/install.sh uninstall "$(BINDIR)/$(EXECUTABLE_NAME)" $(REGISTER_SHELL)

clean:
	@echo Cleaning build artifacts...
	@cargo clean
	@echo Removing binary from project root...
	@rm -f "./$(EXECUTABLE_NAME)"
	@rm -f "./$(EXECUTABLE_NAME).exe"
	@echo Done!

endif
