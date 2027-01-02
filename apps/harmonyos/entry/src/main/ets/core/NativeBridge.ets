import native from 'libentry.so';
import {
  AccountSnapshot,
  AppUpdateStatus,
  CardCoverRef,
  CategoryInfo,
  ChatItem,
  ChatUpdate,
  DavAddressInfo,
  DavReview,
  DavSyncResult,
  FollowStatus,
  ImportSummary,
  LanApprovalInfo,
  LanIncomingV3,
  LanPeerInfo,
  LanPendingInfo,
  LanStatus,
  LanSyncedEvent,
  OverlayFrame,
  PendingLanAccountInfo,
  QrLoginData,
  QrMatrix,
  RoomEntry,
  RoomInfo,
  RoomPage,
  SyncReport,
  SyncScope,
  WatchPage,
  WebLoginConfig,
} from './AppModels';

export class BridgeError extends Error {
  public code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

interface RpcEnvelope<T> {
  ok: boolean;
  data?: T;
  error?: string;
  message?: string;
}

class RpcArgs {
  private map: Map<string, Object | null> = new Map();

  public set(key: string, value: Object | null): RpcArgs {
    this.map.set(key, value);
    return this;
  }

  public toJson(): string {
    const rec: Record<string, Object | null> = {};
    this.map.forEach((value: Object | null, key: string) => {
      rec[key] = value;
    });
    return JSON.stringify(rec);
  }
}

function rpcArgs(): RpcArgs {
  return new RpcArgs();
}

export class NativeBridge {
  private static initialized: boolean = false;

  public static init(filesDir: string): boolean {
    if (NativeBridge.initialized) {
      return true;
    }
    NativeBridge.initialized = native.initNative(filesDir);
    return NativeBridge.initialized;
  }

  public static async call<T>(method: string, params?: RpcArgs): Promise<T> {
    const jsonStr = params !== undefined ? params.toJson() : '{}';
    const raw: string = await native.invokeAsync(method, jsonStr);
    return NativeBridge.parse<T>(raw);
  }

  public static callSync<T>(method: string, params?: RpcArgs): T {
    const jsonStr = params !== undefined ? params.toJson() : '{}';
    const raw: string = native.invokeSync(method, jsonStr);
    return NativeBridge.parse<T>(raw);
  }

  private static parse<T>(raw: string): T {
    const env = JSON.parse(raw) as RpcEnvelope<T>;
    if (!env.ok) {
      throw new BridgeError(env.error ?? 'Malformed', env.message ?? env.error ?? 'error');
    }
    return env.data as T;
  }

  public static releaseHandle(handle: number): void {
    if (handle > 0) {
      native.releaseHandle(handle);
    }
  }

  public static coreApiVersion(): number {
    return NativeBridge.callSync<number>('core_api_version');
  }

  public static lowerPlaybackQuality(site: string, current: string, qualities: string[]): string | null {
    return NativeBridge.callSync<string | null>(
      'lower_playback_quality',
      rpcArgs().set('site', site).set('current', current).set('qualities', qualities)
    );
  }

  public static encodeQr(text: string): Promise<QrMatrix> {
    return NativeBridge.call<QrMatrix>('encode_qr', rpcArgs().set('text', text));
  }

  public static checkHarmonyOsUpdate(versionCode: number, abis: string[]): Promise<AppUpdateStatus> {
    return NativeBridge.call<AppUpdateStatus>(
      'check_harmonyos_update',
      rpcArgs().set('versionCode', versionCode).set('abis', abis)
    );
  }

  // ---- SiteRequest ----
  public static reqNew(): number {
    return NativeBridge.callSync<number>('req_new');
  }

  public static reqCancel(req: number): void {
    if (req > 0) {
      NativeBridge.callSync<null>('req_cancel', rpcArgs().set('req', req));
    }
  }

  public static async siteRecommend(req: number, site: string, page: number): Promise<RoomPage> {
    const raw = await NativeBridge.call<Object>(
      'site_recommend',
      rpcArgs().set('req', req).set('site', site).set('page', page)
    );
    return NativeBridge.decodeRoomPageWithCovers(raw);
  }

  public static siteCategories(req: number, site: string): Promise<CategoryInfo[]> {
    return NativeBridge.call<CategoryInfo[]>(
      'site_categories',
      rpcArgs().set('req', req).set('site', site)
    );
  }

