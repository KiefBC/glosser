<h1 align="center">
  <img src="packaging/macos/AppIcon.svg" width="112" height="112" alt="Twitch Glosser app icon"><br>
  Twitch Glosser
</h1>

<p align="center">Track watch time and automatically claim Twitch Drops on your Mac.</p>

<p align="center">
  <img src="assets/twitch-glosser.png" width="900" alt="Live monitor showing the Winter rifle drop for Rust at 65% (39 of 60 minutes), with campaigns on the left and Rust rewards on the right">
</p>

Glosser finds eligible streams for your games and watches **one channel at a time**. Browse other campaigns without switching streams or losing sight of your current drop.

## Install on macOS

To build the live monitor shown above, check out `main` and install Rust and the Xcode Command Line Tools. From the repository root, run the following command.

```sh
make macos-app
```

Open `target/release/Twitch Glosser.app` or drag it into **Applications**.

<details>
<summary>Install the v0.1.0 ZIP (earlier interface, Apple Silicon only)</summary>

Check **Apple menu → About This Mac** for an Apple M-series chip. This build won't run on Intel Macs.

Download `Twitch-Glosser-0.1.0-macOS-arm64.zip` from **Releases → v0.1.0 → Assets** on GitHub.

To verify the download, save the matching `.zip.sha256` file from the same release. With both files in Downloads, run this in Terminal before unzipping the app.

```sh
cd ~/Downloads && shasum -a 256 -c Twitch-Glosser-0.1.0-macOS-arm64.zip.sha256
```

Look for `OK`. If the checksum fails, discard the ZIP and download it again.

1. Double-click the ZIP in Finder to extract it.
2. Drag **Twitch Glosser.app** into **Applications**.
3. Open **Twitch Glosser** from Applications.

</details>

### If macOS blocks the first launch

Apple hasn't notarized this build. If macOS says it can't verify the developer and you trust the download, open **System Settings → Privacy & Security** after trying to launch the app. Find Twitch Glosser, click **Open Anyway** and confirm. This approves just this app.

If macOS reports malware or says the app is damaged, stop and check the download. See [Apple's guide to opening downloaded apps](https://support.apple.com/en-us/102445).

## Sign in to Twitch

1. Click **Sign in with Twitch**. Your default browser opens.
2. Sign in on Twitch and approve the request. When Twitch returns you to its home page, press **⌘L** and **⌘C** to copy the entire address before navigating away.
3. Within five minutes, paste the address into **Finish signing in** in Glosser and click **Continue**. If the link expires, click **Open Twitch again** and use the new address.

**Keep the return URL private.** It contains your access token. Paste it only into Glosser, clear your clipboard afterward and keep it out of screenshots and bug reports.

## Start your first drop

1. Open **Campaigns → Linked** and look for an active campaign. To link a game, switch to **All**, select its row and click **Link account** in the right panel. Finish linking in your browser, then press **⌘R** to refresh your inventory.
2. Click **Mode** in the status bar to open **Settings → Priorities**.
   - To pick a game, keep **Priority only** and click **+ Add** beside a linked game.
   - To let Glosser choose, select **Ending soonest** and leave **Ranked games** empty.
3. Click **Save & apply**, then **Start mining** at the top right of the live monitor.

## Use the live monitor

Once Glosser finds a stream, the top of the window shows the channel, game, current drop, watch time and campaign deadline. Click the game name under the channel to return to the active campaign.

- **Campaigns** — Press **⌘F** to search by game or drop. Use **↑** and **↓** to browse rows and inspect rewards on the right without switching streams.
- **Channels** — See which streams are online and have Drops enabled. Click **Switch** beside an eligible channel to watch it.
- **Activity** — Review stream changes, reward claims and connection errors. Confirm claimed rewards in your [Twitch Drops inventory](https://www.twitch.tv/drops/inventory).

The status bar shows whether Glosser is connected to Twitch, how many channels are online and when your inventory last updated. Click **Mode** to edit priorities or **Inventory** to refresh.

### Choose what to mine next

Ranked games take precedence in every mode. Use **Up** and **Down** to put your favorites first.

| Mode | What Glosser watches |
| --- | --- |
| **Priority only** | Only games you've added to the ranked list, in order of preference. |
| **Ending soonest** | Ranked games first, then other linked games by campaign deadline. |
| **Low availability first** | Ranked games first, then games with the least time left relative to the watch time needed. |

## Keep mining in the background

Keep your Mac awake and online. Click **Hide dashboard** (the crossed-out eye beside **Settings**). To bring it back, click the Glosser icon in the macOS menu bar and choose **Show dashboard**. The drop in the icon is hollow when idle and filled while mining.

Closing the window stops mining by default. To change this, enable **Settings → General → Keep mining when the window closes** and click **Save & apply**.

Click **Stop mining** to end the session. Pressing **⌘Q** always stops mining and quits Glosser.

## Troubleshooting

- **Start mining is disabled.** Check the message under **Mining stopped**. Once inventory loads, make sure you have a linked game and add it to **Ranked games** if you use **Priority only**.
- **No stream yet.** Check **Channels** for eligible live streams and **Activity** for connection or inventory errors. Use **Switch** to try another eligible channel.
- **A campaign is missing.** Clear the search, select **All**, enable **Show completed** and check **Settings → Exclusions**.

If you're still stuck, open an issue on GitHub with your macOS version, the Glosser version and the steps that led to the problem. Leave out sign-in URLs, cookies and access tokens.
