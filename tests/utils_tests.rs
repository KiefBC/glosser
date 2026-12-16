//! Integration tests for pure utility functions that don't require a TwitchClient.

use twitch_miner::utils::{
    chunk, create_nonce, deduplicate, ExponentialBackoff, Game,
    CHARS_HEX_LOWER, CHARS_ASCII,
};
use twitch_miner::core::inventory::remove_dimensions;
use serde_json::json;

#[test]
fn test_game_generate_slug_basic() {
    assert_eq!(Game::generate_slug("Fortnite"), "fortnite");
    assert_eq!(Game::generate_slug("Counter-Strike 2"), "counter-strike-2");
}

#[test]
fn test_game_generate_slug_apostrophes() {
    // Apostrophes are removed entirely (not replaced with dash)
    assert_eq!(Game::generate_slug("Don't Starve"), "dont-starve");
    assert_eq!(Game::generate_slug("It's"), "its");
}

#[test]
fn test_game_generate_slug_collapses_and_trims_dashes() {
    // Multiple non-alphanumeric chars collapse into a single dash
    assert_eq!(Game::generate_slug("  hello   world  "), "hello-world");
    // Leading/trailing dashes are stripped
    assert_eq!(Game::generate_slug("--hello--"), "hello");
    assert_eq!(Game::generate_slug("a@b@c"), "a-b-c");
}

#[test]
fn test_game_is_special() {
    // 509663 and 509672 are special game IDs
    let special1 = Game::new(509663, "Special A".to_string());
    let special2 = Game::new(509672, "Special B".to_string());
    let normal = Game::new(12345, "Normal Game".to_string());

    assert!(special1.is_special());
    assert!(special2.is_special());
    assert!(!normal.is_special());
}

// `Game` identity is the id alone, mirroring Python's `Game.__eq__`
// (reference_app/utils.py:436-439) and `__hash__`, which use only `id`.
// `name` and `slug` are display/API fields that differ between sources for the
// same game, so a derived all-fields `PartialEq` would make
// `wanted_games.contains(..)` and `get_priority` silently miss matches.
#[test]
fn test_game_equality_ignores_name_and_slug() {
    let a = Game::new(51620, "World of Warcraft".to_string());
    let b = Game::new(
        51620,
        "WoW".to_string(),
    );
    assert_eq!(a, b, "same id must be equal regardless of name");
}

#[test]
fn test_game_equality_ignores_presence_of_slug() {
    let with_slug = Game {
        id: 51620,
        name: "Same Game".to_string(),
        slug: Some("same-game".to_string()),
    };
    let without_slug = Game::new(51620, "Same Game".to_string());
    assert_eq!(with_slug, without_slug);
}

#[test]
fn test_game_inequality_when_ids_differ() {
    let a = Game::new(1, "Shared Name".to_string());
    let b = Game::new(2, "Shared Name".to_string());
    assert_ne!(a, b, "different ids must not be equal even with same name");
}

#[test]
fn test_game_hash_matches_equality() {
    // `deduplicate` and any HashSet use rely on equal values hashing equal.
    use std::collections::HashSet;
    let a = Game::new(51620, "One".to_string());
    let b = Game::new(51620, "Two".to_string());

    let mut set = HashSet::new();
    assert!(set.insert(a.clone()));
    assert!(!set.insert(b), "equal-by-id games must collide in a HashSet");
    assert_eq!(set.len(), 1);
}

#[test]
fn test_game_from_json_numeric_id() {
    let data = json!({
        "id": 51234,
        "displayName": "Test Game",
        "slug": "test-game"
    });
    let game = Game::from_json(&data).expect("should parse");
    assert_eq!(game.id, 51234);
    assert_eq!(game.name, "Test Game");
    assert_eq!(game.slug.as_deref(), Some("test-game"));
}

#[test]
fn test_game_from_json_string_id() {
    // Twitch sometimes returns IDs as strings
    let data = json!({
        "id": "51234",
        "name": "String ID Game"
    });
    let game = Game::from_json(&data).expect("should parse string id");
    assert_eq!(game.id, 51234);
    assert_eq!(game.name, "String ID Game");
    assert!(game.slug.is_none());
}

#[test]
fn test_game_from_json_missing_id() {
    let data = json!({
        "displayName": "No ID Game"
    });
    assert!(Game::from_json(&data).is_none());
}

#[test]
fn test_game_from_json_missing_name() {
    let data = json!({
        "id": 51234
    });
    assert!(Game::from_json(&data).is_none());
}

#[test]
fn test_game_slug_falls_back_to_generated() {
    let game = Game {
        id: 1,
        name: "Some Game Name".to_string(),
        slug: None,
    };
    assert_eq!(game.slug(), "some-game-name");
}

#[test]
fn test_deduplicate_preserves_order() {
    let items = vec![3, 1, 2, 1, 3, 3, 2];
    let result = deduplicate(items);
    assert_eq!(result, vec![3, 1, 2]);
}

#[test]
fn test_deduplicate_strings() {
    let items = vec![
        "a".to_string(),
        "b".to_string(),
        "a".to_string(),
        "c".to_string(),
        "b".to_string(),
    ];
    let result = deduplicate(items);
    assert_eq!(result, vec!["a", "b", "c"]);
}

