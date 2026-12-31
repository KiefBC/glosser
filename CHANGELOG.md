# Changelog

This file tracks notable changes to Glosser using [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.3.0] - 2026-12-31

### Added

- Glosser checks for newer stable releases at startup and once a day while open. Click the notice in the header to view the release on GitHub. You choose when to download and install it.
- Use **Settings → General → Updates** to check now or turn off automatic checks.

### Changed

- **Drop notifications** is now **Desktop notifications**. It keeps your saved preference and also alerts you when Glosser finds an update in the background.

### Fixed

- Glosser keeps your saved game priorities, auto-claim choice and other preferences when a setting such as `dark_mode` is missing from `settings.json`.
- Pressing Escape to cancel sign-in returns focus to the dashboard so you can press Enter to try again.

## [1.2.0] - 2026-12-31

### Added

- The dashboard shows the installed version next to the Glosser name.

### Changed

- Nix builds now require flakes and use a pinned Nixpkgs revision. Use `nix run .` to launch Glosser, `nix build` to build it and `nix develop` to enter the development shell.

### Fixed

- Glosser now waits for pending channel checks to stop before ending a mining session. The command-line miner also shuts down cleanly on Ctrl+C, as well as SIGTERM on Linux and macOS.

## [1.1.0] - 2026-12-30

### Added

- The **Completed** tab replaces the **Show completed** checkbox. It lists fully claimed campaigns, including those that have expired.

### Changed

- Campaigns are sorted by deadline across games. **Linked** keeps the campaign you’re mining first and sorts the rest from earliest to latest.
- Desktop builds now skip pull requests that only update documentation or the README screenshot and video.

### Fixed

- **Linked** hides expired campaigns. **Expired** includes every ended campaign Twitch returns, even for unlinked accounts and campaigns you’ve completed.

## [1.0.0] - 2026-12-30

### Added

- Glosser now runs on Linux (X11 and Wayland) and Windows with native tray controls, background mining and desktop notifications. Linux can also minimize to the taskbar without a tray.
- Desktop packages for Linux, NixOS and Windows, plus a release workflow that checks the app on Linux, Windows and both Mac architectures and stages a draft with checksums.
- **Copy link** on the sign-in screen lets you open Twitch manually when the default browser is unavailable, including under WSL.
- The **History** tab lists claimed drops for the signed-in account, newest first. Search by game or reward name. Rewards shared across campaigns appear once.
- Choose **Ending soonest**, **Priority only** or **Low availability first** from the status bar’s **Mode** menu without leaving your current page.
- Turn off **Auto-claim drops** to claim rewards manually in your Twitch inventory. Automatic claiming stays on by default.
- Use **Clear image cache** in Settings to remove downloaded campaign covers and reward images. Glosser reloads them as needed.
- Sort **Channels** by channel name, game or viewer count. Click the same header again to reverse the order. The channel you're watching stays first.

### Changed

- Linux and macOS now store app data in `~/.local/share/glosser` by default. Glosser moves the previous folder automatically unless the destination already exists.
- Glosser’s logo, app icon, primary buttons, selections and progress bars now use the Blue Crossing palette, with gradients from ice blue to cobalt and navy.
- The live mining bar keeps a solid, full-height blue-to-mint fill. Only its leading edge ripples as watch time advances.
- Windows keeps settings, claim history, cached artwork and the encrypted login in `GlosserData` beside the portable EXE. First launch imports data saved by earlier Windows builds.
- The Linux dashboard and CLI share data regardless of the launch directory. On Windows they share data when installed in the same folder.
- The desktop app is now **Glosser**. The Cargo package and desktop executable are named `glosser`, and the macOS build produces `Glosser.app` and `Glosser.zip`. Existing sign-ins and preferences carry over.
- The live monitor keeps the active channel, current drop and watch time visible while you browse other campaigns.
- **Campaigns** lists games alphabetically. Within each game, active and upcoming campaigns appear by earliest deadline, followed by expired campaigns. Search and filters keep this order.
- Deadline warnings now account for each drop's deadline and the watch time needed to complete prerequisite drops.
- Desktop CI runs tests and Clippy in parallel with packaging on Linux and Windows. On macOS, one runner per architecture verifies Glosser and then packages it. Mac jobs retry Rust downloads. Draft releases still require every check to pass.

### Fixed

- During mining, **Settings** and the **Mode** menu both prevent **Priority only** changes that would leave no linked game ranked.
- Fixed a Windows issue where Twitch sign-in succeeded but the dashboard showed **Inventory unavailable**.
- Glosser starts under WSLg via X11 when the available Wayland protocol is too old.
- Progress animations keep the exact starting value when the target changes, including on Windows.
- **Activity** records channel and reward changes once. Watch time still updates in the live monitor without adding a new entry every minute.

### Security

- Glosser encrypts saved Twitch sessions on macOS, Linux and Windows with a separate key in your user profile. Upgrades verify the encrypted copy before removing the old default login. Opening a copied folder on a different computer requires a fresh sign-in.
- The CLI now verifies a new Twitch token before saving it. Closing an idle instance preserves sign-out in another instance.

## 0.1.0 release candidate - 2026-12-17

### Added

- Browse Twitch Drops campaigns by cover art, filter by linked account status and open account connection links from campaign details.
- Rank linked games, prioritize campaigns ending soonest and switch between eligible channels. Glosser watches one channel at a time and automatically claims completed rewards.
- Track progress and deadlines in the dashboard, monitor your session from the Mac menu bar and receive claim notifications while the dashboard is hidden.
