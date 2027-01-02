use simple_live_sites::{LiveSite, Quality, Source as Track};
use simple_live_store::Store;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct SwitchRoomItem {
    pub site: String,
    pub site_label: String,
    pub id: String,
    pub anchor: String,
    pub title: String,
    pub live: Option<bool>,
}

pub type SwitchRoomCallback = Arc<dyn Fn(String, String) + Send + Sync>;
pub type FavoritesProvider = Arc<dyn Fn() -> Vec<SwitchRoomItem> + Send + Sync>;

pub struct Station {
    pub site: Arc<dyn LiveSite>,
    pub room: simple_live_sites::Room,
    pub qualities: Vec<Quality>,
    pub sources: Vec<Track>,
    pub favorite: bool,
    pub store: Arc<Mutex<Store>>,
    pub page_url: String,
    pub chat_params: Option<simple_live_sites::Interaction>,
}

impl Station {
    pub(crate) fn window_title(&self) -> String {
        simple_live_fluent::caption::window_title(format_args!(
            "{}  —  {}",
            self.room.title, self.room.anchor
        ))
    }

    pub(crate) fn saved(&self) -> simple_live_store::Room {
        let r = &self.room;
        simple_live_store::Room {
            site: r.site.clone(),
            id: r.id.clone(),
            anchor: r.anchor.clone(),
            title: r.title.clone(),
            cover: r.cover.clone(),
            avatar: r.avatar.clone(),
        }
    }
}
