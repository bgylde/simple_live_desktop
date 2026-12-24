use crate::demux::MediaSession;
use simple_live_ffi::{
    CardCover, ChatReader, PlaybackTicket, SiteRequest, StreamReader,
    android_douyu::AndroidDouyu,
    library::{
        ImportPlan, LanAccount, LanBiliAccount, LanPeer, LanReceiver, LanWebDavConfig,
        LegacyTvPlan, LiveLibrary, ReplacementPlan, ZipImport,
    },
    login::{BiliLogin, PendingLanAccount, QrSession},
    overlay::OverlayLayout,
    webdav::{DavPlan, ListBackup},
};
use std::collections::HashMap;
use std::sync::{
    Arc, LazyLock, RwLock,
    atomic::{AtomicU64, Ordering},
};

pub enum HandleValue {
    SiteRequest(Arc<SiteRequest>),
    CardCover(Arc<CardCover>),
    Ticket(Arc<PlaybackTicket>),
    Stream(Arc<StreamReader>),
    Chat(Arc<ChatReader>),
    Douyu(Arc<AndroidDouyu>),
    Overlay(Arc<OverlayLayout>),
    Library(Arc<LiveLibrary>),
    Zip(Arc<ZipImport>),
    ImportPlan(Arc<ImportPlan>),
    ReplacementPlan(Arc<ReplacementPlan>),
    LegacyTvPlan(Arc<LegacyTvPlan>),
    LanReceiver(Arc<LanReceiver>),
    LanPeer(Arc<LanPeer>),
    LanBiliAccount(Arc<LanBiliAccount>),
    LanAccount(Arc<LanAccount>),
    LanWebDavConfig(Arc<LanWebDavConfig>),
    PendingLanAccount(Arc<PendingLanAccount>),
    BiliLogin(Arc<BiliLogin>),
    QrSession(Arc<QrSession>),
    DavPlan(Arc<DavPlan>),
    ListBackup(Arc<ListBackup>),
    Media(Arc<MediaSession>),
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static TABLE: LazyLock<RwLock<HashMap<u64, HandleValue>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

pub fn insert(value: HandleValue) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    TABLE
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, value);
    id
}

pub fn release(id: u64) {
    if id == 0 {
        return;
    }
    let removed = TABLE.write().unwrap_or_else(|e| e.into_inner()).remove(&id);
    if let Some(HandleValue::SiteRequest(req)) = &removed {
        req.cancel();
    } else if let Some(HandleValue::Stream(stream)) = &removed {
        stream.cancel();
    } else if let Some(HandleValue::Chat(chat)) = &removed {
        chat.cancel();
    } else if let Some(HandleValue::LanReceiver(rx)) = &removed {
        rx.stop();
    } else if let Some(HandleValue::Media(media)) = &removed {
        media.cancel();
    }
    drop(removed);
}

pub fn get<T>(id: u64, f: impl FnOnce(&HandleValue) -> Option<T>) -> Option<T> {
    if id == 0 {
        return None;
    }
    let guard = TABLE.read().unwrap_or_else(|e| e.into_inner());
    guard.get(&id).and_then(f)
}

macro_rules! getter {
    ($fn_name:ident, $variant:ident, $ty:ty) => {
        pub fn $fn_name(id: u64) -> Option<Arc<$ty>> {
            get(id, |v| match v {
                HandleValue::$variant(inner) => Some(Arc::clone(inner)),
                _ => None,
            })
        }
    };
}

getter!(site_request, SiteRequest, SiteRequest);
getter!(card_cover, CardCover, CardCover);
getter!(ticket, Ticket, PlaybackTicket);
getter!(stream, Stream, StreamReader);
getter!(chat, Chat, ChatReader);
getter!(douyu, Douyu, AndroidDouyu);
getter!(overlay, Overlay, OverlayLayout);
getter!(library, Library, LiveLibrary);
getter!(zip, Zip, ZipImport);
getter!(import_plan, ImportPlan, ImportPlan);
getter!(replacement_plan, ReplacementPlan, ReplacementPlan);
getter!(legacy_tv_plan, LegacyTvPlan, LegacyTvPlan);
getter!(lan_receiver, LanReceiver, LanReceiver);
getter!(lan_peer, LanPeer, LanPeer);
getter!(lan_bili_account, LanBiliAccount, LanBiliAccount);
getter!(lan_account, LanAccount, LanAccount);
getter!(lan_webdav_config, LanWebDavConfig, LanWebDavConfig);
getter!(pending_lan_account, PendingLanAccount, PendingLanAccount);
getter!(bili_login, BiliLogin, BiliLogin);
getter!(qr_session, QrSession, QrSession);
getter!(dav_plan, DavPlan, DavPlan);
getter!(list_backup, ListBackup, ListBackup);
getter!(media, Media, MediaSession);
