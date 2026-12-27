# Changelog

This file tracks notable changes to Glosser using [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- The **History** tab lists claimed drops for the signed-in account, newest first. Search by game or reward name. Rewards shared across campaigns appear once.
- Turn off **Auto-claim drops** to claim rewards manually in your Twitch inventory. Automatic claiming stays on by default.
- Use **Clear image cache** in Settings to remove downloaded campaign covers and reward images. Glosser reloads them as needed.

### Changed

- The desktop app is now **Glosser**. The Cargo package and desktop executable are named `glosser`, and the macOS build produces `Glosser.app` and `Glosser.zip`. Existing sign-ins and preferences carry over.
- The live monitor keeps the active channel, current drop and watch time visible while you browse other campaigns.
- Deadline warnings now account for each drop's deadline and the watch time needed to complete prerequisite drops.

## 0.1.0 release candidate - 2026-12-17

### Added

- Browse Twitch Drops campaigns by cover art, filter by linked account status and open account connection links from campaign details.
- Rank linked games, prioritize campaigns ending soonest and switch between eligible channels. Glosser watches one channel at a time and automatically claims completed rewards.
- Track progress and deadlines in the dashboard, monitor your session from the Mac menu bar and receive claim notifications while the dashboard is hidden.
