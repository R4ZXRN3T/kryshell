<div align="center">

<img src="assets/kryshell.svg" alt="kryshell logo" width="256">

# kryshell

**A cross-platform shell with Bash syntax, smart completions and a POSIX mode.**

[![Release](https://img.shields.io/github/v/release/R4ZXRN3T/kryshell?include_prereleases&sort=semver)](https://github.com/R4ZXRN3T/kryshell/releases)
[![AUR version](https://img.shields.io/aur/version/kryshell?logo=archlinux&label=AUR)](https://aur.archlinux.org/packages/kryshell)
[![AUR bin version](https://img.shields.io/aur/version/kryshell-bin?logo=archlinux&label=AUR%20bin)](https://aur.archlinux.org/packages/kryshell-bin)
[![License](https://img.shields.io/github/license/R4ZXRN3T/kryshell)](LICENSE)
<br>
[![Rust](https://img.shields.io/badge/rust-2024_edition-orange?logo=rust)](https://www.rust-lang.org/)
[![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-blue)](#installation)
[![Last commit](https://img.shields.io/github/last-commit/R4ZXRN3T/kryshell)](https://github.com/R4ZXRN3T/kryshell/commits/main)
[![Stars](https://img.shields.io/github/stars/R4ZXRN3T/kryshell?style=flat)](https://github.com/R4ZXRN3T/kryshell/stargazers)

</div>

# What is this?

kryshell is a cross-platform shell for Linux, macOS, Windows and many more operating systems.
It's main goal is to allow unix command syntax on Windows and provide a clean shell with features to make the user
experience as fluid and comfortable as possible. It has full bash support and can also run in a POSIX mode to be as
POSIX-compliant as possible.

## Features

- Intelligent suggestions for commands, paths and much more as you type
- Tab completion for over 1000 commands, provided by Carapace
- A full Bash parser included, provided by brush (-core, -parser, -builtins)
- A POSIX mode (`krsh --posix`, or run as `sh`, or with `POSIXLY_CORRECT` set) that sticks to POSIX `sh` syntax and
  builtins
- Native integration for both BusyBox and ms-coreutils on Windows, allowing the use of most Unix coreutils on Windows and embedded systems
- Direct support for starship prompt, more prompts may follow in the future
- Reactive and customizable syntax highlighting
- Detailed command history
- Many customization options
- No necessary runtime dependencies

# Installation

## Prebuilt Packages

You can get prebuilt packages directly from [GitHub releases](https://github.com/R4ZXRN3T/kryshell/releases/latest).
Download the zip, unpack it and put it into a location accessible via PATH.
You can also add the binary to `/etc/shells` on Linux or macOS to have it available as a shell.

A Windows installer and macOS `.app` is not available yet, but may be in the future.

If you use an arch derivative, the package is available in the AUR. To install it, just run

```bash
yay -S kryshell
```
for the source version and
```bash
yay -S kryshell-bin
```
for the prebuilt one (replace yay for the aur manager you use).

## Building from source

### Build Dependencies

- [Git](https://git-scm.com/) - For cloning the repo
- [Rust toolchain](https://rust-lang.org/) - for building the project itself
- A C linker - Rust still needs a C linker. You can use [GCC](https://gcc.gnu.org/)/[Clang](https://clang.llvm.org/) on Linux and macOS, [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/#acc-2-btn) on Windows
- [GNU Make](https://www.gnu.org/software/make/) to run the build scripts. (Optional, alternative [below](#without-make))

Quickly install dependencies:
Arch Linux:
```bash
sudo pacman -S git rustup gcc make --needed --noconfirm
```
Windows (from elevated shell, using [Chocolatey](https://chocolatey.org/)):
```powershell
choco install git rust visualstudio2026buildtools make -y
```

### Build With Make

First, clone the repo:

```bash
git clone https://github.com/R4ZXRN3T/kryshell.git
```

Enter the repo:

```bash
cd kryshell
```

Run `make`:

```bash
make install
```

If you don't want to install the package yet, use

```bash
make release
```

to just build the binary into project root.

### Without Make

Clone the repo and enter it as above.

Then, build with cargo:

```bash
cargo build --release
```

Now, the final binary can be found in `target/release/`

This can then be installed into a directory on your PATH, optionally add it to `/etc/shells` for further integration.

# Contributing

Pull requests and issues are always welcome.

You can run an unoptimized debug build with
```bash
make debug
```
You can also directly run it with
```bash
make run
```
Cleaning the build directory and removing the executable from project root is done via
```bash
make clean
```

Source code structure:

```
.
├── assets
│   └── kryshell.svg
├── scripts
│   ├── check-elevation.ps1
│   ├── check-elevation.sh
│   ├── install.ps1
│   └── install.sh
├── src
│   ├── builtins
│   │   ├── mod.rs
│   │   ├── clear.rs
│   │   └── shopt.rs
│   ├── completion
│   │   ├── mod.rs
│   │   ├── carapace.rs
│   │   ├── commands.rs
│   │   ├── completer.rs
│   │   ├── fuzzy.rs
│   │   ├── hinter.rs
│   │   ├── menu.rs
│   │   ├── paths.rs
│   │   └── words.rs
│   ├── files
│   │   ├── mod.rs
│   │   ├── config.rs
│   │   ├── file_utils.rs
│   │   ├── history.rs
│   │   └── paths.rs
│   ├── highlight
│   │   ├── mod.rs
│   │   ├── lexer.rs
│   │   └── theme.rs
│   ├── main.rs
│   ├── alias.rs
│   ├── cursor.rs
│   ├── editing.rs
│   ├── files
│   ├── paste.rs
│   ├── posix.rs
│   ├── prompt.rs
│   ├── repl.rs
│   ├── shell.rs
│   ├── source.rs
│   ├── terminal.rs
│   ├── utils.rs
│   └── wrappers.rs
├── .editorconfig
├── .gitattributes
├── .gitignore
├── Cargo.lock
├── Cargo.toml
├── LICENSE
├── Makefile
├── README.md
└── rustfmt.toml
```

# License

This project is licensed under the GPL v3 license. See [LICENSE](LICENSE) for further details.
