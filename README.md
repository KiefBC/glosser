# Twitch Glosser

Twitch Glosser helps you earn Twitch Drops on your Mac. Choose your games and Glosser finds eligible live streams, tracks watch time and automatically claims completed rewards.

You need a Twitch account and a linked game with an active Drops campaign. Glosser watches **one channel at a time**. Selecting a poster lets you browse rewards without switching streams.

## Install on macOS

**v0.1.0 supports Apple Silicon Macs only.** Check **Apple menu → About This Mac** for an Apple M-series chip. This build won't run on Intel Macs.

Download `Twitch-Glosser-0.1.0-macOS-arm64.zip` from **Releases → v0.1.0 → Assets** on GitHub. If you already have the ZIP, you can install it directly.

<details>
<summary>Optional · Check the ZIP before opening it</summary>

Download the matching `.zip.sha256` file from the same release. With both files in Downloads, run this in Terminal before unzipping the app.

```sh
cd ~/Downloads && shasum -a 256 -c Twitch-Glosser-0.1.0-macOS-arm64.zip.sha256
```

Look for `OK`. If the checksum fails, discard the ZIP and download it again.

</details>

1. Double-click the ZIP in Finder to extract it.
2. Drag **Twitch Glosser.app** into **Applications**.
3. Open **Twitch Glosser** from Applications.

### If macOS blocks the first launch

Apple hasn't notarized this build. If macOS says it can't verify the developer and you trust the download, open **System Settings → Privacy & Security** after trying to launch the app. Find Twitch Glosser, click **Open Anyway** and confirm. This approves just this app.

If macOS reports malware or says the app is damaged, stop and check the download. See [Apple's guide to opening downloaded apps](https://support.apple.com/en-us/102445).

## Sign in to Twitch

1. Click **Sign in with Twitch**. Your default browser opens.
2. Sign in on Twitch and approve the request. When Twitch returns you to its home page, press **⌘L** and **⌘C** to copy the entire address before navigating away.
3. Within five minutes, paste the address into **Finish signing in** in Glosser and click **Continue**. If the link expires, click **Open Twitch again** and use the new address.

**Keep the return URL private.** It contains your access token. Paste it only into Glosser, clear your clipboard afterward and keep it out of screenshots and bug reports.

## Start your first drop

1. Open **Campaigns → Linked** and look for an active campaign. If you need to link a game, switch to **All**, select its poster and click **Link account** in the right panel. Finish linking in your browser, then press **⌘R** in Glosser to refresh.
2. Open **Settings → Priorities** and choose how to start.
   - **Pick a game** — Keep the default **Priority only** mode and click **+ Add** beside your game.
   - **Let Glosser choose** — Select **Ending soonest** and leave **Ranked games** empty.
3. Click **Save & apply**, then **Start mining** at the bottom of the window.

Once Glosser finds a stream, the **LIVE** panel shows the channel, game, current reward and progress ring. Click the game name there to return to the campaign. Confirm claimed rewards in your [Twitch Drops inventory](https://www.twitch.tv/drops/inventory).

### Choose what to mine next

Ranked games take precedence in every mode. Use **Up** and **Down** to put your favorites first.

| Mode | What Glosser watches |
| --- | --- |
| **Priority only** | Only games you've added to the ranked list, in order of preference. |
| **Ending soonest** | Ranked games first, then other linked games by campaign deadline. |
| **Low availability first** | Ranked games first, then games with the least time left relative to the watch time needed. |

## Keep mining in the background

Keep your Mac awake and online. Use **Hide dashboard** in the sidebar, then **Show dashboard** from the Glosser menu bar icon to bring it back.

Closing the window stops mining by default. To change this, enable **Settings → General → Keep mining when the window closes** and click **Save & apply**.

Click **Stop mining** to end the session. Pressing **⌘Q** always stops mining and quits Glosser.

## Troubleshooting

- **Start mining is disabled.** Wait for inventory to load. With **Priority only**, add at least one linked game and save your settings.
- **No stream yet.** Check **Channels** for eligible live streams and **Activity** for connection or inventory errors. Use **Switch** to try another eligible channel.
- **A campaign is missing.** Clear the search, select **All**, enable **Show completed** and check **Settings → Exclusions**.

If you're still stuck, open an issue on GitHub with your macOS version, the Glosser version and the steps that led to the problem. Leave out sign-in URLs, cookies and access tokens.
