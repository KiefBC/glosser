use super::*;
use crate::model::Reward;

#[test]
fn window_close_only_hides_an_active_session_with_a_working_tray() {
    assert!(keep_running(true, true, true));
    assert!(!keep_running(false, true, true));
    assert!(!keep_running(true, false, true));
    assert!(!keep_running(true, true, false));
}

#[test]
fn menu_shows_current_game_and_estimated_progress_without_multiline_names() {
    let now = NowMining {
        game: "Albion Online".into(),
        channel: "streamer".into(),
        campaign_id: "live".into(),
        reward: Reward {
            id: "chest".into(),
            name: "Dragonfire\nChest".into(),
            images: vec![],
            minutes: 5,
            estimated: true,
            required: 180,
            claimable: false,
            claimed: false,
            ..Default::default()
        },
    };
    let (title, detail) = progress_text(&now);
    assert!(title.contains("Albion Online"));
    assert!(detail.contains("Dragonfire Chest"));
    assert!(detail.contains("~5 / 180 min"));
}

#[test]
fn claim_alert_respects_preference_and_includes_campaign_totals() {
    let claim = ClaimedReward {
        game: "Albion Online".into(),
        reward: "Dragonfire Chest".into(),
        claimed: 2,
        total: 3,
    };
    assert_eq!(alert(&claim, false), None);
    let (game, text) = alert(&claim, true).unwrap();
    assert_eq!(game, "Albion Online");
    assert!(text.contains("Dragonfire Chest"));
    assert!(text.contains("2/3"));
}

#[test]
fn old_saved_settings_keep_notification_choice_and_can_enable_background_mode() {
    use twitch_miner::settings::SettingsFile;
    let mut data = serde_json::to_value(SettingsFile::default()).unwrap();
    data.as_object_mut().unwrap().remove("background_mining");
    data["tray_notifications"] = false.into();
    let mut loaded: SettingsFile = serde_json::from_value(data).unwrap();
    assert!(!loaded.tray_notifications);
    loaded.background_mining = true;
    let saved = serde_json::to_value(&loaded).unwrap();
    assert_eq!(saved["background_mining"], true);
}

#[test]
fn twitch_text_is_passed_as_data_even_when_it_looks_like_code() {
    let hostile = "-e display dialog \"test\"";
    let command = notification_command("Twitch Glosser", hostile, "quoted & 'reward'");
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args,
        [
            "-e",
            DISPLAY,
            "--",
            "Twitch Glosser",
            hostile,
            "quoted & 'reward'"
        ]
    );
    assert!(!DISPLAY.contains(hostile));
}

#[test]
fn menu_labels_are_bounded_on_character_boundaries() {
    assert_eq!(line("a😄bc", 2), "a😄…");
    assert_eq!(line("ok", 2), "ok");
    assert_eq!(line("a\0b", 3), "a b");
}
