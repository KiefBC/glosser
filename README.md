<h1 align="center">
  <img src="packaging/AppIcon.svg" width="112" height="112" alt="Glosser app icon"><br>
  Glosser
</h1>

<p align="center"><strong>Twitch Drops Miner</strong> for macOS, Linux and Windows</p>

<p align="center">
  <img src="assets/glosser.png" width="900" alt="Glosser’s Campaigns tab showing 65% progress (39 of 60 minutes) toward the Winter chest in Albion Online, with rewards on the right.">
</p>

Glosser mines Twitch Drops in the background without playing video. It selects **one eligible channel at a time** based on your game priorities and switches channels as needed. By default, it claims rewards as you earn them.

<details>
<summary><strong>Watch a 15-second dashboard tour with sample data</strong></summary>

https://github.com/user-attachments/assets/3a191da2-53bc-46f2-9fbd-4a1970a6e261

Glosser keeps mining Albion Online while you filter linked campaigns, inspect Black Desert rewards, sort channels by game, check claim history and open the Mode menu.

[Download the MP4](assets/glosser-tour.mp4?raw=true)

</details>

Glosser is an independent app. It is not affiliated with or endorsed by Twitch.

## Install

Choose the download for your computer from [Releases](https://github.com/KiefBC/glosser/releases). If a release predates your platform, [build from source](packaging/README.md). Each filename includes the version in place of `*`.

| Computer | Download | How to open it |
| --- | --- | --- |
| Mac with Apple silicon | `Glosser-*-macos-arm64.zip` | Unzip and drag **Glosser** to **Applications**. |
| Intel Mac | `Glosser-*-macos-x86_64.zip` | Unzip and drag **Glosser** to **Applications**. |
| Windows x64 | `Glosser-*-windows-x86_64.zip` | Extract the ZIP to a folder you can write to and open **glosser.exe**. |
| Debian or Ubuntu x64 | `Glosser-*-linux-x86_64.deb` | Run `sudo apt install ./Glosser-*-linux-x86_64.deb` from the download folder, then open **Glosser**. |
| Other Linux x64 distributions | `Glosser-*-linux-x86_64.tar.gz` | Extract the archive, open its folder and run `./bin/glosser`. |

**Updating on Windows** — Quit Glosser, replace `glosser.exe` in the same folder and leave `GlosserData` in place. When upgrading from a build that used Windows AppData, open the new EXE in the folder where you want to keep your data. The first copy you launch imports your settings, history, artwork and login.

**NixOS** users with flakes enabled can launch Glosser with `nix run .` from the repository root. See the [Nix flake instructions](packaging/README.md#nixos-and-wsl) for setup and build commands. Under WSL, use WSLg to run the Linux app or extract the Windows ZIP on Windows. Each system keeps its own sign-in.

Linux needs an X11 or Wayland desktop and a working Vulkan driver. See [Linux dependencies](packaging/README.md#linux) for the libraries used by the archive. Windows downloads are unsigned. Mac builds are ad hoc signed. You can check the downloaded file against the release’s `SHA256SUMS` with `Get-FileHash` in PowerShell, `sha256sum` on Linux, or `shasum -a 256` on macOS.

### If macOS blocks the first launch

Apple hasn't notarized this build. If macOS says it can't verify the developer and you trust the download, open **System Settings → Privacy & Security** after trying to launch the app. Find Glosser, click **Open Anyway** and confirm. This approves just this app.

If macOS reports malware or says the app is damaged, stop and check the download. See [Apple's guide to opening downloaded apps](https://support.apple.com/en-us/102445).

## Sign in to Twitch

1. Click **Sign in with Twitch**. If your browser doesn’t open, click **Copy link** and paste that sign-in link into your browser.
2. Sign in on Twitch and approve the request. When Twitch returns you to its home page, press **Ctrl+L** and **Ctrl+C** (**⌘L** and **⌘C** on macOS) to copy the entire address before navigating away.
3. Within five minutes, paste the address into **Finish signing in** in Glosser and click **Continue**. If the link expires, click **Open Twitch again** and use the new address.

**Keep the return URL private.** It contains your access token. Paste it only into Glosser, clear your clipboard afterward and keep it out of screenshots and bug reports.

## Start mining Twitch Drops

1. Open **Campaigns → Linked** and look for an active campaign. To link a game, switch to **All**, select its row and click **Link account** in the right panel. Finish linking in your browser, then press **Ctrl+R** (**⌘R** on macOS) to refresh your inventory.
2. Choose how Glosser picks games.
   - To pick a game, open **Settings → Priorities**, choose **Priority only**, click **+ Add** beside a linked game and click **Save & apply**.
   - To let Glosser choose, leave **Ranked games** empty and choose **Mode → Ending soonest** in the status bar.
3. Click **Start mining** at the top right of the live monitor.

**Linked** shows active and upcoming campaigns with drops left to collect. The campaign you’re mining stays first, followed by the remaining campaigns in order of earliest deadline. **Expired** includes every ended campaign Twitch returns, including games you haven’t linked. **Completed** shows campaigns you’ve finished, even after they expire.

## Use the live monitor

The live monitor shows the active channel, game, current drop, watch time and campaign deadline. Click the game name under the channel to return to the active campaign.

- **Campaigns** — Press **Ctrl+F** (**⌘F** on macOS) to search by game or drop. Use **↑** and **↓** to browse rows and inspect rewards on the right without interrupting mining.
- **Channels** — Click **Channel**, **Game** or **Viewers** to sort, then click again to reverse the order. The active channel stays first. Click **Switch** to mine Drops on another eligible channel.
- **Activity** — Review channel changes, reward claims and connection errors. Confirm claimed rewards in your [Twitch Drops inventory](https://www.twitch.tv/drops/inventory).
- **History** — Search confirmed claims for the current account by game or reward.

The status bar shows whether Glosser is connected to Twitch, how many channels are online and when your inventory last updated. Click **Inventory** to refresh. Select **Mode** to change and save the mining mode immediately, even while mining. With Settings open, **Draft mode** changes take effect when you click **Save & apply**.

### Choose what to mine next

Ranked games take precedence in every mode. Use **Up** and **Down** to put your favorites first.

| Mode | Mining order |
| --- | --- |
| **Priority only** | Only games you've added to the ranked list, in order of preference. |
| **Ending soonest** | Ranked games first, then other linked games by campaign deadline. |
| **Low availability first** | Ranked games first, then games with the least time left relative to the watch time needed. |

## Keep mining in the background

Keep your computer awake and online. Click the crossed-out eye beside **Settings** to hide or minimize the dashboard.

- **macOS** — Choose **Show dashboard** from the Glosser menu bar icon.
- **Windows** — Click the Glosser tray icon to restore the dashboard. Right-click it for the menu.
- **Linux** — Restore the minimized dashboard from the taskbar or window switcher. Desktops with a StatusNotifier tray also show the Glosser menu.

By default, closing the window stops mining. Glosser cancels the current watch request, closes its Twitch connections and waits for the miner to finish before exiting. Closing Glosser keeps your saved sign-in intact. When you reopen it, Glosser loads your progress from Twitch. Click **Start mining** to resume.

To keep an active session running when you close the window or press **Ctrl+W** (**⌘W** on macOS), enable **Settings → General → Keep mining when the window closes** and click **Save & apply**. **Quit Glosser** and **Ctrl+Q** (**⌘Q** on macOS) always stop mining and exit.

Use **Send test notification** in **Settings → General** to check alerts. Linux notifications require a desktop notification service. Windows registers Glosser for notifications under your user account on first use. On macOS, allow notifications from Script Editor.

## Where your data lives

Glosser encrypts the Twitch login in `session.enc` and keeps a random key separately in your user profile. It unlocks the login when you open Glosser, without asking for a password. Moving the Windows folder under the same user account keeps you signed in. Copying it to another computer or account requires a fresh Twitch sign-in.

| System | App data | Key file |
| --- | --- | --- |
| Windows | `GlosserData` next to `glosser.exe` | `%LOCALAPPDATA%\Glosser\session.key` |
| Linux | `~/.local/share/glosser` | `~/.local/state/glosser/session.key` |
| macOS | `~/Library/Application Support/Glosser` for the login and `~/.local/share/glosser` for other data | `~/Library/Application Support/Glosser Keys/session.key` |

On Linux, `XDG_DATA_HOME` and `XDG_STATE_HOME` override the data and state roots. The Mac also honors `XDG_DATA_HOME` for settings, history and artwork.

**Keep both locations private.** A program running as you can read the key and the encrypted login. Settings, claim history and cached images remain readable. Share the original release ZIP, never your working folder.

On Linux and macOS, Glosser moves the previous data folder to `glosser` on first launch. If the new folder already exists, Glosser uses it and leaves the old folder untouched.

On upgrade, Glosser checks that the encrypted login opens before removing the old default `cookies` file. Signing out clears the saved Twitch login for this copy. Older builds may ask you to sign in again and save a plaintext file.

The Linux dashboard and CLI share a session. On Windows they share one when the executables are in the same folder. The Mac CLI defaults to `./session.enc`. Passing `--cookies ./cookies` to the CLI upgrades a legacy JSON file in place.

## Troubleshooting

- **Start mining is disabled.** Check the message under **Mining stopped**. Once inventory loads, make sure you have a linked game and add it to **Ranked games** if you use **Priority only**.
- **Waiting for eligible streams.** Check **Channels** for live channels that offer Drops and **Activity** for connection or inventory errors. Use **Switch** to try another eligible channel.
- **A campaign is missing.** Clear the search and check **All**, **Expired** or **Completed**. Games in **Settings → Exclusions** are hidden from all five campaign tabs.
- **Blank Linux window.** Update your Vulkan driver or try a Wayland session. On Debian 12 with software rendering over X11, Mesa 22.3 can leave the window blank. Mesa 25 from [Debian Backports](https://packages.debian.org/bookworm-backports/mesa-vulkan-drivers) rendered the dashboard in our tests. See the [GPUI issue](https://github.com/zed-industries/gpui/issues/192).

If you're still stuck, open an issue on GitHub with your operating system and version, the Glosser version and the steps that led to the problem. Leave out sign-in URLs, cookies and access tokens.