  public static async siteCategoryRooms(
    req: number,
    site: string,
    category: CategoryInfo,
    page: number
  ): Promise<RoomPage> {
    const raw = await NativeBridge.call<Object>(
      'site_category_rooms',
      rpcArgs().set('req', req).set('site', site).set('category', category).set('page', page)
    );
    return NativeBridge.decodeRoomPageWithCovers(raw);
  }

  public static async siteSearch(req: number, site: string, keyword: string, page: number): Promise<RoomPage> {
    const raw = await NativeBridge.call<Object>(
      'site_search',
      rpcArgs().set('req', req).set('site', site).set('keyword', keyword).set('page', page)
    );
    return NativeBridge.decodeRoomPageWithCovers(raw);
  }

  public static siteSearchAnchors(req: number, site: string, keyword: string, page: number): Promise<RoomPage> {
    return NativeBridge.call<RoomPage>(
      'site_search_anchors',
      rpcArgs().set('req', req).set('site', site).set('keyword', keyword).set('page', page)
    );
  }

  public static releaseCovers(covers?: Map<string, CardCoverRef>): void {
    covers?.forEach((ref: CardCoverRef) => NativeBridge.releaseHandle(ref.handle));
  }

  public static mergeCovers(current: Map<string, CardCoverRef>, page: RoomPage, reset: boolean): Map<string, CardCoverRef> {
    if (reset) {
      NativeBridge.releaseCovers(current);
      return page.covers ?? new Map<string, CardCoverRef>();
    }
    const merged = new Map<string, CardCoverRef>(current);
    page.covers?.forEach((ref: CardCoverRef, id: string) => {
      const old = merged.get(id);
      if (old !== undefined && old.handle !== ref.handle) {
        NativeBridge.releaseHandle(old.handle);
      }
      merged.set(id, ref);
    });
    return merged;
  }

  private static decodeRoomPageWithCovers(raw: Object): RoomPage {
    const rec = raw as Record<string, Object>;
    const rooms = (rec['rooms'] as RoomInfo[]) ?? [];
    const hasMore = (rec['hasMore'] as boolean) ?? false;
    const covers = new Map<string, CardCoverRef>();
    const rawCovers = rec['covers'] as Object | undefined;
    if (rawCovers !== undefined && rawCovers !== null) {
      const keys = Object.keys(rawCovers);
      for (let i = 0; i < keys.length; i++) {
        const k = keys[i];
        const entry = (rawCovers as Record<string, CardCoverRef>)[k];
        if (entry !== undefined && entry.handle > 0) {
          covers.set(k, entry);
        }
      }
    }
    return { rooms: rooms, hasMore: hasMore, covers: covers };
  }

  public static readCardCover(req: number, coverHandle: number): Promise<ArrayBuffer> {
    return native.readCardCoverAsync(req, coverHandle);
  }

  public static siteResolveShare(req: number, text: string): Promise<RoomInfo | null> {
    return NativeBridge.call<RoomInfo | null>(
      'site_resolve_share',
      rpcArgs().set('req', req).set('text', text)
    );
  }

  public static siteRoomDetail(req: number, site: string, id: string): Promise<RoomInfo> {
    return NativeBridge.call<RoomInfo>(
      'site_room_detail',
      rpcArgs().set('req', req).set('site', site).set('id', id)
    );
  }

  public static siteFollowStatus(req: number, site: string, id: string): Promise<FollowStatus> {
    return NativeBridge.call<FollowStatus>(
      'site_follow_status',
      rpcArgs().set('req', req).set('site', site).set('id', id)
    );
  }

  public static siteOpenRoom(req: number, site: string, id: string): Promise<RoomEntry> {
    return NativeBridge.call<RoomEntry>(
      'site_open_room',
      rpcArgs().set('req', req).set('site', site).set('id', id)
    );
  }

  public static siteSelectQuality(req: number, ticket: number, qualityId: string): Promise<RoomEntry> {
    return NativeBridge.call<RoomEntry>(
      'site_select_quality',
      rpcArgs().set('req', req).set('ticket', ticket).set('qualityId', qualityId)
    );
  }

  // ---- Ticket & Chat ----
  public static ticketLiveStartedAt(ticket: number): Promise<number | null> {
    return NativeBridge.call<number | null>('ticket_live_started_at', rpcArgs().set('ticket', ticket));
  }

  public static ticketIntroduction(ticket: number): Promise<string> {
    return NativeBridge.call<string>('ticket_introduction', rpcArgs().set('ticket', ticket));
  }

