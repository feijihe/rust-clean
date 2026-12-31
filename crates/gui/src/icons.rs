use super::{Software, ico};
use ::image::{Frame, RgbaImage};
use gpui_kit::{
    component::{ActiveTheme, h_flex},
    *,
};
use rc_platform_windows::icons::{IconSource, SIZE};
use std::{collections::HashSet, sync::Arc};

struct AppIcon;

impl Asset for AppIcon {
    type Source = IconSource;
    type Output = Option<Arc<RenderImage>>;

    // GPUI runs this future on the background executor and caches even a miss.
    fn load(
        source: IconSource,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        decode(source)
    }
}

async fn decode(source: IconSource) -> Option<Arc<RenderImage>> {
    let pixels = RgbaImage::from_raw(SIZE, SIZE, source.load_bgra()?)?;
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

#[derive(Default)]
pub struct Icons {
    requested: HashSet<IconSource>,
}

impl Icons {
    pub fn show(&mut self, app: &Software, window: &mut Window, cx: &mut App) -> Div {
        let source = IconSource::from(app);
        let image = window.use_asset::<AppIcon>(&source, cx);
        self.requested.insert(source);
        let slot = h_flex().size(px(32.)).flex_shrink_0().justify_center();
        match image {
            Some(Some(image)) => slot.child(img(image).size(px(26.))),
            None => slot,
            Some(None) => {
                let t = cx.theme();
                let badge = slot
                    .rounded_md()
                    .border_1()
                    .border_color(t.border)
                    .bg(t.background)
                    .text_color(t.muted_foreground)
                    .font_weight(FontWeight::SEMIBOLD);
                match app.name.chars().find(|c| c.is_alphanumeric()) {
                    Some(c) => badge.child(c.to_ascii_uppercase().to_string()),
                    None => badge.child(ico("package")),
                }
            }
        }
    }

    // A vendor may replace a file in place. Invalidate both hits and misses when
    // refreshing the inventory, and release any uploaded textures.
    pub fn clear(&mut self, cx: &mut App) {
        for source in self.requested.drain() {
            if let Some(Some(image)) = cx.fetch_asset::<AppIcon>(&source) {
                cx.drop_image(image, None);
            }
            cx.remove_asset::<AppIcon>(&source);
        }
    }
}