#[test]
fn test_deduplicate_empty() {
    let result = deduplicate(Vec::<i32>::new());
    assert!(result.is_empty());
}

#[test]
fn test_chunk_basic() {
    let items = vec![1, 2, 3, 4, 5];
    let result = chunk(&items, 2);
    assert_eq!(result, vec![vec![1, 2], vec![3, 4], vec![5]]);
}

#[test]
fn test_chunk_exact_division() {
    let items = vec![1, 2, 3, 4];
    let result = chunk(&items, 2);
    assert_eq!(result, vec![vec![1, 2], vec![3, 4]]);
}

#[test]
fn test_chunk_empty() {
    let items: Vec<i32> = vec![];
    let result = chunk(&items, 5);
    assert!(result.is_empty());
}

#[test]
fn test_chunk_size_larger_than_input() {
    let items = vec![1, 2];
    let result = chunk(&items, 10);
    assert_eq!(result, vec![vec![1, 2]]);
}

#[test]
fn test_create_nonce_length() {
    let nonce = create_nonce(CHARS_ASCII, 32);
    assert_eq!(nonce.len(), 32);

    let nonce = create_nonce(CHARS_HEX_LOWER, 16);
    assert_eq!(nonce.len(), 16);
}

#[test]
fn test_create_nonce_uses_provided_charset() {
    let nonce = create_nonce("abc", 100);
    assert!(nonce.chars().all(|c| "abc".contains(c)));
}

#[test]
fn test_create_nonce_zero_length() {
    let nonce = create_nonce(CHARS_ASCII, 0);
    assert!(nonce.is_empty());
}

#[test]
fn test_exponential_backoff_increases() {
    let mut backoff = ExponentialBackoff::new(2.0, 0.0, 0.0, 100.0);
    // With zero variance, the sequence should be base^steps
    let d0 = backoff.next_delay();
    let d1 = backoff.next_delay();
    let d2 = backoff.next_delay();
    // 2^0 * 1 + 0 = 1, 2^1 = 2, 2^2 = 4
    assert!((d0 - 1.0).abs() < 0.001, "first delay should be ~1.0, got {}", d0);
    assert!((d1 - 2.0).abs() < 0.001, "second delay should be ~2.0, got {}", d1);
    assert!((d2 - 4.0).abs() < 0.001, "third delay should be ~4.0, got {}", d2);
}

#[test]
fn test_exponential_backoff_respects_maximum() {
    let mut backoff = ExponentialBackoff::new(2.0, 0.0, 0.0, 3.0);
    // After exceeding maximum, it should clamp to maximum
    for _ in 0..10 {
        backoff.next_delay();
    }
    let delayed = backoff.next_delay();
    assert!(delayed <= 3.0, "delay should not exceed maximum, got {}", delayed);
}

#[test]
fn test_exponential_backoff_reset() {
    let mut backoff = ExponentialBackoff::new(2.0, 0.0, 0.0, 100.0);
    backoff.next_delay();
    backoff.next_delay();
    assert_eq!(backoff.exp(), 1);
    backoff.reset();
    assert_eq!(backoff.exp(), 0);
}

#[test]
fn test_exponential_backoff_variance_bounds() {
    // First delay uses base^0 = 1, so with base 10 and variance 0.5 the
    // factor is in [0.5, 1.5], giving a delay in [0.5, 1.5].
    for _ in 0..50 {
        let mut b = ExponentialBackoff::new(10.0, 0.5, 0.0, 1000.0);
        let d = b.next_delay();
        assert!(d >= 0.5 - 0.001, "delay {} below lower bound 0.5", d);
        assert!(d <= 1.5 + 0.001, "delay {} above upper bound 1.5", d);
    }
}

#[test]
#[should_panic(expected = "Base has to be greater than 1")]
fn test_exponential_backoff_base_must_exceed_one() {
    let _ = ExponentialBackoff::new(1.0, 0.0, 0.0, 100.0);
}

#[test]
fn test_remove_dimensions_strips_jpg() {
    let url = "https://example.com/image-400x400.jpg";
    assert_eq!(remove_dimensions(url), "https://example.com/image.jpg");
}

#[test]
fn test_remove_dimensions_strips_png() {
    let url = "https://example.com/icon-300x250.png";
    assert_eq!(remove_dimensions(url), "https://example.com/icon.png");
}

#[test]
fn test_remove_dimensions_strips_gif() {
    let url = "https://example.com/emote-28x28.gif";
    assert_eq!(remove_dimensions(url), "https://example.com/emote.gif");
}

#[test]
fn test_remove_dimensions_no_match() {
    // URLs without dimension suffix should be unchanged
    let url = "https://example.com/image.jpg";
    assert_eq!(remove_dimensions(url), "https://example.com/image.jpg");
}

#[test]
fn test_remove_dimensions_only_strips_trailing() {
    // Only the trailing dimension suffix (before extension at end) is removed
    let url = "https://example.com/100x100/image-50x50.png";
    assert_eq!(remove_dimensions(url), "https://example.com/100x100/image.png");
}