  public static ticketVideoCodecs(ticket: number): Promise<string[]> {
    return NativeBridge.call<string[]>('ticket_video_codecs', rpcArgs().set('ticket', ticket));
  }

  public static ticketCopyLink(ticket: number, sourceIndex: number): boolean {
    return native.ticketCopyLink(ticket, sourceIndex);
  }

  public static ticketChat(ticket: number): Promise<Record<string, number>> {
    return NativeBridge.call<Record<string, number>>('ticket_chat', rpcArgs().set('ticket', ticket));
  }

  public static chatConfigureList(
    chat: number,
    revision: number,
    messages: boolean,
    superChats: boolean,
    blocked: string[],
    patterns: string[]
  ): Promise<null> {
    return NativeBridge.call<null>(
      'chat_configure_list',
      rpcArgs()
        .set('chat', chat)
        .set('revision', revision)
        .set('messages', messages)
        .set('superChats', superChats)
        .set('blocked', blocked)
        .set('patterns', patterns)
    );
  }

  public static chatNextUpdate(chat: number): Promise<ChatUpdate> {
    return NativeBridge.call<ChatUpdate>('chat_next_update', rpcArgs().set('chat', chat));
  }

  public static chatCancel(chat: number): void {
    if (chat > 0) {
      NativeBridge.callSync<null>('chat_cancel', rpcArgs().set('chat', chat));
    }
  }

  // ---- Douyu WSS Host ----
  public static douyuInfo(douyu: number): Promise<Record<string, Object>> {
    return NativeBridge.call<Record<string, Object>>('douyu_info', rpcArgs().set('douyu', douyu));
  }

  public static douyuNextAction(douyu: number): Promise<Record<string, Object> | null> {
    return NativeBridge.call<Record<string, Object> | null>('douyu_next_action', rpcArgs().set('douyu', douyu));
  }

  public static douyuOpened(douyu: number, id: number): void {
    NativeBridge.callSync<null>('douyu_opened', rpcArgs().set('douyu', douyu).set('id', id));
  }

  public static douyuBinary(douyu: number, id: number, data: ArrayBuffer): void {
    native.douyuSendBinary(douyu, id, data);
  }

  public static douyuClosed(douyu: number, id: number, code: number): void {
    NativeBridge.callSync<null>('douyu_closed', rpcArgs().set('douyu', douyu).set('id', id).set('code', code));
  }

  public static douyuFailed(douyu: number, id: number, status: number, protocolError: boolean): void {
    NativeBridge.callSync<null>(
      'douyu_failed',
      rpcArgs().set('douyu', douyu).set('id', id).set('status', status).set('protocolError', protocolError)
    );
  }

  // ---- Overlay ----
  public static overlayValidPatterns(patterns: string[]): boolean {
    return NativeBridge.callSync<boolean>('overlay_valid_patterns', rpcArgs().set('patterns', patterns));
  }

  public static overlayCreate(
    widthDp: number,
    heightDp: number,
    fontDp: number,
    areaPercent: number,
    blocked: string[],
    patterns: string[]
  ): number {
    return NativeBridge.callSync<number>(
      'overlay_create',
      rpcArgs()
        .set('widthDp', widthDp)
        .set('heightDp', heightDp)
        .set('fontDp', fontDp)
        .set('areaPercent', areaPercent)
        .set('blocked', blocked)
        .set('patterns', patterns)
    );
  }

  public static overlayPrepare(overlay: number, batchId: number, nowMs: number, items: ChatItem[]): number[] {
    return NativeBridge.callSync<number[]>(
      'overlay_prepare',
      rpcArgs().set('overlay', overlay).set('batchId', batchId).set('nowMs', nowMs).set('items', items)
    );
  }

  public static overlayPlace(overlay: number, batchId: number, nowMs: number, widthsDp: number[]): OverlayFrame {
    return NativeBridge.callSync<OverlayFrame>(
      'overlay_place',
      rpcArgs().set('overlay', overlay).set('batchId', batchId).set('nowMs', nowMs).set('widthsDp', widthsDp)
    );
  }

  // ---- Library ----
  public static libOpen(path: string): Promise<number> {
    return NativeBridge.call<number>('lib_open', rpcArgs().set('path', path));
  }

