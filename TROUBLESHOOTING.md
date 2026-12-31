# Troubleshooting Glosser

[README](README.md) · [Launch](#installation-and-launch) · [Sign-in](#sign-in) · [Mining](#mining-and-rewards) · [Background and alerts](#background-mining-and-notifications) · [Updates and data](#updates-and-saved-data) · [Report a problem](#report-a-problem)

## Installation and launch

### How do I verify a download?

Find `SHA256SUMS` on the [same release](https://github.com/KiefBC/glosser/releases) as your download. Run the command for your system in the download folder, replacing `FILENAME` with the name of the ZIP, tarball or Debian package.

| System | Command |
| --- | --- |
| Windows PowerShell | `Get-FileHash -Algorithm SHA256 .\FILENAME` |
| macOS | `shasum -a 256 FILENAME` |
| Linux | `sha256sum FILENAME` |

Compare the result with the entry for that exact file, ignoring capitalization. If the hashes differ, don’t open the download.

### macOS blocks the first launch

Apple hasn’t notarized Glosser. If macOS says it can’t verify the developer and you trust the download, open **System Settings → Privacy & Security** after the first launch attempt. Find Glosser, click **Open Anyway** and confirm. This approves just this app.

**If macOS reports malware or says the app is damaged, stop.** Check the download and follow [Apple’s guidance on opening downloaded apps](https://support.apple.com/en-us/102445).

### Blank Linux window

Check that you have a working Vulkan driver and an X11 or Wayland desktop. Update the driver or try a Wayland session. See the [Linux dependencies](packaging/README.md#linux).

On Debian 12, Mesa 22.3 can show a blank window with software rendering over X11. Mesa 25 from [Debian Backports](https://packages.debian.org/bookworm-backports/mesa-vulkan-drivers) rendered the dashboard in our tests. See the [GPUI issue](https://github.com/zed-industries/gpui/issues/192).

Under WSL, use WSLg with a Vulkan driver or extract the Windows ZIP and run `glosser.exe` on Windows. Each system keeps its own sign-in. See [NixOS and WSL](packaging/README.md#nixos-and-wsl).

## Sign-in

### The browser doesn’t open

Click **Copy link** in Glosser and open that link in your browser. Under WSL, you can use your Windows browser. After you approve the request, copy the full address from the Twitch home page to [finish signing in](README.md#sign-in-to-twitch).

### The sign-in link expired or Glosser rejects the address

1. Click **Open Twitch again** to start a fresh sign-in. Use the newly opened tab.
2. Approve the request. As soon as Twitch returns you to its home page, press **Ctrl+L** then **Ctrl+C** (**⌘L** then **⌘C** on Mac) to copy the entire address.
3. Paste it into **Finish signing in** and click **Continue** within five minutes of starting sign-in.

**Keep the return URL private.** It contains your access token. Paste it only into Glosser and clear your clipboard afterward.

## Mining and rewards

### Start mining is disabled

Hover over **Mining stopped** to read the full message.

1. Wait for your inventory to load. If it fails, [retry the refresh](#inventory-unavailable).
2. Check **Campaigns → Linked** for an active or upcoming campaign. If needed, [link a game and refresh](README.md#start-mining-twitch-drops).
3. **Priority only** requires a linked game in **Ranked games**. Go to **Settings → Priorities**, click **+ Add** beside the game and click **Save & apply**. To mine without a ranked list, choose **Ending soonest** instead.
4. Close **Settings** before clicking **Start mining**.

### Waiting for eligible streams

1. Look in **Channels** for a live stream offering Drops for your game.
2. Click **Switch** to try another eligible stream. If none are live, Glosser waits for one.
3. Check **Activity** for connection or inventory errors. The status bar shows your Twitch connection and the number of online channels.

To sort the list, click **Channel**, **Game** or **Viewers**. Click again to reverse the order. The active channel stays first.

### Waiting for an eligible campaign

Check that your linked campaign has started and still has rewards to earn. Review your [mining mode](README.md#choose-what-to-mine-next) and **Settings → Exclusions**. If you use **Priority only**, make sure the game is ranked.

### A campaign is missing

Clear the search or click **Clear filters** if it appears. Press **Ctrl+F** (**⌘F** on Mac) to search by game or drop. Browse results with **↑** and **↓**.

| Tab | What it shows |
| --- | --- |
| **All** | Campaigns with pending drops, including games you haven’t linked. |
| **Linked** | Active and upcoming linked campaigns with pending drops. The campaign being mined stays first, then the rest follow in deadline order. |
| **Upcoming** | Campaigns with pending drops that haven’t started yet. |
| **Expired** | Every ended campaign Twitch returns, including unlinked games. |
| **Completed** | Campaigns you’ve finished, even after they expire. |

If the game is missing from all five tabs, check **Settings → Exclusions**. Excluded games are also left out of the mining queue. Click **Restore** beside the game, then **Save & apply**. Click **Inventory** in the status bar to refresh.

### Inventory unavailable

Click **Retry refresh** or press **Ctrl+R** (**⌘R** on Mac). The status bar shows when **Inventory** last updated. If a refresh fails during mining, Glosser may still show the previous inventory. Check **Activity** for the error.

If Glosser reports **Session unverified**, sign out and [sign in again](README.md#sign-in-to-twitch).

### A drop hasn’t been claimed

Check **Activity** for the claim and **History** for confirmed rewards on the current account. If **Settings → General → Auto-claim drops** is off, claim the reward in your [Twitch Drops inventory](https://www.twitch.tv/drops/inventory) to unlock the next drop.

### Glosser mines a different game than I selected

Selecting a campaign only displays its rewards. [Rank your preferred games](README.md#choose-what-to-mine-next) and choose **Priority only** to restrict mining to that list.

Changing **Mode** in the status bar takes effect immediately, even while mining. With **Settings** open, **Draft mode** takes effect when you click **Save & apply**.

## Background mining and notifications

### Mining stops when I close the window

By default, closing the window or pressing **Ctrl+W** (**⌘W** on Mac) ends the session. Glosser closes its Twitch connections and keeps your saved sign-in. Reopen it and click **Start mining** to resume from the progress Twitch reports.

To keep mining, [enable background mining](README.md#keep-mining-in-the-background). If Glosser says **Tray unavailable**, leave the window open and minimize it. **Quit Glosser** and **Ctrl+Q** (**⌘Q** on Mac) always stop mining and exit.

### I can’t find the dashboard

- On **macOS**, choose **Show dashboard** from the Glosser menu bar icon.
- On **Windows**, click the Glosser tray icon to restore the dashboard. Right-click it for the menu.
- On **Linux**, use the taskbar or window switcher. Desktops with a StatusNotifier tray also show the Glosser menu.

### Drop notifications don’t appear

In **Settings → General**, enable **Desktop notifications** and click **Save & apply**. Reopen **General** and click **Send test notification**.

- On **macOS**, allow notifications from **Script Editor**.
- On **Windows**, check notification permissions for Glosser. It registers for notifications under your user account on first use.
- On **Linux**, check that your desktop notification service is running.

## Updates and saved data

### How do I check for updates?

Glosser shows your installed version beside its name. The desktop app checks GitHub for a newer stable release at startup and once a day while open, even when you’re signed out. It sends no Twitch credentials to GitHub.

Click the version notice in the header (**Update** in a narrow window) to open the [latest release](https://github.com/KiefBC/glosser/releases/latest). If Glosser finds an update while in the background, it also sends an alert when **Desktop notifications** are enabled. Downloads and installation are manual.

In **Settings → General → Updates**, click **Check now** to check immediately. To stop scheduled checks, turn off **Automatically check for updates** and click **Save & apply**. You can still check manually. If an automatic check fails, Glosser retries in an hour.

### Where are my files?

Glosser encrypts your Twitch login in `session.enc` and unlocks it on startup using a separate key. **Keep both locations private.** Programs running as you can read both files. Settings, history and cached artwork remain readable.

| System | App data | Key file |
| --- | --- | --- |
| Windows | `GlosserData` next to `glosser.exe` | `%LOCALAPPDATA%\Glosser\session.key` |
| Linux | `~/.local/share/glosser` | `~/.local/state/glosser/session.key` |
| macOS | `~/Library/Application Support/Glosser` for the login and `~/.local/share/glosser` for other data | `~/Library/Application Support/Glosser Keys/session.key` |

Linux honors `XDG_DATA_HOME` and `XDG_STATE_HOME`. macOS honors `XDG_DATA_HOME` for settings, history and artwork.

The dashboard and CLI share a login on Linux, and on Windows when both executables are in the same folder. The Mac CLI defaults to `./session.enc`. Passing `--cookies ./cookies` upgrades a legacy JSON file in place.

### How do I update Glosser on Windows?

Quit Glosser and replace only `glosser.exe` in the same folder. Leave `GlosserData` in place.

If you’re upgrading from a build that stored data in `%LOCALAPPDATA%\Glosser`, put the new EXE in its permanent writable folder **before the first launch**. The first copy you launch imports your settings, history, artwork and login. The session key stays in your Windows profile.

### I moved Glosser and it asks me to sign in again

Moving the Windows folder under the same user account keeps you signed in. On another computer or user account, [sign in again](README.md#sign-in-to-twitch). The key that unlocks your saved login stays in the original user profile. [See data and key locations](#where-are-my-files).

Share the original release ZIP. Never share your working folder, `session.enc` or `session.key`.

### My settings or login changed after an upgrade

On Linux and macOS, Glosser moves the previous `twitch-miner` data folder to `glosser` on first launch. If the new folder already exists, Glosser uses it and leaves the old folder untouched.

Glosser checks that the encrypted login opens before removing the old default `cookies` file. Signing out clears the saved Twitch login for this copy. Older builds may ask you to sign in again and save a plaintext file.

## Report a problem

If you’re still stuck, [open a GitHub issue](https://github.com/KiefBC/glosser/issues/new). Include your operating system and version, your Glosser version and the steps to reproduce the problem. Describe what you expected and what happened.

**Leave out sign-in URLs, cookies, access tokens and session files.** Check screenshots for private information before attaching them.
