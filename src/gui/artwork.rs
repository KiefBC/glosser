use crate::{model::Campaign, Glosser};
use futures::{stream, StreamExt};
use gpui::Context;
use std::{collections::HashMap, path::PathBuf, time::Duration};
use tokio::sync::{mpsc, watch};
use twitch_miner::core::cache::ImageCache;

pub struct Artwork {
    requests: watch::Sender<Vec<String>>,
    visible: Vec<String>,
    pub paths: HashMap<String, PathBuf>,
}

impl Artwork {
    pub fn new(cx: &mut Context<Glosser>) -> Self {
        let (requests, mut selection) = watch::channel(Vec::<String>::new());
        let (results, mut images) = mpsc::channel(8);
        let _ = std::thread::Builder::new()
            .name("campaign-art".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async {
                    let mut cache = ImageCache::default();
                    while selection.changed().await.is_ok() {
                        let urls = selection.borrow_and_update().clone();
                        let load = async {
                            let cache = &cache;
                            let mut downloads = stream::iter(
                                urls.iter()
                                    .map(|url| async move { (url, cache.fetch_path(url).await) }),
                            )
                            .buffer_unordered(4);
                            while let Some((url, path)) = downloads.next().await {
                                if let Some(path) = path {
                                    if results.send((url.clone(), path)).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        };
                        tokio::select! {
                            _ = load => {}
                            changed = selection.changed() => {
                                if changed.is_err() { break; }
                                selection.mark_changed();
                            }
                        }
                        let _ = cache.save(false);
                    }
                });
                runtime.shutdown_timeout(Duration::from_secs(1));
            });
        cx.spawn(async move |this, cx| {
            while let Some((url, path)) = images.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if this.artwork.requests.borrow().contains(&url) {
                            this.artwork.paths.insert(url, path);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            requests,
            visible: Vec::new(),
            paths: HashMap::new(),
        }
    }

    pub fn show(
        &mut self,
        selected: Option<&Campaign>,
        gallery: &[&Campaign],
        current: Option<&String>,
    ) {
        let mut urls = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let rewards = selected
            .into_iter()
            .flat_map(|c| c.drops.iter().flat_map(|drop| &drop.images));
        for url in selected
            .and_then(|c| c.cover.as_ref())
            .into_iter()
            .chain(current)
            .chain(rewards.clone().take(3))
            .chain(gallery.iter().filter_map(|c| c.cover.as_ref()))
            .chain(rewards.skip(3))
        {
            if seen.insert(url) {
                urls.push(url.clone());
            }
        }
        if self.visible != urls {
            self.paths.retain(|url, _| seen.contains(url));
            self.visible = urls;
            self.requests.send_replace(
                self.visible
                    .iter()
                    .filter(|url| !self.paths.contains_key(*url))
                    .cloned()
                    .collect(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_reuses_loaded_posters_and_prioritizes_the_selected_game() {
        let (requests, mut queue) = watch::channel(Vec::new());
        let mut art = Artwork {
            requests,
            visible: Vec::new(),
            paths: HashMap::new(),
        };
        let game = |title: &str| Campaign {
            id: title.into(),
            name: title.into(),
            game: title.into(),
            cover: Some(title.into()),
            status: "Active".into(),
            linked: true,
            link_url: String::new(),
            starts_at: chrono::DateTime::<chrono::Utc>::MIN_UTC,
            ends_at: chrono::DateTime::<chrono::Utc>::MAX_UTC,
            drops: Vec::new(),
        };
        let first = game("first");
        let second = game("second");
        let third = game("third");
        let current = "reward".to_string();
        let gallery = [&first, &second, &third];
        art.show(Some(&second), &gallery, Some(&current));
        assert_eq!(
            *queue.borrow_and_update(),
            ["second", "reward", "first", "third"]
        );
        art.paths.insert("second".into(), "cached".into());
        art.show(Some(&second), &gallery, Some(&current));
        assert!(!queue.has_changed().unwrap());
        art.show(Some(&third), &gallery, Some(&current));
        assert_eq!(*queue.borrow_and_update(), ["third", "reward", "first"]);
        art.show(None, &[], None);
        assert!(queue.borrow().is_empty());
        assert!(art.paths.is_empty());
    }
}
