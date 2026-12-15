PROGRAM := krsh

.PHONY: debug release install remove clean

# --------------------------------------------------
# Windows / MSVC
# --------------------------------------------------

ifeq ($(OS),Windows_NT)

debug:
	@echo Building in Debug mode...
	@cargo build
	@echo Build complete! Copying to project root...
	@powershell -NoProfile -Command "Copy-Item 'target/debug/$(PROGRAM).exe' './$(PROGRAM).exe' -Force"
	@echo Done!

release:
	@echo Building in Release mode...
	@cargo build --release
	@echo Build complete! Copying to project root...
	@powershell -NoProfile -Command "Copy-Item 'target/release/$(PROGRAM).exe' './$(PROGRAM).exe' -Force"
	@echo Done!

run: debug
	./$(PROGRAM).exe

install: release
	@echo Copying exe to Program Files...
	@powershell -NoProfile -Command "New-Item -ItemType Directory -Force 'C:\Program Files\$(PROGRAM)' | Out-Null; Copy-Item './$(PROGRAM).exe' 'C:\Program Files\$(PROGRAM)\$(PROGRAM).exe' -Force"
	@echo Done! Creating environment variable...
	@powershell -NoProfile -Command "$$path = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($$path -notlike '*C:\Program Files\$(PROGRAM)*') { [Environment]::SetEnvironmentVariable('Path', $$path + ';C:\Program Files\$(PROGRAM)', 'Machine') }"
	@echo Done!

remove:
	@echo Removing exe from Program Files...
	@powershell -NoProfile -Command "Remove-Item -Recurse -Force 'C:\Program Files\$(PROGRAM)' -ErrorAction SilentlyContinue"
	@echo Done! Removing environment variable...
	@powershell -NoProfile -Command "$$path = [Environment]::GetEnvironmentVariable('Path', 'Machine'); $$entry = 'C:\Program Files\$(PROGRAM)'; $$entries = $$path -split ';' | Where-Object { $$_ -and $$_ -ne $$entry }; [Environment]::SetEnvironmentVariable('Path', ($$entries -join ';'), 'Machine')"
	@echo Done!

clean:
	@echo Cleaning build artifacts...
	@cargo clean
	@echo Removing exe from project root...
	@powershell -NoProfile -Command "Remove-Item -Force './$(PROGRAM).exe' -ErrorAction SilentlyContinue; Remove-Item -Force './$(PROGRAM)' -ErrorAction SilentlyContinue; exit 0"
	@echo Done!

# --------------------------------------------------
# Linux / macOS
# --------------------------------------------------

else

debug:
	@echo Building in Debug mode...
	@cargo build
	@echo Build complete! Copying to project root...
	@cp "target/debug/$(PROGRAM)" "./$(PROGRAM)"
	@echo Done!

release:
	@echo Building in Release mode...
	@cargo build --release
	@echo Build complete! Copying to project root...
	@cp "target/release/$(PROGRAM)" "./$(PROGRAM)"
	@echo Done!

run: debug
	./$(PROGRAM)

install: release
	@if [ "$$(uname -s)" = "Darwin" ]; then \
		echo Copying binary to /usr/local/bin...; \
		sudo cp "./$(PROGRAM)" "/usr/local/bin/$(PROGRAM)"; \
	elif [ "$$(uname -s)" = "Linux" ]; then \
		echo Copying binary to /usr/bin...; \
		sudo cp "./$(PROGRAM)" "/usr/bin/$(PROGRAM)"; \
	else \
		echo Unsupported operating system; \
		exit 1; \
	fi
	@echo Done!

remove:
	@if [ "$$(uname -s)" = "Darwin" ]; then \
		echo Removing binary from /usr/local/bin...; \
		sudo rm -f "/usr/local/bin/$(PROGRAM)"; \
	elif [ "$$(uname -s)" = "Linux" ]; then \
		echo Removing binary from /usr/bin...; \
		sudo rm -f "/usr/bin/$(PROGRAM)"; \
	else \
		echo Unsupported operating system; \
		exit 1; \
	fi
	@echo Done!

clean:
	@echo Cleaning build artifacts...
	@cargo clean
	@echo Removing binary from project root...
	@rm -f "./$(PROGRAM)"
	@rm -f "./$(PROGRAM).exe"
	@echo Done!

endif
