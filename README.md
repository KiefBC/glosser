<h1 align="center">
  <img src="packaging/AppIcon.svg" width="112" height="112" alt="Glosser app icon"><br>
  Glosser
</h1>

<p align="center"><strong>Twitch Drops Miner</strong> for macOS, Linux and Windows</p>

<p align="center">
  <a href="https://github.com/KiefBC/glosser/releases">Download</a> ·
  <a href="TROUBLESHOOTING.md">Troubleshooting</a> ·
  <a href="packaging/README.md">Build from source</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

Glosser mines Twitch Drops in the background without playing video. It follows your game priorities, watches **one eligible channel at a time** and switches channels as needed. By default, it claims rewards as you earn them.

<p align="center">
  <img src="assets/glosser.png" width="900" alt="Glosser’s Campaigns tab showing 65% progress (39 of 60 minutes) toward the Winter chest in Albion Online, with rewards on the right.">
</p>

<details>
<summary><strong>Watch a 15-second dashboard tour with sample data</strong></summary>

https://github.com/user-attachments/assets/3a191da2-53bc-46f2-9fbd-4a1970a6e261

[Download the MP4](assets/glosser-tour.mp4?raw=true)

</details>

## Install

Download your build from [Releases](https://github.com/KiefBC/glosser/releases). The `*` stands for the version.

| Platform | Download | Installation |
| --- | --- | --- |
| Mac with Apple silicon | `Glosser-*-macos-arm64.zip` | Unzip and drag **Glosser** to **Applications**. |
| Intel Mac | `Glosser-*-macos-x86_64.zip` | Unzip and drag **Glosser** to **Applications**. |
| Windows x64 | `Glosser-*-windows-x86_64.zip` | Extract to a writable folder and open **glosser.exe**. [Updating on Windows?](TROUBLESHOOTING.md#how-do-i-update-glosser-on-windows) |
| Debian or Ubuntu x64 | `Glosser-*-linux-x86_64.deb` | In the download folder, run `sudo apt install ./Glosser-*-linux-x86_64.deb`. |
| Other Linux x64 distributions | `Glosser-*-linux-x86_64.tar.gz` | Extract the archive and run `./bin/glosser` from its folder. |

[Linux](packaging/README.md#linux) needs X11 or Wayland and a Vulkan driver. On [NixOS](packaging/README.md#nixos-and-wsl) with flakes enabled, run `nix run .` from the repository root.

Windows builds are unsigned. Mac builds are ad hoc signed. See [download verification and launch help](TROUBLESHOOTING.md#installation-and-launch).

Glosser [checks for updates](TROUBLESHOOTING.md#how-do-i-check-for-updates) at startup and daily. When a new version is available, click the notice in the header to open the release on GitHub. You choose when to download and install it.

## Sign in to Twitch

1. Click **Sign in with Twitch** and approve the request in your browser.
2. When Twitch returns you to its home page, copy the **entire address** before navigating away.
3. Within five minutes, paste it into **Finish signing in** in Glosser and click **Continue**.

**The return URL contains your access token.** Paste it only into Glosser, clear your clipboard afterward and keep it out of screenshots and bug reports.

## Start mining Twitch Drops

1. Find an active campaign in **Campaigns → Linked**. To link a game, select it in **All**, click **Link account** and finish in your browser. Click **Inventory** in the status bar to refresh.
2. In the status bar, choose **Mode → Ending soonest** for automatic selection or [rank your games](#choose-what-to-mine-next).
3. Click **Start mining** at the top right of the live monitor.

### Choose what to mine next

In **Settings → Priorities**, click **+ Add** beside a linked game, reorder games with **Up** and **Down**, then click **Save & apply**.

| Mode | What Glosser mines |
| --- | --- |
| **Priority only** | Only ranked games, in your chosen order. |
| **Ending soonest** | Ranked games, then other linked games by earliest deadline. |
| **Low availability first** | Ranked games, then games with the least time left relative to the watch time needed. |

### Use the live monitor

The live monitor shows your channel, current drop, watch time and deadline. Browse other campaigns without interrupting mining, then click the game under the active channel to return.

Use **Channels** to switch streams, **Activity** to review events and **History** to search claims by game or reward. You can also check your [Twitch Drops inventory](https://www.twitch.tv/drops/inventory).

## Keep mining in the background

Keep your computer awake and online. Click the crossed-out eye beside **Settings** to hide or minimize Glosser.

Closing the window stops mining by default. To keep an active session running, enable **Settings → General → Keep mining when the window closes** and click **Save & apply**. **Quit Glosser** always stops mining.

## Where your data lives

Glosser stores settings and history in `GlosserData` beside `glosser.exe` on Windows and in your user profile on Linux and macOS. Keep your [data files and login key](TROUBLESHOOTING.md#where-are-my-files) private.

## Troubleshooting

[Find fixes for launch, sign-in and mining problems](TROUBLESHOOTING.md) or [report a problem](TROUBLESHOOTING.md#report-a-problem).

---

Glosser is an independent app. It is not affiliated with or endorsed by Twitch.