  public static libRooms(library: number, history: boolean, page: number): Promise<RoomPage> {
    return NativeBridge.call<RoomPage>(
      'lib_rooms',
      rpcArgs().set('library', library).set('history', history).set('page', page)
    );
  }

  public static libWatchHistory(library: number, page: number): Promise<WatchPage> {
    return NativeBridge.call<WatchPage>('lib_watch_history', rpcArgs().set('library', library).set('page', page));
  }

  public static libClearHistory(library: number): Promise<null> {
    return NativeBridge.call<null>('lib_clear_history', rpcArgs().set('library', library));
  }

  public static libFollow(library: number, room: RoomInfo, enabled: boolean): Promise<null> {
    return NativeBridge.call<null>(
      'lib_follow',
      rpcArgs().set('library', library).set('room', room).set('enabled', enabled)
    );
  }

  public static libFollowed(library: number, site: string, id: string): Promise<boolean> {
    return NativeBridge.call<boolean>(
      'lib_followed',
      rpcArgs().set('library', library).set('site', site).set('id', id)
    );
  }

  public static libWatched(library: number, room: RoomInfo): Promise<null> {
    return NativeBridge.call<null>('lib_watched', rpcArgs().set('library', library).set('room', room));
  }

  public static libForget(library: number, site: string, id: string): Promise<null> {
    return NativeBridge.call<null>(
      'lib_forget',
      rpcArgs().set('library', library).set('site', site).set('id', id)
    );
  }

  public static libKeywords(library: number): Promise<string[]> {
    return NativeBridge.call<string[]>('lib_keywords', rpcArgs().set('library', library));
  }

  public static libSaveKeywords(library: number, data: string): Promise<null> {
    return NativeBridge.call<null>('lib_save_keywords', rpcArgs().set('library', library).set('data', data));
  }

  public static libSaveFavoriteTags(library: number, expected: string, data: string): Promise<null> {
    return NativeBridge.call<null>(
      'lib_save_favorite_tags',
      rpcArgs().set('library', library).set('expected', expected).set('data', data)
    );
  }

  public static libExportList(library: number, collection: string): Promise<string> {
    return NativeBridge.call<string>(
      'lib_export_list',
      rpcArgs().set('library', library).set('collection', collection)
    );
  }

  public static libPreview(library: number, collection: string, data: string): Promise<ImportSummary> {
    return NativeBridge.call<ImportSummary>(
      'lib_preview',
      rpcArgs().set('library', library).set('collection', collection).set('data', data)
    );
  }

  public static libMerge(library: number, plan: number): Promise<number> {
    return NativeBridge.call<number>('lib_merge', rpcArgs().set('library', library).set('plan', plan));
  }

  public static libPrepareReplacement(plan: number): Promise<number> {
    return NativeBridge.call<number>('lib_prepare_replacement', rpcArgs().set('plan', plan));
  }

  public static libReplace(library: number, plan: number): Promise<number> {
    return NativeBridge.call<number>('lib_replace', rpcArgs().set('library', library).set('plan', plan));
  }

  public static libUndo(library: number): Promise<number> {
    return NativeBridge.call<number>('lib_undo', rpcArgs().set('library', library));
  }

  public static libLocalChangeSeq(library: number): Promise<number> {
    return NativeBridge.call<number>('lib_local_change_seq', rpcArgs().set('library', library));
  }

  public static libLastUndoSummary(library: number): Promise<string | null> {
    return NativeBridge.call<string | null>('lib_last_undo_summary', rpcArgs().set('library', library));
  }

  public static libListBackup(library: number): Promise<number> {
    return NativeBridge.call<number>('lib_list_backup', rpcArgs().set('library', library));
  }

  public static backupReadChunk(backup: number): Promise<ArrayBuffer> {
    return native.backupReadChunkAsync(backup);
  }

  // ---- Zip ----
  public static zipNew(): number {
    return NativeBridge.callSync<number>('zip_new');
  }

  public static zipAppend(zip: number, chunk: ArrayBuffer): Promise<void> {
    return native.zipAppendAsync(zip, chunk);
  }

  public static zipFinish(zip: number): Promise<string[]> {
    return NativeBridge.call<string[]>('zip_finish', rpcArgs().set('zip', zip));
  }

  public static zipApplyAll(zip: number, library: number, overlay: boolean): Promise<SyncReport> {
    return NativeBridge.call<SyncReport>(
      'zip_apply_all',
      rpcArgs().set('zip', zip).set('library', library).set('overlay', overlay)
    );
  }

