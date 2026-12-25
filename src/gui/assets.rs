use gpui::{AssetSource, Result, SharedString};
use gpui_component_assets::Assets as ComponentAssets;
use std::borrow::Cow;

pub const LOGO: &str = "logos/glosser.svg";
pub const LOGO_BYTES: &[u8] = include_bytes!("../../assets/logos/stream.svg");

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO {
            return Ok(Some(Cow::Borrowed(LOGO_BYTES)));
        }
        ComponentAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = ComponentAssets.list(path)?;
        if LOGO.starts_with(path) {
            assets.push(LOGO.into());
        }
        Ok(assets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_and_component_icons_are_available_together() {
        for path in [LOGO, "icons/settings.svg"] {
            assert!(Assets.list(path).unwrap().iter().any(|item| item == path));
            assert!(!Assets.load(path).unwrap().unwrap().is_empty());
        }
    }
}
