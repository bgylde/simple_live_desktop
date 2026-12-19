use simple_live_sites::{LiveSite, Quality, Source as Track};
use simple_live_store::Store;
use std::sync::{Arc, Mutex};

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