  public static zipPreview(zip: number, library: number, collection: string): Promise<ImportSummary> {
    return NativeBridge.call<ImportSummary>(
      'zip_preview',
      rpcArgs().set('zip', zip).set('library', library).set('collection', collection)
    );
  }

  // ---- Accounts ----
  public static accountSnapshot(site: string): AccountSnapshot {
    return NativeBridge.callSync<AccountSnapshot>('account_snapshot', rpcArgs().set('site', site));
  }

  public static allAccountSnapshots(): AccountSnapshot[] {
    return NativeBridge.callSync<AccountSnapshot[]>('all_account_snapshots');
  }

  public static accountWebConfig(site: string): WebLoginConfig {
    return NativeBridge.callSync<WebLoginConfig>('account_web_config', rpcArgs().set('site', site));
  }

  public static accountValidateCookies(site: string, rawCookie: string): boolean {
    return NativeBridge.callSync<boolean>(
      'account_validate_cookies',
      rpcArgs().set('site', site).set('rawCookie', rawCookie)
    );
  }

  public static accountSignOut(site: string): Promise<null> {
    return NativeBridge.call<null>('account_sign_out', rpcArgs().set('site', site));
  }

  public static accountRestore(req: number, site: string, cachedName: string | null): Promise<AccountSnapshot> {
    return NativeBridge.call<AccountSnapshot>(
      'account_restore',
      rpcArgs().set('req', req).set('site', site).set('cachedName', cachedName)
    );
  }

  public static accountVerify(req: number, site: string, cachedName: string | null): Promise<AccountSnapshot> {
    return NativeBridge.call<AccountSnapshot>(
      'account_verify',
      rpcArgs().set('req', req).set('site', site).set('cachedName', cachedName)
    );
  }

  public static accountLoginCookie(req: number, site: string, cookie: string): Promise<AccountSnapshot> {
    return NativeBridge.call<AccountSnapshot>(
      'account_login_cookie',
      rpcArgs().set('req', req).set('site', site).set('cookie', cookie)
    );
  }

  public static accountQrBegin(req: number, site: string): Promise<QrLoginData> {
    return NativeBridge.call<QrLoginData>('account_qr_begin', rpcArgs().set('req', req).set('site', site));
  }

  public static accountQrPoll(req: number, session: number): Promise<string> {
    return NativeBridge.call<string>('account_qr_poll', rpcArgs().set('req', req).set('session', session));
  }

  // ---- LAN Sync V2/V3 ----
  public static lanStartV2(
    library: number,
    name: string,
    platform: string,
    version: string,
    askBeforeWrite: boolean
  ): Promise<number> {
    return NativeBridge.call<number>(
      'lan_start_v2',
      rpcArgs()
        .set('library', library)
        .set('name', name)
        .set('platform', platform)
        .set('version', version)
        .set('askBeforeWrite', askBeforeWrite)
    );
  }

  public static lanStop(receiver: number): void {
    if (receiver > 0) {
      NativeBridge.callSync<null>('lan_stop', rpcArgs().set('receiver', receiver));
    }
  }

  public static lanStatus(receiver: number): Promise<LanStatus> {
    return NativeBridge.call<LanStatus>('lan_status', rpcArgs().set('receiver', receiver));
  }

  public static lanDevices(receiver: number): Promise<LanPeerInfo[]> {
    return NativeBridge.call<LanPeerInfo[]>('lan_devices', rpcArgs().set('receiver', receiver));
  }

  public static lanRefresh(receiver: number): Promise<null> {
    return NativeBridge.call<null>('lan_refresh', rpcArgs().set('receiver', receiver));
  }

  public static lanSetAskBeforeWrite(receiver: number, ask: boolean): Promise<null> {
    return NativeBridge.call<null>(
      'lan_set_ask_before_write',
      rpcArgs().set('receiver', receiver).set('ask', ask)
    );
  }

  public static lanPollSyncedEvents(receiver: number): Promise<LanSyncedEvent[]> {
    return NativeBridge.call<LanSyncedEvent[]>('lan_poll_synced_events', rpcArgs().set('receiver', receiver));
  }

  public static lanPeekApproval(receiver: number): Promise<LanApprovalInfo | null> {
    return NativeBridge.call<LanApprovalInfo | null>('lan_peek_approval', rpcArgs().set('receiver', receiver));
  }

