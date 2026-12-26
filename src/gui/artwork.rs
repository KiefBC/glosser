use crate::{model::Campaign, Glosser};
use futures::{stream, StreamExt};
use gpui::Context;
use std::{collections::HashMap, path::PathBuf, time::Duration};
use tokio::sync::{mpsc, watch};
use twitch_miner::core::cache::ImageCache;

#[derive(Clone)]
enum Request {
    Load(Vec<String>),
    Clear,
}

enum Update {
    Image(String, PathBuf),
    Cleared(std::io::Result<usize>),
}

enum ClearStatus {
    Idle,
    Clearing,
    Cleared(usize),
    Failed,
}

pub struct Artwork {
    requests: watch::Sender<Request>,
    status: ClearStatus,
    visible: Vec<String>,
    pub paths: HashMap<String, PathBuf>,
}

impl Artwork {
    pub fn new(cx: &mut Context<Glosser>) -> Self {
        let (requests, mut selection) = watch::channel(Request::Load(Vec::new()));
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
                        let request = selection.borrow_and_update().clone();
                        let Request::Load(urls) = request else {
                            let result = cache.clear_images();
                            if results.send(Update::Cleared(result)).await.is_err() {
                                break;
                            }
                            continue;
                        };
                        let load = async {
                            let cache = &cache;
                            let mut downloads = stream::iter(
                                urls.iter()
                                    .map(|url| async move { (url, cache.fetch_path(url).await) }),
                            )
                            .buffer_unordered(4);
                            while let Some((url, path)) = downloads.next().await {
                                if let Some(path) = path {
                                    let image = Update::Image(url.clone(), path);
                                    if results.send(image).await.is_err() {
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
            while let Some(update) = images.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if this.artwork.receive(update) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.artwork.clearing() {
                    this.artwork.status = ClearStatus::Failed;
                    cx.notify();
                }
            });
        })
        .detach();
        Self {
            requests,
            status: ClearStatus::Idle,
            visible: Vec::new(),
            paths: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        if self.clearing() {
            return;
        }
        if self.requests.send(Request::Clear).is_err() {
            self.status = ClearStatus::Failed;
            return;
        }
        self.paths.clear();
        self.status = ClearStatus::Clearing;
    }

    pub fn clearing(&self) -> bool {
        matches!(self.status, ClearStatus::Clearing)
    }

    pub fn clear_message(&self) -> Option<String> {
        Some(match self.status {
            ClearStatus::Idle => return None,
            ClearStatus::Clearing => "Clearing cached images…".into(),
            ClearStatus::Cleared(0) => "Image cache is empty.".into(),
            ClearStatus::Cleared(1) => "Cleared 1 image.".into(),
            ClearStatus::Cleared(count) => format!("Cleared {count} images."),
            ClearStatus::Failed => "Couldn’t clear the image cache. Please try again.".into(),
        })
    }

    fn receive(&mut self, update: Update) -> bool {
        match update {
            Update::Image(url, path) => {
                if !matches!(&*self.requests.borrow(), Request::Load(urls) if urls.contains(&url)) {
                    return false;
                }
                self.paths.insert(url, path);
            }
            Update::Cleared(result) => {
                self.status = match result {
                    Ok(count) => ClearStatus::Cleared(count),
                    Err(err) => {
                        tracing::warn!("Could not clear image cache: {err}");
                        ClearStatus::Failed
                    }
                };
            }
        }
        true
    }

    pub fn show(
        &mut self,
        selected: Option<&Campaign>,
        gallery: &[&Campaign],
        current: Option<&String>,
    ) {
        // Keep the Clear request in the watch slot until the worker acknowledges it.
        // Retaining the visible URLs prevents an immediate refill on the next paint.
        if self.clearing() {
            return;
        }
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
            self.status = ClearStatus::Idle;
            self.paths.retain(|url, _| seen.contains(url));
            self.visible = urls;
            self.requests.send_replace(Request::Load(
                self.visible
                    .iter()
                    .filter(|url| !self.paths.contains_key(*url))
                    .cloned()
                    .collect(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artwork() -> (Artwork, watch::Receiver<Request>) {
        let (requests, queue) = watch::channel(Request::Load(Vec::new()));
        let art = Artwork {
            requests,
            status: ClearStatus::Idle,
            visible: Vec::new(),
            paths: HashMap::new(),
        };
        (art, queue)
    }

    fn loads(queue: &mut watch::Receiver<Request>) -> Vec<String> {
        let Request::Load(urls) = queue.borrow_and_update().clone() else {
            panic!("expected a load request")
        };
        urls
    }

    #[test]
    fn clearing_blocks_stale_results_and_waits_for_new_artwork_requests() {
        let (mut art, mut queue) = artwork();
        let one = String::from("first");
        let two = String::from("second");
        art.show(None, &[], Some(&one));
        assert!(art.receive(Update::Image(one.clone(), "cover".into())));
        art.clear();
        assert!(art.clearing());
        assert!(art.paths.is_empty());
        art.show(None, &[], Some(&two));
        assert!(matches!(*queue.borrow_and_update(), Request::Clear));
        art.clear();
        assert!(!queue.has_changed().unwrap());
        assert!(!art.receive(Update::Image(one.clone(), "old".into())));
        assert!(art.receive(Update::Cleared(Ok(1))));
        assert!(!art.clearing());
        assert_eq!(art.clear_message().unwrap(), "Cleared 1 image.");
        assert!(!art.receive(Update::Image(one.clone(), "stale".into())));
        art.show(None, &[], Some(&one));
        assert!(!queue.has_changed().unwrap());
        assert!(art.paths.is_empty());
        art.show(None, &[], Some(&two));
        assert_eq!(loads(&mut queue), [two]);
        assert_eq!(art.clear_message(), None);
        art.show(None, &[], Some(&one));
        assert_eq!(loads(&mut queue), [one]);
    }

    #[test]
    fn failed_clear_can_be_retried_and_a_disconnected_worker_never_hangs() {
        let (mut art, queue) = artwork();
        art.clear();
        art.receive(Update::Cleared(Err(std::io::Error::other("write failed"))));
        assert!(matches!(art.status, ClearStatus::Failed));
        art.clear();
        assert!(art.clearing());
        art.receive(Update::Cleared(Ok(0)));
        assert_eq!(art.clear_message().unwrap(), "Image cache is empty.");
        drop(queue);
        art.clear();
        assert!(matches!(art.status, ClearStatus::Failed));
    }

    #[test]
    fn gallery_reuses_loaded_posters_and_prioritizes_the_selected_game() {
        let (mut art, mut queue) = artwork();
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
        assert_eq!(loads(&mut queue), ["second", "reward", "first", "third"]);
        art.paths.insert("second".into(), "cached".into());
        art.show(Some(&second), &gallery, Some(&current));
        assert!(!queue.has_changed().unwrap());
        art.show(Some(&third), &gallery, Some(&current));
        assert_eq!(loads(&mut queue), ["third", "reward", "first"]);
        art.show(None, &[], None);
        assert!(loads(&mut queue).is_empty());
        assert!(art.paths.is_empty());
    }
}
