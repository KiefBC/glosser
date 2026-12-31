# Building Glosser

Run commands from the repository root. Install stable Rust and Clippy or use the [Nix development shell](#nixos-and-wsl). The desktop binary requires the `gpui-ui` feature. A plain `cargo run` starts the CLI.

```sh
cargo run --locked --features gpui-ui --bin glosser
```

## Linux

For Debian 12 or Ubuntu 24.04, install the build dependencies and a Vulkan driver. If your hardware already uses a vendor driver, keep that driver.

```sh
sudo apt install build-essential pkg-config libssl-dev libfontconfig1-dev \
  libxkbcommon-x11-dev libx11-dev libwayland-dev desktop-file-utils \
  libvulkan1 mesa-vulkan-drivers fonts-dejavu-core xdg-utils
make verify CARGO_FLAGS=--locked
make linux-app linux-deb
```

`make linux-app` produces a tarball with `bin/glosser`, the launcher and its icon. Run the binary from the extracted folder, or copy the contents of `bin` and `share` into the matching directories under `~/.local` with `~/.local/bin` on your PATH. The launcher uses the application ID `app.glosser.desktop` followed by the standard `.desktop` suffix.

`make linux-deb` uses `dpkg-dev` to calculate the linked library requirements on the build system. Both packages go in `target/release`. Build distribution packages in a conventional Linux environment. A binary linked to the Nix store depends on that store.

The release workflow builds on Debian 12. The x86_64 archive needs glibc 2.35 or later, OpenSSL 3, libgcc, XCB, libxkbcommon with X11 support, Fontconfig, X11 and Wayland client libraries, Vulkan, CA certificates and a desktop browser. Use a current Vulkan driver. The tray uses StatusNotifierItem and notifications use the freedesktop notification service on the session bus. If the tray is unavailable you can still minimize the dashboard.

### NixOS and WSL

Glosser provides a flake for x86-64 and ARM64 Linux. The app and development shell share the Nixpkgs revision pinned in `flake.lock`.

| Command | What it does |
| --- | --- |
| `nix run .` | Build and launch Glosser. |
| `nix build` | Build the package and link the executable at `./result/bin/glosser`. |
| `nix develop` | Open a shell with Rust, Make, rustfmt, Clippy and the libraries used by GPUI. |
| `nix develop --command make verify CARGO_FLAGS=--locked` | Run the tests and Clippy in the development shell. |
| `nix flake check` | Validate the flake and build the package with its tests. |

If your Nix installation has flakes disabled, add `--extra-experimental-features 'nix-command flakes'` after `nix`. For example, run `nix --extra-experimental-features 'nix-command flakes' run .`.

The Linux GUI under WSL needs a display server such as WSLg and a Vulkan driver. Glosser prefers Wayland and switches to X11 when WSLg offers an older Wayland protocol. If no browser opens, use **Copy link** in Glosser and open the link in your Windows browser. To run Glosser as a Windows app, use the Windows ZIP or build it in Windows PowerShell.

## Windows

Install the Rust x64 MSVC toolchain and Visual Studio Build Tools with **Desktop development with C++** and the Windows SDK. Use PowerShell on Windows.

```powershell
.\packaging\windows\package.ps1 -Verify
```

The script finds the SDK shader compiler, runs tests and Clippy with `-Verify`, builds the release executable with its icon and version, then writes `target\release\Glosser-<version>-windows-x86_64.zip`. Use `-VerifyOnly` to stop after tests and Clippy. CI runs this check alongside a separate packaging job. For a custom SDK location, set `$env:GPUI_FXC_PATH` to the full path to `fxc.exe`. The user running the ZIP needs neither Rust nor the SDK.

The ZIP contains only `glosser.exe`. Test it in a writable folder with a disposable Windows profile. Launching a fresh copy can import data from `%LOCALAPPDATA%\Glosser` into `GlosserData` beside the EXE. The session key stays in the profile. Never package the folder from a running installation. See [data and key locations](../TROUBLESHOOTING.md#where-are-my-files).

## macOS

Install the Xcode Command Line Tools and run the following commands on a Mac.

```sh
make verify CARGO_FLAGS=--locked
make macos-app
```

The build creates `target/release/Glosser.app`, verifies its ad hoc signature and archives it as `target/release/Glosser.zip`. Build on the target architecture. CI runs both commands in order on each of two Macs, one Intel and one Apple silicon. Each job retries Rust downloads and uploads the ZIP only after verification and packaging succeed.

## Releasing

Pull requests that only change Markdown files, files under `docs/`, or the README screenshot and video skip desktop builds. Any other change in the same pull request triggers the full workflow. Manual runs and release tags always run the full build.

1. Set the SemVer version in `Cargo.toml`, update `Cargo.lock` and move the release notes from **Unreleased** in [the changelog](../CHANGELOG.md) into a dated section.
2. Run [Desktop builds](../.github/workflows/desktop.yml) with **Run workflow** for a rehearsal. Pull requests and manual runs only produce workflow artifacts. The Linux jobs install the Debian package, compare it to the tarball, verify that the dashboard renders and quit it with Ctrl+Q.
3. Once the release commit is ready, push a tag matching the package version, such as `v0.2.0` for version `0.2.0`. After all builds pass, the workflow creates a **draft** GitHub release with the two Mac ZIPs, Windows ZIP, Linux tarball, Debian package and `SHA256SUMS`.
4. Check the downloads and release notes in the draft, then publish it on GitHub. Code signing for Windows and Apple notarization are separate from this workflow.