  public static lanRespondApproval(receiver: number, allow: boolean): Promise<boolean> {
    return NativeBridge.call<boolean>(
      'lan_respond_approval',
      rpcArgs().set('receiver', receiver).set('allow', allow)
    );
  }

  public static lanPeekAccountPull(receiver: number): Promise<Record<string, Object> | null> {
    return NativeBridge.call<Record<string, Object> | null>(
      'lan_peek_account_pull',
      rpcArgs().set('receiver', receiver)
    );
  }

  public static lanRespondAccountPull(receiver: number, allow: boolean): Promise<boolean> {
    return NativeBridge.call<boolean>(
      'lan_respond_account_pull',
      rpcArgs().set('receiver', receiver).set('allow', allow)
    );
  }

  public static lanPullSiteAccount(
    req: number,
    peer: number,
    site: string,
    localName: string
  ): Promise<Record<string, Object>> {
    return NativeBridge.call<Record<string, Object>>(
      'lan_pull_site_account',
      rpcArgs().set('req', req).set('peer', peer).set('site', site).set('localName', localName)
    );
  }

  public static lanPeekPending(receiver: number): Promise<LanPendingInfo | null> {
    return NativeBridge.call<LanPendingInfo | null>('lan_peek_pending', rpcArgs().set('receiver', receiver));
  }

  public static lanIgnoreNext(receiver: number): Promise<boolean> {
    return NativeBridge.call<boolean>('lan_ignore_next', rpcArgs().set('receiver', receiver));
  }

  public static lanReceiveNextV3(receiver: number, library: number): Promise<LanIncomingV3 | null> {
    return NativeBridge.call<LanIncomingV3 | null>(
      'lan_receive_next_v3',
      rpcArgs().set('receiver', receiver).set('library', library)
    );
  }

  public static lanAcceptWebDavConfig(config: number): Promise<Record<string, Object>> {
    return NativeBridge.call<Record<string, Object>>('lan_accept_webdav_config', rpcArgs().set('config', config));
  }

  public static lanPeer(req: number, address: string): Promise<LanPeerInfo> {
    return NativeBridge.call<LanPeerInfo>('lan_peer', rpcArgs().set('req', req).set('address', address));
  }

  public static lanVerifyPeer(req: number, peer: number): Promise<LanPeerInfo> {
    return NativeBridge.call<LanPeerInfo>('lan_verify_peer', rpcArgs().set('req', req).set('peer', peer));
  }

  public static lanSyncV2(
    req: number,
    peer: number,
    library: number,
    scope: SyncScope,
    mode: string,
    localName: string,
    localPlatform: string,
    localVersion: string
  ): Promise<SyncReport> {
    return NativeBridge.call<SyncReport>(
      'lan_sync_v2',
      rpcArgs()
        .set('req', req)
        .set('peer', peer)
        .set('library', library)
        .set('scope', scope)
        .set('mode', mode)
        .set('localName', localName)
        .set('localPlatform', localPlatform)
        .set('localVersion', localVersion)
    );
  }

  public static lanSendList(
    req: number,
    peer: number,
    library: number,
    collection: string,
    overlay: boolean
  ): Promise<null> {
    return NativeBridge.call<null>(
      'lan_send_list',
      rpcArgs()
        .set('req', req)
        .set('peer', peer)
        .set('library', library)
        .set('collection', collection)
        .set('overlay', overlay)
    );
  }

  public static lanSendFollowAndTags(req: number, peer: number, library: number, overlay: boolean): Promise<null> {
    return NativeBridge.call<null>(
      'lan_send_follow_and_tags',
      rpcArgs().set('req', req).set('peer', peer).set('library', library).set('overlay', overlay)
    );
  }

  public static lanSendSiteAccount(req: number, peer: number, site: string): Promise<null> {
    return NativeBridge.call<null>(
      'lan_send_site_account',
      rpcArgs().set('req', req).set('peer', peer).set('site', site)
    );
  }

  public static lanSendWebDavConfig(req: number, peer: number, url: string, username: string): Promise<null> {
    return NativeBridge.call<null>(
      'lan_send_webdav_config',
      rpcArgs().set('req', req).set('peer', peer).set('url', url).set('username', username)
    );
  }

  public static lanVerifyAccount(req: number, account: number): Promise<PendingLanAccountInfo> {
    return NativeBridge.call<PendingLanAccountInfo>(
      'lan_verify_account',
      rpcArgs().set('req', req).set('account', account)
    );
  }

