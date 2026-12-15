EXECUTABLE_NAME := krsh
PROGRAM_NAME := kryshell


.PHONY: debug release install remove clean

# --------------------------------------------------
# Windows / MSVC
# --------------------------------------------------

ifeq ($(OS),Windows_NT)

debug:
	@echo Building in Debug mode...
	@cargo build
	@echo Build complete! Copying to project root...
	@powershell -NoProfile -Command "Copy-Item 'target/debug/$(EXECUTABLE_NAME).exe' './$(EXECUTABLE_NAME).exe' -Force"
	@echo Done!

release:
	@echo Building in Release mode...
	@cargo build --release
	@echo Build complete! Copying to project root...
	@powershell -NoProfile -Command "Copy-Item 'target/release/$(EXECUTABLE_NAME).exe' './$(EXECUTABLE_NAME).exe' -Force"
	@echo Done!

run: debug
	./$(EXECUTABLE_NAME).exe

install: release
	@echo Copying exe to Program Files...
	@powershell -NoProfile -Command "New-Item -ItemType Directory -Force 'C:\Program Files\$(PROGRAM_NAME)' | Out-Null; Copy-Item './$(EXECUTABLE_NAME).exe' 'C:\Program Files\$(PROGRAM_NAME)\$(EXECUTABLE_NAME).exe' -Force"
	@echo Done! Creating environment variable...
	@powershell -NoProfile -Command "$$path = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($$path -notlike '*C:\Program Files\$(PROGRAM_NAME)*') { [Environment]::SetEnvironmentVariable('Path', $$path + ';C:\Program Files\$(PROGRAM_NAME)', 'Machine') }"
	@echo Done!

remove:
	@echo Removing exe from Program Files...
	@powershell -NoProfile -Command "Remove-Item -Recurse -Force 'C:\Program Files\$(PROGRAM_NAME)' -ErrorAction SilentlyContinue"
	@echo Done! Removing environment variable...
	@powershell -NoProfile -Command "$$path = [Environment]::GetEnvironmentVariable('Path', 'Machine'); $$entry = 'C:\Program Files\$(PROGRAM_NAME)'; $$entries = $$path -split ';' | Where-Object { $$_ -and $$_ -ne $$entry }; [Environment]::SetEnvironmentVariable('Path', ($$entries -join ';'), 'Machine')"
	@echo Done!

clean:
	@echo Cleaning build artifacts...
	@cargo clean
	@echo Removing exe from project root...
	@powershell -NoProfile -Command "Remove-Item -Force './$(EXECUTABLE_NAME).exe' -ErrorAction SilentlyContinue; Remove-Item -Force './$(EXECUTABLE_NAME)' -ErrorAction SilentlyContinue; exit 0"
	@echo Done!

# --------------------------------------------------
# Linux / macOS
# --------------------------------------------------

else

debug:
	@echo Building in Debug mode...
	@cargo build
	@echo Build complete! Copying to project root...
	@cp "target/debug/$(EXECUTABLE_NAME)" "./$(EXECUTABLE_NAME)"
	@echo Done!

release:
	@echo Building in Release mode...
	@cargo build --release
	@echo Build complete! Copying to project root...
	@cp "target/release/$(EXECUTABLE_NAME)" "./$(EXECUTABLE_NAME)"
	@echo Done!

run: debug
	./$(EXECUTABLE_NAME)

install: release
	@if [ "$$(uname -s)" = "Darwin" ]; then \
		echo Copying binary to /usr/local/bin...; \
		sudo cp "./$(EXECUTABLE_NAME)" "/usr/local/bin/$(EXECUTABLE_NAME)"; \
	elif [ "$$(uname -s)" = "Linux" ]; then \
		echo Copying binary to /usr/bin...; \
		sudo cp "./$(EXECUTABLE_NAME)" "/usr/bin/$(EXECUTABLE_NAME)"; \
	else \
		echo Unsupported operating system; \
		exit 1; \
	fi
	@echo Done!

remove:
	@if [ "$$(uname -s)" = "Darwin" ]; then \
		echo Removing binary from /usr/local/bin...; \
		sudo rm -f "/usr/local/bin/$(EXECUTABLE_NAME)"; \
	elif [ "$$(uname -s)" = "Linux" ]; then \
		echo Removing binary from /usr/bin...; \
		sudo rm -f "/usr/bin/$(EXECUTABLE_NAME)"; \
	else \
		echo Unsupported operating system; \
		exit 1; \
	fi
	@echo Done!

clean:
	@echo Cleaning build artifacts...
	@cargo clean
	@echo Removing binary from project root...
	@rm -f "./$(EXECUTABLE_NAME)"
	@rm -f "./$(EXECUTABLE_NAME).exe"
	@echo Done!

endif
