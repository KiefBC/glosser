use crate::{model::Campaign, Glosser};
use futures::{stream, StreamExt};
use gpui::Context;
use std::{collections::HashMap, path::PathBuf, time::Duration};
use tokio::sync::{mpsc, watch};
use twitch_miner::core::cache::ImageCache;

pub struct Artwork {
    requests: watch::Sender<Vec<String>>,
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
            paths: HashMap::new(),
        }
    }

    pub fn show(&mut self, campaign: Option<&Campaign>) {
        let mut urls = Vec::new();
        if let Some(campaign) = campaign {
            for url in campaign
                .cover
                .iter()
                .chain(campaign.drops.iter().flat_map(|d| &d.images))
            {
                if !urls.contains(url) {
                    urls.push(url.clone());
                }
            }
        }
        if *self.requests.borrow() != urls {
            self.paths.retain(|url, _| urls.contains(url));
            self.requests.send_replace(urls);
        }
    }
}