  public static lanAcceptAccount(pending: number): Promise<AccountSnapshot> {
    return NativeBridge.call<AccountSnapshot>('lan_accept_account', rpcArgs().set('pending', pending));
  }

  // ---- WebDAV ----
  public static davValidateAddress(req: number, input: string): Promise<DavAddressInfo> {
    return NativeBridge.call<DavAddressInfo>('dav_validate_address', rpcArgs().set('req', req).set('input', input));
  }

  public static davTestConnection(
    req: number,
    address: string,
    user: string,
    password: string
  ): Promise<DavAddressInfo> {
    return NativeBridge.call<DavAddressInfo>(
      'dav_test_connection',
      rpcArgs().set('req', req).set('address', address).set('user', user).set('password', password)
    );
  }

  public static davSync(
    req: number,
    library: number,
    address: string,
    user: string,
    mode: string,
    allowReplaceLegacyExtras: boolean,
    collection: string | null
  ): Promise<DavSyncResult> {
    return NativeBridge.call<DavSyncResult>(
      'dav_sync',
      rpcArgs()
        .set('req', req)
        .set('library', library)
        .set('address', address)
        .set('user', user)
        .set('mode', mode)
        .set('allowReplaceLegacyExtras', allowReplaceLegacyExtras)
        .set('collection', collection)
    );
  }

  public static davDownloadZip(req: number, address: string, user: string): Promise<number> {
    return NativeBridge.call<number>(
      'dav_download_zip',
      rpcArgs().set('req', req).set('address', address).set('user', user)
    );
  }

  public static davPreview(
    req: number,
    library: number,
    address: string,
    user: string,
    collection: string | null
  ): Promise<DavReview> {
    return NativeBridge.call<DavReview>(
      'dav_preview',
      rpcArgs()
        .set('req', req)
        .set('library', library)
        .set('address', address)
        .set('user', user)
        .set('collection', collection)
    );
  }

  public static davRestore(plan: number, library: number, collection: string): Promise<ImportSummary> {
    return NativeBridge.call<ImportSummary>(
      'dav_restore',
      rpcArgs().set('plan', plan).set('library', library).set('collection', collection)
    );
  }

  public static davUpload(req: number, plan: number): Promise<null> {
    return NativeBridge.call<null>('dav_upload', rpcArgs().set('req', req).set('plan', plan));
  }

  public static davSetPassword(password: string): Promise<null> {
    return NativeBridge.call<null>('dav_vault_set_password', rpcArgs().set('password', password));
  }

  public static davHasPassword(): boolean {
    return NativeBridge.callSync<boolean>('dav_vault_has_password');
  }

  public static davClearPassword(): Promise<null> {
    return NativeBridge.call<null>('dav_vault_clear_password');
  }

  // ---- Native Player ----
  public static playerSetEventCallback(cb?: (jsonPayload: string) => void): void {
    if (cb === undefined) {
      native.playerSetEventCallback();
    } else {
      native.playerSetEventCallback(cb);
    }
  }

  public static playerSetSurface(surfaceId: string): void {
    native.playerSetSurface(surfaceId);
  }

  public static playerDetachSurface(): void {
    native.playerDetachSurface();
  }

  public static playerSetBufferProfile(
    targetMs: number,
    resumeMs: number,
    catchUpStartMs: number,
    catchUpStopMs: number,
    maxDropAheadMs: number
  ): void {
    native.playerSetBufferProfile(targetMs, resumeMs, catchUpStartMs, catchUpStopMs, maxDropAheadMs);
  }

  public static playerSetVolume(volume: number): void {
    native.playerSetVolume(volume);
  }

  public static playerSetMuted(muted: boolean): void {
    native.playerSetMuted(muted);
  }

  public static playerSetPaused(paused: boolean): void {
    native.playerSetPaused(paused);
  }

  public static playerSetPreferSoftware(preferSoftware: boolean): void {
    native.playerSetPreferSoftware(preferSoftware);
  }

  public static playerOpen(ticketHandle: number, sourceIndex: number): Promise<string> {
    return native.playerOpenAsync(ticketHandle, sourceIndex);
  }

  public static playerStop(): void {
    native.playerStop();
  }

  public static playerGetStats(): string {
    return native.playerGetStats();
  }

  public static setClipboardCallback(cb: (url: string) => void): void {
    native.setClipboardCallback(cb);
  }
}
