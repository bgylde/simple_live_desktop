import { image } from '@kit.ImageKit';
import { PlaybackChoice } from '../common/PlaybackChoice';
import { showToast } from '../common/Feedback';
import {
  BufferProfileConfig,
  ChatDetailRow,
  ChatDecoration,
  ChatImageSpan,
  QualityInfo,
  RoomInfo,
  SourceInfo,
  argbToCssHex,
  audienceLabel,
  chooseStartingQuality,
  elapsedClock,
  errorLabel,
  getBufferProfile,
  getPlatformInfo,
  platformMediaRes,
  roomWebUrl,
  copySensitiveText,
  VIDEO_SCALES,
  videoScaleLabel,
  BUFFER_PROFILES,
  registerRoomBackHandler,
  withAlpha,
} from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { AdaptiveLayout } from '../../core/AdaptiveLayout';
import { BackgroundMediaManager } from '../../core/BackgroundMediaManager';
import { DouyuWsBridge } from '../../core/DouyuWsBridge';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { PlaybackRecoveryPlanner } from '../../core/PlaybackRecovery';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { DanmakuFeed, DanmakuOverlayView, EmotePixelCache } from '../../danmaku/DanmakuOverlayView';

interface ChatRowItem {
  id: number;
  user: string;
  text: string;
  color: string;
  useSystemColor: boolean;
  isSc: boolean;
  priceLabel: string;
  messageId?: string;
  placeholder?: boolean;
  blockable?: boolean;
  spans?: ChatImageSpan[];
}

interface InlineChatPart {
  text?: string;
  emote?: image.PixelMap;
}

function isNearWhiteArgb(argb: number): boolean {
  const u = argb >>> 0;
  const r = (u >>> 16) & 0xff;
  const g = (u >>> 8) & 0xff;
  const b = u & 0xff;
  return (0.299 * r + 0.587 * g + 0.114 * b) >= 190;
}

interface ScPinItem {
  id: string;
  user: string;
  text: string;
  priceLabel: string;
  placeholder: boolean;
  color: string;
  bottomColor: string;
  endTime: number;
  overlayUntil: number;
}

interface PlayerEventMsg {
  type: string;
  phase?: string;
  width?: number;
  height?: number;
  stage?: string;
  reason?: string;
  detail?: string;
  stats?: Record<string, Object>;
}

@Component
export struct LiveRoomPage {
  @Prop room: RoomInfo = {
    site: 'bilibili',
    id: '',
    title: '',
    anchor: '',
    cover: '',
    avatar: '',
    online: 0,
    live: true,
  };
  public onBack: () => void = () => {};
  public onSwitchRoom: (room: RoomInfo) => void = () => {};

  @StorageProp('sl_phone_player') @Watch('updateFullscreen') phonePlayer: boolean = false;
  @StorageProp('sl_is_landscape') isLandscape: boolean = false;
  @StorageProp('sl_is_dual_pane') isDualPane: boolean = false;
  @StorageProp('sl_half_folded') isHalfFolded: boolean = false;
  @StorageProp('sl_fold_vertical') foldVertical: boolean = false;
  @StorageProp('sl_fold_start') foldStart: number = 0;
  @StorageProp('sl_fold_gap') foldGap: number = 0;
  @StorageProp('sl_is_2in1') is2in1: boolean = false;
  @StorageProp('sl_safe_top') safeTop: number = 0;
  @StorageProp('sl_safe_bottom') safeBottom: number = 0;
  @StorageProp('sl_safe_left') safeLeft: number = 0;
  @StorageProp('sl_safe_right') safeRight: number = 0;

  @State private phase: string = 'preparing';
  @State private statusMessage: string = '正在获取直播线路…';
  @State private errorText: string = '';
  @State private paused: boolean = false;
  @State private muted: boolean = false;
  @State private volume: number = 1.0;
  @State private locked: boolean = false;
  @State private showControls: boolean = true;
  @State private fullscreen: boolean = false;
  @State private portrait: boolean = false;
  @State private portraitScale: string = AppSettings.shared().portraitScale;
  @State private portraitMessages: string = AppSettings.shared().portraitMessages;
  @State private gestureHint: string = '';
  @State private closeAt: number = 0;
  private previousMessages: string = 'chat';
  private directionOverride: string = '';
  private appliedDirection: string = '';
  private sizeKnown: boolean = false;
  private originalBrightness: number = -1;
  private roomBrightness: number = -1;
  private dragStart: number = 0;
  private adjustingBrightness: boolean = false;
  @State private followed: boolean = false;
  @State private intro: string = '';
  @State private startedAt: number | null = null;
  @State private elapsedSec: number = 0;

  @State private qualities: QualityInfo[] = [];
  @State private sources: SourceInfo[] = [];
  @State private selectedQualityId: string = '';
  @State private selectedSourceIdx: number = 0;

  @State private videoWidth: number = 16;
  @State private videoHeight: number = 9;
  @State private stageWidth: number = 16;
  @State private stageHeight: number = 9;
  @State private backgroundListening: boolean = false;
  @State private backgroundPending: boolean = false;
  @State private statsText: string = '';
  @State private diagnosticsOn: boolean = AppSettings.shared().diagnosticsEnabled;
  @State private videoScale: string = AppSettings.shared().videoScale;
  @State private bufferProfileId: string = AppSettings.shared().bufferProfile;
  @State private danmakuEnabled: boolean = AppSettings.shared().danmakuEnabled;
  @State private danmakuSettingsVersion: number = 0;
  @State private danmakuBatchVersion: number = 0;

  @State private chatRows: ChatRowItem[] = [];
  @State private pinnedSc: ScPinItem[] = [];
  @State private blockedWords: string[] = [];
  @State private activePanelTab: number = 0;
  @State private chatAutoFollow: boolean = true;
  @State private followRooms: RoomInfo[] = [];
  @State private followFilter: string = 'live';
  @State private followLoading: boolean = false;
  private followReq: number = 0;

  @State private activeSheet: string = '';
  @State private sheetOpen: boolean = false;
  @State private snapshotPixelMap: image.PixelMap | null = null;

  private xComponentController: XComponentController = new XComponentController();
  private readonly pipSupported: boolean = BackgroundMediaManager.supportsPiP();
  private chatScroller: Scroller = new Scroller();
  private floatingScroller: Scroller = new Scroller();
  private followFloating: boolean = true;
  private surfaceId: string = '';
  private openReq: number = 0;
  private streamVersion: number = 0;
  private chatVersion: number = 0;
  private ticketHandle: number = 0;
  private chatHandle: number = 0;
  private douyuBridge: DouyuWsBridge = new DouyuWsBridge();
  private recovery: PlaybackRecoveryPlanner = new PlaybackRecoveryPlanner();
  private danmakuFeed: DanmakuFeed = new DanmakuFeed();
  private emoteCache: EmotePixelCache = new EmotePixelCache();
  private chatRowSeq: number = 0;
  private chatRunning: boolean = false;
  private elapsedTimer: number = -1;
  private hideControlsTimer: number = -1;
  private chatScrollTimer: number = -1;
  private lastVisibleChatEnd: number = 0;
  private userDraggingChat: boolean = false;
  private closed: boolean = false;
  private playingElapsedSec: number = 0;
  private autoSwitchChecked: boolean = false;

  aboutToAppear(): void {
    this.closed = false;
    this.originalBrightness = AdaptiveLayout.shared().windowBrightness();
    registerRoomBackHandler(() => this.handleRoomBack());
    AdaptiveLayout.shared().setKeepScreenOn(true);
    BackgroundMediaManager.shared().activateRoom(this.room,
      () => this.setPaused(false),
      () => this.setPaused(true)
    );
    if (!this.is2in1 && (AppSettings.shared().autoFullscreen || AppSettings.shared().defaultWatchMode === 'portrait')) {
      this.toggleFullscreen(true);
    }
    this.applyBufferProfile();
    NativeBridge.playerSetMuted(this.muted);
    NativeBridge.playerSetPreferSoftware(AppSettings.shared().preferSoftwareDecode);
    NativeBridge.playerSetEventCallback((payload: string) => this.handlePlayerEvent(payload));
    this.elapsedTimer = setInterval(() => {
      this.elapsedSec++;
      this.pruneExpiredSc();
      if (this.phase === 'playing' && !this.paused) {
        const intervalMin = AppSettings.shared().autoSwitchIntervalMinutes;
        if (intervalMin > 0) {
          this.playingElapsedSec++;
          if (this.playingElapsedSec >= intervalMin * 60) {
            this.playingElapsedSec = 0;
            this.autoSwitchToNext('已自动切换至下一个直播间');
          }
        }
      }
      if (this.closeAt > 0 && Date.now() >= this.closeAt) {
        this.closeAt = 0;
        this.onBack();
      }
    }, 1000);
    this.loadMetaAndOpen();
  }

  aboutToDisappear(): void {
    this.closed = true;
    registerRoomBackHandler(null);
    if (this.elapsedTimer >= 0) {
      clearInterval(this.elapsedTimer);
      this.elapsedTimer = -1;
    }
    if (this.hideControlsTimer >= 0) {
      clearTimeout(this.hideControlsTimer);
      this.hideControlsTimer = -1;
    }
    if (this.chatScrollTimer >= 0) {
      clearTimeout(this.chatScrollTimer);
      this.chatScrollTimer = -1;
    }
    this.stopChat();
    this.emoteCache.clear();
    if (this.followReq > 0) {
      NativeBridge.reqCancel(this.followReq);
      NativeBridge.releaseHandle(this.followReq);
      this.followReq = 0;
    }
    NativeBridge.playerSetEventCallback();
    NativeBridge.playerStop();
    NativeBridge.playerDetachSurface();
    this.cancelRoomRequest();
    if (this.ticketHandle > 0) {
      NativeBridge.releaseHandle(this.ticketHandle);
      this.ticketHandle = 0;
    }
    if (this.snapshotPixelMap !== null) {
      try {
        this.snapshotPixelMap.release();
      } catch {
        // ignore
      }
      this.snapshotPixelMap = null;
    }
    BackgroundMediaManager.shared().deactivate();
    AdaptiveLayout.shared().setKeepScreenOn(false);
    AdaptiveLayout.shared().setSystemBarVisible(true);
    AdaptiveLayout.shared().setFullscreenOrientation('auto');
    if (this.roomBrightness >= 0) {
      AdaptiveLayout.shared().setWindowBrightness(this.originalBrightness);
    }
  }

  private async loadMetaAndOpen(): Promise<void> {
    try {
      const words = await SyncCoordinator.shared().keywords();
      if (this.closed) {
        return;
      }
      this.blockedWords = words;
      this.danmakuSettingsVersion++;
      const followed = await SyncCoordinator.shared().isFollowed(this.room.site, this.room.id);
      if (this.closed) {
        return;
      }
      this.followed = followed;
      SyncCoordinator.shared().recordWatch(this.room);
    } catch {
      // ignore
    }
    await this.openRoomTicket(false);
  }

  private cancelRoomRequest(): void {
    this.streamVersion++;
    if (this.openReq > 0) {
      NativeBridge.reqCancel(this.openReq);
      NativeBridge.releaseHandle(this.openReq);
      this.openReq = 0;
    }
  }

  private async openRoomTicket(isRefresh: boolean): Promise<void> {
    if (this.closed) {
      return;
    }
    this.errorText = '';
    this.phase = 'preparing';
    this.statusMessage = isRefresh ? '正在刷新播放地址…' : '正在进入直播间…';
    this.cancelRoomRequest();
    const req = NativeBridge.reqNew();
    this.openReq = req;
    try {
      const entry = await NativeBridge.siteOpenRoom(req, this.room.site, this.room.id);
      if (this.closed || this.openReq !== req) {
        if (entry.ticket > 0) {
          NativeBridge.releaseHandle(entry.ticket);
        }
        return;
      }
      if (entry.ticket <= 0) {
        this.phase = 'failed';
        this.errorText = '该直播间需要进一步验证或暂不可播';
        return;
      }
      if (this.ticketHandle > 0) {
        NativeBridge.releaseHandle(this.ticketHandle);
      }
      this.ticketHandle = entry.ticket;
      this.qualities = entry.qualities;
      this.sources = entry.sources;
      const startedAt = await NativeBridge.ticketLiveStartedAt(entry.ticket);
      if (this.closed || this.openReq !== req) {
        return;
      }
      const intro = await NativeBridge.ticketIntroduction(entry.ticket);
      if (this.closed || this.openReq !== req) {
        return;
      }
      this.startedAt = startedAt;
      this.intro = intro;

      if (!isRefresh && this.qualities.length > 1) {
        const ids = this.qualities.map((q: QualityInfo) => q.id);
        const preferred = chooseStartingQuality(
          this.room.site,
          AppSettings.shared().defaultQuality,
          ids,
          (s: string, cur: string, list: string[]) => NativeBridge.lowerPlaybackQuality(s, cur, list)
        );
        if (preferred !== null) {
          const switched = await NativeBridge.siteSelectQuality(req, entry.ticket, preferred);
          if (this.closed || this.openReq !== req) {
            if (switched.ticket > 0) {
              NativeBridge.releaseHandle(switched.ticket);
            }
            return;
          }
          if (switched.ticket > 0) {
            NativeBridge.releaseHandle(this.ticketHandle);
            this.ticketHandle = switched.ticket;
            this.sources = switched.sources;
            this.selectedQualityId = preferred;
          }
        }
      }
      if (this.selectedQualityId.length === 0 && this.qualities.length > 0) {
        this.selectedQualityId = this.qualities[0].id;
      }
      this.selectedSourceIdx = 0;
      this.recovery.beginSession(0, this.sources.length, isRefresh);
      this.startStream(0);
      this.startChat();
    } catch (e) {
      if (this.closed || this.openReq !== req) {
        return;
      }
      const code = e instanceof BridgeError ? e.code : 'Network';
      this.phase = 'failed';
      this.errorText = errorLabel(code);
      if (code === 'Offline') {
        this.maybeAutoSwitchOnOffline();
      }
    } finally {
      if (this.openReq === req) {
        NativeBridge.releaseHandle(req);
        this.openReq = 0;
      }
    }
  }

  private async switchQuality(qualityId: string): Promise<void> {
    if (this.ticketHandle <= 0) {
      return;
    }
    this.closeSheet();
    this.cancelRoomRequest();
    const req = NativeBridge.reqNew();
    this.openReq = req;
    try {
      const entry = await NativeBridge.siteSelectQuality(req, this.ticketHandle, qualityId);
      if (this.closed || this.openReq !== req || entry.ticket <= 0) {
        if (entry.ticket > 0) {
          NativeBridge.releaseHandle(entry.ticket);
        }
        return;
      }
      NativeBridge.releaseHandle(this.ticketHandle);
      this.ticketHandle = entry.ticket;
      this.selectedQualityId = qualityId;
      this.sources = entry.sources;
      this.selectedSourceIdx = 0;
      this.recovery.beginSession(0, this.sources.length, true);
      this.startStream(0);
    } catch (e) {
      if (this.closed || this.openReq !== req) {
        return;
      }
      const code = e instanceof BridgeError ? e.code : 'Network';
      showToast(this.getUIContext(), errorLabel(code));
    } finally {
      if (this.openReq === req) {
        NativeBridge.releaseHandle(req);
        this.openReq = 0;
      }
    }
  }

  private currentQualityLabel(): string {
    for (let i = 0; i < this.qualities.length; i++) {
      if (this.qualities[i].id === this.selectedQualityId) {
        return this.qualities[i].label;
      }
    }
    return '画质';
  }

  private async startStream(sourceIdx: number): Promise<void> {
    if (this.closed || this.ticketHandle <= 0) {
      return;
    }
    const version = ++this.streamVersion;
    this.selectedSourceIdx = sourceIdx;
    this.paused = false;
    this.statsText = '';
    this.errorText = '';
    this.phase = 'preparing';
    this.statusMessage = '正在连接播放流…';
    try {
      const raw = await NativeBridge.playerOpen(this.ticketHandle, sourceIdx);
      if (this.closed || version !== this.streamVersion) {
        return;
      }
      const obj = JSON.parse(raw) as Record<string, Object>;
      if (obj['ok'] !== true && obj['error'] !== 'cancelled') {
        this.handlePlaybackIssue((obj['error'] as string) ?? 'network', (obj['message'] as string) ?? '');
      }
    } catch {
      if (!this.closed && version === this.streamVersion) {
        this.handlePlaybackIssue('network', '');
      }
    }
  }

  private handlePlayerEvent(payload: string): void {
    if (this.closed) {
      return;
    }
    try {
      const ev = JSON.parse(payload) as PlayerEventMsg;
      if (ev.type === 'state' && ev.phase !== undefined) {
        this.phase = ev.phase;
        this.paused = ev.phase === 'paused';
        if (ev.phase === 'playing') {
          this.statusMessage = '';
          this.errorText = '';
          this.recovery.markStable();
        }
      } else if (ev.type === 'videoSize' && ev.width !== undefined && ev.height !== undefined) {
        if (ev.width > 0 && ev.height > 0) {
          this.sizeKnown = true;
          this.videoWidth = ev.width;
          this.videoHeight = ev.height;
          if (this.fullscreen) {
            this.updateFullscreen();
          }
        }
      } else if (ev.type === 'stats' && this.diagnosticsOn && ev.stats !== undefined) {
        const s = ev.stats;
        const container = (s['container'] as string) ?? '';
        const codec = (s['videoCodec'] as string) ?? '';
        const w = (s['width'] as number) ?? 0;
        const h = (s['height'] as number) ?? 0;
        const ff = (s['firstFrameMs'] as number) ?? -1;
        const bytes = (s['receivedBytes'] as number) ?? 0;
        const hw = s['hwDecode'] === true ? '硬解' : '软解';
        const drop = (s['droppedFrames'] as number) ?? 0;
        this.statsText = `${container.toUpperCase()} · ${codec} ${hw} · ${w}×${h} · 首帧 ${ff >= 0 ? ff + 'ms' : '-'} · 丢帧 ${drop} · ${Math.floor(bytes / 1024)} KiB`;
      } else if (ev.type === 'error') {
        this.handlePlaybackIssue(ev.reason ?? 'network', ev.detail ?? '');
      }
    } catch {
      // ignore malformed native event
    }
  }

  private handlePlaybackIssue(reason: string, detail: string): void {
    if (this.closed) {
      return;
    }
    const lowerId = this.nextLowerQualityId();
    const version = ++this.streamVersion;
    const action = this.recovery.plan({ stage: 'play', reason: reason, detail: detail }, lowerId !== null);
    if (action.kind === 'retry') {
      this.statusMessage = action.message ?? '正在重连…';
      setTimeout(() => {
        if (!this.closed && version === this.streamVersion) {
          this.startStream(this.selectedSourceIdx);
        }
      }, action.delayMs ?? 400);
    } else if (action.kind === 'switchSource' && action.nextIndex !== undefined) {
      this.statusMessage = action.message ?? '正在切换线路…';
      const nextIdx = action.nextIndex;
      setTimeout(() => {
        if (!this.closed && version === this.streamVersion) {
          this.startStream(nextIdx);
        }
      }, action.delayMs ?? 300);
    } else if (action.kind === 'lowerQuality' && lowerId !== null) {
      this.statusMessage = action.message ?? '正在降低画质…';
      this.switchQuality(lowerId);
    } else if (action.kind === 'refreshExpired') {
      this.openRoomTicket(true);
    } else {
      this.phase = 'failed';
      this.errorText = action.message ?? PlaybackRecoveryPlanner.userMessage(reason);
      this.maybeAutoSwitchOnOffline();
    }
  }

  private nextLowerQualityId(): string | null {
    if (this.qualities.length < 2 || this.selectedQualityId.length === 0) {
      return null;
    }
    const ids = this.qualities.map((q: QualityInfo) => q.id);
    return NativeBridge.lowerPlaybackQuality(this.room.site, this.selectedQualityId, ids);
  }

  private async startChat(): Promise<void> {
    this.stopChat();
    this.emoteCache.clear();
    if (this.followReq > 0) {
      NativeBridge.reqCancel(this.followReq);
      NativeBridge.releaseHandle(this.followReq);
      this.followReq = 0;
    }
    const version = this.chatVersion;
    if (this.ticketHandle <= 0 || this.closed) {
      return;
    }
    try {
      const handles = await NativeBridge.ticketChat(this.ticketHandle);
      if (this.closed || this.chatVersion !== version) {
        NativeBridge.releaseHandle(handles['chat'] ?? 0);
        NativeBridge.releaseHandle(handles['douyu'] ?? 0);
        return;
      }
      this.chatHandle = handles['chat'] ?? 0;
      const douyuHandle = handles['douyu'] ?? 0;
      const d = AppSettings.shared().danmaku;
      await NativeBridge.chatConfigureList(
        this.chatHandle,
        1,
        d.messages,
        d.superChats,
        this.blockedWords,
        d.patterns
      );
      if (this.closed || this.chatVersion !== version) {
        return;
      }
      if (douyuHandle > 0) {
        this.douyuBridge.start(douyuHandle);
      }
      this.chatRunning = true;
      this.chatLoop(this.chatHandle, version);
    } catch {
      if (this.chatVersion === version) {
        this.stopChat();
    this.emoteCache.clear();
    if (this.followReq > 0) {
      NativeBridge.reqCancel(this.followReq);
      NativeBridge.releaseHandle(this.followReq);
      this.followReq = 0;
    }
      }
    }
  }

  private stopChat(): void {
    this.chatVersion++;
    this.danmakuFeed.clear();
    this.chatRunning = false;
    this.douyuBridge.stop();
    if (this.chatHandle > 0) {
      NativeBridge.chatCancel(this.chatHandle);
      NativeBridge.releaseHandle(this.chatHandle);
      this.chatHandle = 0;
    }
  }

  private async chatLoop(handle: number, version: number): Promise<void> {
    while (this.chatRunning && this.chatHandle === handle && !this.closed) {
      try {
        const update = await NativeBridge.chatNextUpdate(handle);
        if (!this.chatRunning || this.chatHandle !== handle || this.chatVersion !== version) {
          break;
        }
        if (update.images !== undefined && update.images.length > 0) {
          await this.emoteCache.ingest(update.images);
        }
        const decoMap = new Map<number, ChatDecoration>();
        if (update.decorations !== undefined) {
          for (let d = 0; d < update.decorations.length; d++) {
            decoMap.set(update.decorations[d].index, update.decorations[d]);
          }
        }
        if (update.items.length > 0 && this.scrollingEnabled() && !this.paused) {
          const enriched = update.items.map((it, idx) => {
            const dec = decoMap.get(idx);
            if (dec !== undefined) {
              return {
                text: it.text,
                color: it.color,
                placement: it.placement,
                blockable: dec.blockable,
                spans: dec.spans,
              };
            }
            return it;
          });
          this.danmakuFeed.push(enriched);
          this.danmakuBatchVersion++;
        }
        const next = this.chatRows.slice();
        let changed = false;
        for (let i = 0; i < update.rows.length; i++) {
          const row: ChatDetailRow = update.rows[i];
          if (row.kind === 'message' && row.index !== undefined) {
            const src = update.items[row.index];
            const dec = decoMap.get(row.index);
            if (src !== undefined) {
              if (AppSettings.shared().danmaku.blockEmotes && dec?.blockable === true) {
                continue;
              }
              this.chatRowSeq++;
              changed = true;
              next.push({
                id: this.chatRowSeq,
                user: row.user,
                text: src.text,
                color: argbToCssHex(src.color),
                useSystemColor: isNearWhiteArgb(src.color),
                isSc: false,
                priceLabel: '',
                blockable: dec?.blockable,
                spans: dec?.spans,
              });
            }
          } else if (row.kind === 'superChat') {
            const id = row.messageId ?? undefined;
            const index = id ? next.findIndex((item: ChatRowItem) => item.messageId === id) : -1;
            if (index >= 0 && (!next[index].placeholder || row.placeholder)) {
              continue;
            }
            changed = true;
            const sequence = index >= 0 ? next[index].id : ++this.chatRowSeq;
            const priceLabel = row.priceLabel ?? (typeof row.price === 'number' ? '¥' + row.price.toString() : '');
            const item: ChatRowItem = {
              id: sequence, messageId: id, user: row.user, text: row.text ?? '',
              color: argbToCssHex(row.color ?? 0xff2563eb), useSystemColor: false,
              isSc: true, priceLabel: priceLabel, placeholder: row.placeholder ?? false,
            };
            if (index >= 0) {
              next[index] = item;
            } else {
              next.push(item);
            }
            const end = row.endTime;
            if (typeof end !== 'number' || end <= Math.floor(Date.now() / 1000)) {
              continue;
            }
            const key = id ? 'id:' + id : 'local:' + sequence.toString();
            const pins = this.pinnedSc.slice();
            const at = pins.findIndex((pin: ScPinItem) => pin.id === key);
            const pin: ScPinItem = {
              id: key, user: item.user, text: item.text, priceLabel: priceLabel,
              color: item.color, bottomColor: argbToCssHex(row.bottomColor ?? 0xff1d4ed8),
              placeholder: row.placeholder ?? false, endTime: end,
              overlayUntil: at >= 0 ? pins[at].overlayUntil : this.elapsedSec + 15,
            };
            if (at >= 0) {
              if (pins[at].placeholder && !pin.placeholder) {
                pins[at] = pin;
              }
            } else {
              pins.push(pin);
            }
            this.pinnedSc = pins.slice(-60);
          }
        }
        if (changed) {
          if (next.length > 200) {
            next.splice(0, next.length - 200);
          }
          this.chatRows = next;
          if (this.chatAutoFollow || (this.portrait && this.followFloating)) {
            this.scrollChatToBottom(32);
          }
        }
      } catch {
        break;
      }
    }
  }

  private pruneExpiredSc(): void {
    const now = Math.floor(Date.now() / 1000);
    if (this.pinnedSc.some((s: ScPinItem) => s.endTime <= now)) {
      this.pinnedSc = this.pinnedSc.filter((s: ScPinItem) => s.endTime > now);
    }
  }

  private setPaused(p: boolean): void {
    this.paused = p;
    NativeBridge.playerSetPaused(p);
    BackgroundMediaManager.shared().updatePlayingState(!p);
  }

  private applyBufferProfile(): void {
    const bp = getBufferProfile(this.bufferProfileId);
    NativeBridge.playerSetBufferProfile(
      bp.targetBufferMs,
      bp.resumeBufferMs,
      bp.catchUpStartMs,
      bp.catchUpStopMs,
      bp.maxDropAheadMs
    );
  }

  private scrollChatToBottom(delayMs: number = 32): void {
    if (this.chatScrollTimer >= 0) {
      clearTimeout(this.chatScrollTimer);
      this.chatScrollTimer = -1;
    }
    const run = (): void => {
      if (!this.closed && this.portrait && this.followFloating && this.showControls &&
        this.portraitMessages === 'chat' && this.chatRows.length > 0) {
        try {
          this.floatingScroller.scrollEdge(Edge.Bottom);
        } catch {
          // 切换消息样式或清屏时列表可能已卸载。
        }
      }
      if (this.closed || !this.chatAutoFollow || this.activePanelTab !== 0 ||
        (this.fullscreen && this.activeSheet !== 'chat') || this.chatRows.length === 0) {
        return;
      }
      try {
        this.chatScroller.scrollEdge(Edge.Bottom);
      } catch {
        try {
          this.chatScroller.scrollToIndex(this.chatRows.length - 1, false, ScrollAlign.END);
        } catch {
          // ignore
        }
      }
    };
    if (delayMs <= 0) {
      run();
    } else {
      this.chatScrollTimer = setTimeout(() => {
        this.chatScrollTimer = -1;
        run();
      }, delayMs);
    }
  }

  private fsPadLeft(): number {
    return Math.max(24, this.safeLeft + 12);
  }

  private fsPadRight(): number {
    return Math.max(24, this.safeRight + 12);
  }

  private fsPadTop(): number {
    return Math.max(14, this.safeTop + 6);
  }

  private fsPadBottom(): number {
    return Math.max(18, this.safeBottom + 8);
  }

  private handleRoomBack(): boolean {
    if (this.sheetOpen) {
      this.closeSheet();
      return true;
    }
    if (this.locked) {
      this.locked = false;
      this.showControls = true;
      return true;
    }
    const defaultPortrait = AppSettings.shared().defaultWatchMode === 'portrait';
    if (this.fullscreen && !this.portrait && this.phonePlayer && defaultPortrait) {
      this.directionOverride = 'portrait';
      this.updateFullscreen();
      return true;
    }
    if (this.fullscreen && this.portrait && defaultPortrait) {
      this.onBack();
      return true;
    }
    if (this.fullscreen) {
      this.toggleFullscreen(false);
      return true;
    }
    this.onBack();
    return true;
  }

  private openFavoritesSheet(): void {
    this.activeSheet = 'favorites';
    this.sheetOpen = true;
    this.loadRoomFavorites();
  }

  private inlineParts(row: ChatRowItem): InlineChatPart[] {
    if (AppSettings.shared().danmaku.blockEmotes || row.spans === undefined || row.spans.length === 0) {
      return [{ text: row.text }];
    }
    const sorted = row.spans.slice().sort((a: ChatImageSpan, b: ChatImageSpan) => a.startUtf16 - b.startUtf16);
    const parts: InlineChatPart[] = [];
    let cursor = 0;
    for (let i = 0; i < sorted.length; i++) {
      const sp = sorted[i];
      if (sp.startUtf16 < cursor || sp.endUtf16 > row.text.length || sp.endUtf16 <= sp.startUtf16) {
        continue;
      }
      if (sp.startUtf16 > cursor) {
        parts.push({ text: row.text.substring(cursor, sp.startUtf16) });
      }
      const cached = this.emoteCache.get(sp.image);
      if (cached !== undefined) {
        parts.push({ emote: cached.pixelMap });
      } else {
        parts.push({ text: row.text.substring(sp.startUtf16, sp.endUtf16) });
      }
      cursor = sp.endUtf16;
    }
    if (cursor < row.text.length) {
      parts.push({ text: row.text.substring(cursor) });
    }
    return parts.length > 0 ? parts : [{ text: row.text }];
  }

  private async maybeAutoSwitchOnOffline(): Promise<void> {
    if (!AppSettings.shared().autoSwitchOnOffline || this.closed || this.autoSwitchChecked) {
      return;
    }
    this.autoSwitchChecked = true;
    const req = NativeBridge.reqNew();
    try {
      const st = await NativeBridge.siteFollowStatus(req, this.room.site, this.room.id);
      if (!this.closed && !st.live) {
        this.autoSwitchToNext('当前主播已下播，已自动切换');
      }
    } catch {
      // 网络异常时不触发误切台。
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  private async autoSwitchToNext(prefix: string): Promise<void> {
    if (this.closed) {
      return;
    }
    const req = NativeBridge.reqNew();
    try {
      const favs = await SyncCoordinator.shared().loadFavorites();
      for (let i = 0; i < favs.length; i++) {
        if (this.closed) {
          return;
        }
        const cand = favs[i];
        if (cand.site === this.room.site && cand.id === this.room.id) {
          continue;
        }
        try {
          const st = await NativeBridge.siteFollowStatus(req, cand.site, cand.id);
          if (st.live) {
            if (!this.closed) {
              showToast(this.getUIContext(), `${prefix}：${cand.anchor || cand.id}`);
              this.switchToRoom(cand);
            }
            return;
          }
        } catch {
          // skip failed candidate
        }
      }
      if (!this.closed) {
        showToast(this.getUIContext(), '暂无其他开播的关注直播间');
      }
    } catch {
      // ignore
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  private switchToRoom(target: RoomInfo): void {
    if (target.site === this.room.site && target.id === this.room.id) {
      return;
    }
    this.closeSheet();
    this.onSwitchRoom(target);
  }

  private async loadRoomFavorites(): Promise<void> {
    if (this.followReq > 0) {
      NativeBridge.reqCancel(this.followReq);
      NativeBridge.releaseHandle(this.followReq);
      this.followReq = 0;
    }
    this.followLoading = true;
    try {
      const list = await SyncCoordinator.shared().loadFavorites();
      if (this.closed) {
        return;
      }
      this.followRooms = list.slice();
      const req = NativeBridge.reqNew();
      this.followReq = req;
      const copy = list.slice();
      let cursor = 0;
      const workers = Math.max(1, Math.min(3, copy.length));
      const run = async (): Promise<void> => {
        while (this.followReq === req && !this.closed) {
          const idx = cursor++;
          if (idx >= copy.length) {
            return;
          }
          const r = copy[idx];
          try {
            const st = await NativeBridge.siteFollowStatus(req, r.site, r.id);
            copy[idx] = {
              site: r.site,
              id: r.id,
              title: (st.title !== undefined && st.title !== null && st.title.length > 0) ? st.title : r.title,
              anchor: r.anchor,
              cover: (st.cover !== undefined && st.cover !== null && st.cover.length > 0) ? st.cover : r.cover,
              avatar: r.avatar,
              online: (st.online !== undefined && st.online !== null) ? st.online : r.online,
              live: st.live,
            };
          } catch {
            // keep existing status
          }
        }
      };
      const tasks: Array<Promise<void>> = [];
      for (let i = 0; i < workers; i++) {
        tasks.push(run());
      }
      await Promise.all(tasks);
      if (this.followReq === req && !this.closed) {
        this.followRooms = copy;
        NativeBridge.releaseHandle(req);
        this.followReq = 0;
      }
    } catch {
      // ignore
    } finally {
      this.followLoading = false;
    }
  }

  private filteredFollowRooms(): RoomInfo[] {
    if (this.followFilter === 'live') {
      return this.followRooms.filter((r: RoomInfo) => r.live);
    }
    return this.followRooms;
  }

  private toggleFullscreen(force?: boolean): void {
    this.fullscreen = force ?? !this.fullscreen;
    this.directionOverride = '';
    this.updateFullscreen();
    if (!this.fullscreen && this.chatAutoFollow) {
      this.scrollChatToBottom(80);
    }
  }

  private updateFullscreen(): void {
    if (this.closed || this.is2in1) {
      return;
    }
    const defaultPortrait = AppSettings.shared().defaultWatchMode === 'portrait';
    let direction = this.directionOverride || (defaultPortrait ? 'portrait' : AppSettings.shared().fullscreenDirection);
    if (!this.fullscreen) {
      direction = 'auto';
    } else if (!this.phonePlayer) {
      direction = 'landscape';
    } else if (direction === 'auto' && this.sizeKnown && this.videoHeight !== this.videoWidth) {
      direction = this.videoHeight > this.videoWidth ? 'portrait' : 'landscape';
    }
    const key = this.fullscreen ? direction : 'normal';
    if (this.appliedDirection === key) {
      return;
    }
    this.appliedDirection = key;
    this.portrait = direction === 'portrait';
    this.gestureHint = '';
    this.showControls = true;
    this.followFloating = true;
    this.scheduleHideControls();
    AdaptiveLayout.shared().setSystemBarVisible(!this.fullscreen, this.portrait);
    AdaptiveLayout.shared().setFullscreenOrientation(direction);
  }

  private scrollingEnabled(): boolean {
    return this.danmakuEnabled && (!this.portrait || (this.showControls && this.portraitMessages === 'scroll'));
  }

  private currentScale(): string {
    return this.portrait ? this.portraitScale : this.videoScale;
  }

  private setPortraitMessages(value: string): void {
    this.portraitMessages = value;
    if (value === 'scroll' && !this.danmakuEnabled) {
      this.danmakuEnabled = true;
      AppSettings.shared().danmakuEnabled = true;
    }
    AppSettings.shared().portraitMessages = value;
    AppSettings.shared().saveAll();
  }

  private openPanel(tab: number): void {
    this.activePanelTab = tab;
    this.activeSheet = 'chat';
    this.sheetOpen = true;
    this.chatAutoFollow = true;
    this.scrollChatToBottom(80);
  }

  private async toggleFollow(): Promise<void> {
    const next = !this.followed;
    await SyncCoordinator.shared().follow(this.room, next);
    this.followed = next;
    showToast(this.getUIContext(), next ? '已关注' : '已取消关注');
  }

  private async captureSnapshot(): Promise<void> {
    if (this.surfaceId.length === 0) {
      return;
    }
    try {
      const pm = await image.createPixelMapFromSurface(this.surfaceId, {
        size: { width: Math.max(1, this.videoWidth), height: Math.max(1, this.videoHeight) },
        x: 0,
        y: 0,
      });
      if (this.snapshotPixelMap !== null) {
        this.snapshotPixelMap.release();
      }
      this.snapshotPixelMap = pm;
      // 直接切到截图面板；若浮层已打开则为原地替换，未打开时会拉起浮层
      this.activeSheet = 'snapshot';
      this.sheetOpen = true;
    } catch {
      showToast(this.getUIContext(), '当前画面暂无法截图');
    }
  }

  private copyTempStreamLink(): void {
    if (this.ticketHandle <= 0) {
      return;
    }
    const ok = NativeBridge.ticketCopyLink(this.ticketHandle, this.selectedSourceIdx);
    showToast(this.getUIContext(), ok ? '已复制播放直链（临时有效）' : '无法复制直链');
  }

  private copyRoomUrl(): void {
    const url = roomWebUrl(this.room.site, this.room.id);
    if (url !== null && copySensitiveText(url)) {
      showToast(this.getUIContext(), '已复制直播间地址');
    }
  }

  private async toggleBackgroundAudio(): Promise<void> {
    if (this.backgroundPending) {
      return;
    }
    this.backgroundPending = true;
    const enable = !this.backgroundListening;
    const active = await BackgroundMediaManager.shared().setBackgroundAudio(enable);
    if (this.closed) {
      return;
    }
    this.backgroundPending = false;
    this.backgroundListening = active;
    const message = active === enable
      ? (active ? '已开启后台听' : '已关闭后台听')
      : (enable ? '无法开启后台听' : '无法关闭后台听');
    showToast(this.getUIContext(), message);
  }

  private async enterPiP(): Promise<void> {
    const ok = await BackgroundMediaManager.shared().startPiP(
      this.xComponentController,
      this.videoWidth,
      this.videoHeight
    );
    if (!this.closed && !ok) {
      showToast(this.getUIContext(), '当前设备或系统暂不支持画中画');
    }
  }

  private scheduleHideControls(): void {
    if (this.hideControlsTimer >= 0) {
      clearTimeout(this.hideControlsTimer);
    }
    if (this.portrait) {
      return;
    }
    this.hideControlsTimer = setTimeout(() => {
      this.showControls = false;
    }, 4500);
  }

  private targetAspect(): number {
    if (this.currentScale() === 'wide') {
      return 16 / 9;
    }
    if (this.currentScale() === 'classic') {
      return 4 / 3;
    }
    return Math.max(0.2, Math.min(5.0, this.videoWidth / Math.max(1, this.videoHeight)));
  }

  private stageAspect(): number {
    return Math.max(0.2, Math.min(5.0, this.stageWidth / Math.max(1, this.stageHeight)));
  }

  private xComponentWidth(): Length | undefined {
    if (this.currentScale() === 'stretch') {
      return '100%';
    }
    const target = this.targetAspect();
    const stage = this.stageAspect();
    if (this.currentScale() === 'fill') {
      return target >= stage ? undefined : '100%';
    }
    return target >= stage ? '100%' : undefined;
  }

  private xComponentHeight(): Length | undefined {
    if (this.currentScale() === 'stretch') {
      return '100%';
    }
    const target = this.targetAspect();
    const stage = this.stageAspect();
    if (this.currentScale() === 'fill') {
      return target >= stage ? '100%' : undefined;
    }
    return target >= stage ? undefined : '100%';
  }

  private xComponentAspect(): number | undefined {
    if (this.currentScale() === 'stretch') {
      return undefined;
    }
    return this.targetAspect();
  }

  @Builder
  RoomTopBar() {
    Column() {
      Row({ space: 6 }) {
        Button() {
          SymbolGlyph($r('sys.symbol.chevron_left'))
            .fontSize(21)
            .fontColor([$r('app.color.sl_text_primary')])
        }
        .width(38)
        .height(38)
        .padding(0)
        .type(ButtonType.Circle)
        .backgroundColor(Color.Transparent)
        .onClick(() => this.onBack())

        Column({ space: 1 }) {
          Text(this.room.title.length > 0 ? this.room.title : this.room.anchor)
            .fontSize(15.5)
            .fontWeight(FontWeight.Bold)
            .fontColor($r('app.color.sl_text_primary'))
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
          Text(`${getPlatformInfo(this.room.site)?.shortName ?? this.room.site} · ${this.room.anchor}`)
            .fontSize(11)
            .fontColor($r('app.color.sl_text_secondary'))
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
        }
        .layoutWeight(1)
        .alignItems(HorizontalAlign.Start)
        .onClick(() => {
          this.activePanelTab = 1;
        })

        if (this.backgroundListening) {
          SymbolGlyph($r('sys.symbol.headphones_fill'))
            .fontSize(17)
            .fontColor([AppSettings.shared().accentColor])
            .margin({ right: 2 })
        }

        Button() {
          Row({ space: 4 }) {
            SymbolGlyph(this.followed ? $r('sys.symbol.heart_fill') : $r('sys.symbol.heart'))
              .fontSize(13)
              .fontColor([this.followed ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary')])
            Text(this.followed ? '已关注' : '关注')
              .fontSize(12)
              .fontWeight(FontWeight.Medium)
              .fontColor(this.followed ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary'))
          }
          .padding({ left: 10, right: 11 })
        }
        .height(30)
        .borderRadius(15)
        .backgroundColor(
          this.followed
            ? withAlpha(AppSettings.shared().accentColor, '1A')
            : $r('app.color.sl_pill_bg')
        )
        .onClick(() => this.toggleFollow())

        Button() {
          SymbolGlyph($r('sys.symbol.ellipsis_circle'))
            .fontSize(20)
            .fontColor([$r('app.color.sl_text_primary')])
        }
        .width(36)
        .height(36)
        .padding(0)
        .type(ButtonType.Circle)
        .backgroundColor(Color.Transparent)
        .onClick(() => {
          this.activeSheet = 'quick';
          this.sheetOpen = true;
        })
      }
      .width('100%')
      .height(48)
      .padding({ left: 6, right: 8 })
      .alignItems(VerticalAlign.Center)
      .backgroundColor($r('app.color.sl_card_bg'))

      Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))
    }
    .width('100%')
  }

  private floatingRows(): ChatRowItem[] {
    return this.chatRows.filter((row: ChatRowItem) => !row.isSc);
  }

  private floatingSc(): ScPinItem[] {
    return this.pinnedSc.filter((sc: ScPinItem) => sc.overlayUntil > this.elapsedSec).slice(-2);
  }

  private showPortraitMessages(): boolean {
    return this.portraitMessages === 'chat' || (this.portraitMessages === 'scroll' && this.danmakuEnabled);
  }

  @Styles
  portraitIconButton() {
    .width(38).height(38).padding(0).backgroundColor('#70000000')
    .responseRegion({ x: -3, y: -3, width: 44, height: 44 })
  }

  @Builder
  PortraitControls() {
    Column({ space: 8 }) {
      Row({ space: 6 }) {
        Row({ space: 6 }) {
          Image(this.room.avatar.length > 0 ? this.room.avatar : platformMediaRes(this.room.site))
            .width(30).height(30).borderRadius(15).objectFit(ImageFit.Cover)
          Text(this.room.anchor || this.room.title)
            .fontSize(13).fontWeight(FontWeight.Medium).fontColor('#FFFFFF')
            .maxLines(1).textOverflow({ overflow: TextOverflow.Ellipsis }).layoutWeight(1)
          Button(this.followed ? '已关注' : '＋关注')
            .height(28).fontSize(12).padding({ left: 8, right: 8 }).fontColor('#FFFFFF')
            .responseRegion({ x: 0, y: -2, width: '100%', height: 32 })
            .backgroundColor(this.followed ? '#30FFFFFF' : AppSettings.shared().accentColor)
            .onClick(() => this.toggleFollow())
        }
        .layoutWeight(1).padding(4).borderRadius(19).backgroundColor('#70000000')
        .responseRegion({ x: 0, y: -2, width: '100%', height: 42 })
        .onClick(() => this.openPanel(1))
        if (this.room.online > 0) {
          Text(audienceLabel(this.room.online)).fontColor('#FFFFFF').fontSize(12)
            .padding({ left: 8, right: 8, top: 7, bottom: 7 }).backgroundColor('#70000000').borderRadius(16)
        }
        Button() {
          SymbolGlyph($r('sys.symbol.xmark')).fontSize(16).fontColor(['#FFFFFF'])
        }.portraitIconButton()
        .accessibilityText('退出全屏').onClick(() => this.handleRoomBack())
      }
      .width('100%')
      Blank().layoutWeight(1).hitTestBehavior(HitTestMode.None)
      if (this.showPortraitMessages() && AppSettings.shared().showPlayerSc) {
        ForEach(this.floatingSc(), (item: ScPinItem) => {
          Text((item.priceLabel ? item.priceLabel + '  ' : '') + item.user + '：' + item.text)
            .fontSize(14).fontColor('#FFFFFF').maxLines(2).textOverflow({ overflow: TextOverflow.Ellipsis })
            .padding(10).borderRadius(12).backgroundColor(item.color).constraintSize({ maxWidth: '75%' })
            .onClick(() => this.openPanel(0))
        }, (item: ScPinItem) => item.id + String(item.placeholder))
      }
      if (this.portraitMessages === 'chat' && this.chatRows.length > 0) {
        Stack({ alignContent: Alignment.TopStart }) {
          List({ space: 4, scroller: this.floatingScroller }) {
            ForEach(this.floatingRows(), (row: ChatRowItem) => {
              ListItem() {
                Text() {
                  Span((row.user || '访客') + '：').fontColor('#D6D6D6')
                  Span(row.text).fontColor('#FFFFFF')
                }
                .fontSize(AppSettings.shared().chatAppearance.size)
                .padding({ left: 10, right: 10, top: 5, bottom: 5 })
                .borderRadius(14).backgroundColor('#70000000')
              }
            }, (row: ChatRowItem) => row.id.toString())
          }
          .width('100%')
          .constraintSize({ maxHeight: Math.min(this.stageHeight * 0.25, (AppSettings.shared().chatAppearance.size + 17) * 6) })
          .scrollBar(BarState.Off)
          .onAppear(() => {
            this.followFloating = true;
            this.scrollChatToBottom();
          })
          .onTouch((ev: TouchEvent) => {
            if (ev.type === TouchType.Down) {
              this.followFloating = false;
            }
          })
          .onScrollStop(() => { this.followFloating = this.floatingScroller.isAtEnd(); })
          .onReachEnd(() => { this.followFloating = true; })
          .onClick(() => this.openPanel(0))
          Row().width('100%').height(24)
            .linearGradient({ direction: GradientDirection.Bottom, colors: [['#00000000', 0], ['#FF000000', 1]] })
            .blendMode(BlendMode.DST_IN)
            .hitTestBehavior(HitTestMode.None)
        }.width('75%').blendMode(BlendMode.SRC_OVER, BlendApplyType.OFFSCREEN)
      }
      Row({ space: 6 }) {
        Text('聊天消息  ⌃').fontColor('#FFFFFF').fontSize(13).maxLines(1).layoutWeight(1)
          .padding({ left: 10, right: 8 }).height(38).backgroundColor('#70000000').borderRadius(19)
          .responseRegion({ x: 0, y: -3, width: '100%', height: 44 })
          .onClick(() => this.openPanel(0))
        Button() {
          SymbolGlyph(this.paused ? $r('sys.symbol.play_fill') : $r('sys.symbol.pause_fill'))
            .fontSize(16).fontColor(['#FFFFFF'])
        }.portraitIconButton()
        .accessibilityText(this.paused ? '继续' : '暂停').onClick(() => this.setPaused(!this.paused))
        Button() {
          SymbolGlyph(this.showPortraitMessages() ? $r('sys.symbol.ellipsis_message_fill') : $r('sys.symbol.ellipsis_message'))
            .fontSize(18).fontColor(['#FFFFFF'])
        }.portraitIconButton()
        .accessibilityText(this.showPortraitMessages() ? '关闭消息' : '开启消息')
        .onClick(() => {
          if (this.showPortraitMessages()) {
            this.previousMessages = this.portraitMessages;
            this.setPortraitMessages('off');
          } else {
            this.setPortraitMessages(this.portraitMessages === 'off' ? this.previousMessages : this.portraitMessages);
          }
        })
        Button() {
          SymbolGlyph($r('sys.symbol.heart')).fontSize(17).fontColor(['#FFFFFF'])
        }.portraitIconButton()
        .accessibilityText('关注列表').onClick(() => this.openFavoritesSheet())
        Button() {
          SymbolGlyph($r('sys.symbol.arrow_up_left_and_arrow_down_right')).fontSize(15).fontColor(['#FFFFFF'])
        }.portraitIconButton()
        .accessibilityText('横屏全屏').onClick(() => {
          this.directionOverride = 'landscape';
          this.fullscreen = true;
          this.updateFullscreen();
        })
        if (this.qualities.length > 0) {
          Text(this.currentQualityLabel()).fontColor('#FFFFFF').fontSize(12).maxLines(1)
            .padding({ left: 8, right: 8 }).height(38).constraintSize({ maxWidth: 70 })
            .backgroundColor('#70000000').borderRadius(19)
            .responseRegion({ x: 0, y: -3, width: '100%', height: 44 })
            .onClick(() => {
              this.activeSheet = 'quality';
              this.sheetOpen = true;
            })
        }
        Button() {
          SymbolGlyph($r('sys.symbol.ellipsis_circle')).fontSize(18).fontColor(['#FFFFFF'])
        }.portraitIconButton()
        .accessibilityText('更多').onClick(() => {
          this.activeSheet = 'quick';
          this.sheetOpen = true;
        })
      }.width('100%')
    }
    .width('100%').height('100%').alignItems(HorizontalAlign.Start)
    .padding({ left: this.safeLeft + 12, right: this.safeRight + 12, top: this.safeTop + 8, bottom: this.fsPadBottom() })
    .hitTestBehavior(HitTestMode.Transparent)
  }

  @Builder
  PlayerArea() {
    Stack({ alignContent: Alignment.Center }) {
      XComponent({
        id: 'simple_live_video',
        type: XComponentType.SURFACE,
        controller: this.xComponentController,
      })
        .width(this.xComponentWidth())
        .height(this.xComponentHeight())
        .aspectRatio(this.xComponentAspect())
        .onLoad(() => {
          this.surfaceId = this.xComponentController.getXComponentSurfaceId();
          NativeBridge.playerSetSurface(this.surfaceId);
        })
        .onDestroy(() => {
          this.surfaceId = '';
          NativeBridge.playerDetachSurface();
        })

      DanmakuOverlayView({
        enabledFlag: this.scrollingEnabled(),
        settingsVersion: this.danmakuSettingsVersion,
        batchVersion: this.danmakuBatchVersion,
        paused: this.paused,
        diagnosticsOn: this.diagnosticsOn,
        feed: this.danmakuFeed,
        emoteCache: this.emoteCache,
        blockedWords: this.blockedWords,
        config: AppSettings.shared().danmaku,
      })
        .width('100%')
        .height(this.portrait ? Math.max(1, this.stageHeight - this.safeTop - this.fsPadBottom() - 108) : '100%')
        .offset({ y: this.portrait ? (this.safeTop - this.fsPadBottom()) / 2 : 0 })

      if (this.portrait) {
        Row().width('100%').height('100%').backgroundColor(Color.Transparent)
          .gesture(GestureGroup(GestureMode.Exclusive,
            TapGesture({ count: 2 }).onAction(() => {
              if (AppSettings.shared().doubleTapPause) {
                this.setPaused(!this.paused);
              } else {
                this.toggleFullscreen(false);
              }
            }),
            TapGesture().onAction(() => { this.showControls = !this.showControls; }),
            PanGesture({ direction: PanDirection.Vertical, distance: 12 })
              .onActionStart((ev: GestureEvent) => {
                this.adjustingBrightness = ev.fingerList[0].localX < this.stageWidth / 2;
                this.dragStart = this.adjustingBrightness ?
                  (this.roomBrightness < 0 ? (this.originalBrightness < 0 ? 0.5 : this.originalBrightness) : this.roomBrightness) :
                  this.volume;
              })
              .onActionUpdate((ev: GestureEvent) => {
                const ratio = Math.min(1, Math.max(0, this.dragStart - ev.offsetY / Math.max(1, this.stageHeight)));
                if (this.adjustingBrightness) {
                  this.roomBrightness = Math.max(0.02, ratio);
                  AdaptiveLayout.shared().setWindowBrightness(this.roomBrightness);
                } else {
                  this.volume = ratio;
                  NativeBridge.playerSetVolume(ratio);
                }
                this.gestureHint = (this.adjustingBrightness ? '亮度 ' : '音量 ') + Math.round(ratio * 100) + '%';
              })
              .onActionEnd(() => { this.gestureHint = ''; })
              .onActionCancel(() => { this.gestureHint = ''; })
          ))
      }
      if (this.gestureHint.length > 0) {
        Text(this.gestureHint).fontColor('#FFFFFF').padding(12).borderRadius(12).backgroundColor('#B0000000')
      }
      if ((!this.portrait || this.showControls) && this.diagnosticsOn && this.statsText.length > 0) {
        Text(this.statsText + (this.danmakuEnabled && !this.paused && this.danmakuFeed.frameInfo.length > 0
          ? '\n' + this.danmakuFeed.frameInfo : ''))
          .fontSize(10)
          .fontColor('#E2E8F0')
          .padding({ left: 8, right: 8, top: 4, bottom: 4 })
          .borderRadius(8)
          .backgroundColor('#CC0F172A')
          .border({ width: 0.5, color: '#33FFFFFF' })
          .position({
            x: this.fullscreen ? this.fsPadLeft() : 10,
            y: this.portrait ? this.safeTop + 62 : (this.fullscreen ? this.fsPadTop() + 44 : 50),
          })
      }

      if (this.phase === 'preparing' || this.phase === 'buffering') {
        Column({ space: 8 }) {
          LoadingProgress().width(32).height(32).color('#FFFFFF')
          if (this.statusMessage.length > 0) {
            Text(this.statusMessage).fontSize(12).fontColor('#F1F5F9')
          }
        }
        .padding({ left: 18, right: 18, top: 14, bottom: 14 })
        .borderRadius(14)
        .backgroundColor('#B80F172A')
        .border({ width: 0.5, color: '#26FFFFFF' })
      } else if (this.phase === 'failed' && this.errorText.length > 0) {
        Column({ space: 10 }) {
          SymbolGlyph($r('sys.symbol.ohos_wifi'))
            .fontSize(26)
            .fontColor(['#F87171'])
          Text(this.errorText).fontSize(13).fontColor('#FFFFFF')
          Button('重新连接')
            .height(34)
            .padding({ left: 20, right: 20 })
            .borderRadius(17)
            .fontSize(12.5)
            .backgroundColor(AppSettings.shared().accentColor)
            .fontColor('#FFFFFF')
            .onClick(() => this.openRoomTicket(false))
        }
        .padding(18)
        .borderRadius(14)
        .backgroundColor('#D10F172A')
        .border({ width: 0.5, color: '#26FFFFFF' })
      }

      if (this.showControls && this.portrait) {
        this.PortraitControls()
      } else if (this.showControls) {
        Column() {
          // 顶部控制栏（非全屏时标题栏已移至视频上方，避免遮挡画面）
          if (this.fullscreen) {
            Row({ space: 8 }) {
              Button() {
                SymbolGlyph($r('sys.symbol.chevron_left'))
                  .fontSize(19)
                  .fontColor(['#FFFFFF'])
              }
              .width(34)
              .height(34)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .onClick(() => this.handleRoomBack())

              Column({ space: 2 }) {
                Text(this.room.title.length > 0 ? this.room.title : this.room.anchor)
                  .fontSize(13.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor('#FFFFFF')
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                Row({ space: 5 }) {
                  Row()
                    .width(6)
                    .height(6)
                    .borderRadius(3)
                    .backgroundColor('#22C55E')
                  Text(`${getPlatformInfo(this.room.site)?.shortName ?? this.room.site} · ${this.room.anchor} · ${elapsedClock(this.elapsedSec)}`)
                    .fontSize(10.5)
                    .fontColor('#E2E8F0')
                    .maxLines(1)
                    .textOverflow({ overflow: TextOverflow.Ellipsis })
                }
              }
              .layoutWeight(1)
              .alignItems(HorizontalAlign.Start)

              Button() {
                SymbolGlyph($r('sys.symbol.heart'))
                  .fontSize(16)
                  .fontColor(['#FFFFFF'])
              }
              .width(32)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .accessibilityText('关注列表')
              .onClick(() => this.openFavoritesSheet())

              Button() {
                Row({ space: 4 }) {
                  SymbolGlyph(this.followed ? $r('sys.symbol.heart_fill') : $r('sys.symbol.heart'))
                    .fontSize(13)
                    .fontColor(['#FFFFFF'])
                  Text(this.followed ? '已关注' : '关注')
                    .fontSize(11.5)
                    .fontWeight(FontWeight.Medium)
                    .fontColor('#FFFFFF')
                }
                .padding({ left: 10, right: 11 })
              }
              .height(30)
              .borderRadius(15)
              .backgroundColor(this.followed ? '#66FFFFFF' : AppSettings.shared().accentColor)
              .onClick(() => this.toggleFollow())

              Button() {
                SymbolGlyph(this.locked ? $r('sys.symbol.lock_fill') : $r('sys.symbol.lock_open_fill'))
                  .fontSize(16)
                  .fontColor(['#FFFFFF'])
              }
              .width(32)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .onClick(() => {
                this.locked = !this.locked;
              })

              Button() {
                SymbolGlyph($r('sys.symbol.ellipsis_circle'))
                  .fontSize(18)
                  .fontColor(['#FFFFFF'])
              }
              .width(32)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .onClick(() => {
                this.activeSheet = 'quick';
                this.sheetOpen = true;
              })
            }
            .width('100%')
            .padding({
              left: this.fsPadLeft(),
              right: this.fsPadRight(),
              top: this.fsPadTop(),
              bottom: 16,
            })
            .linearGradient({
              direction: GradientDirection.Bottom,
              colors: [['#CC000000', 0.0], ['#00000000', 1.0]],
            })
          } else {
            Row({ space: 6 }) {
              Row({ space: 5 }) {
                Row()
                  .width(6)
                  .height(6)
                  .borderRadius(3)
                  .backgroundColor('#22C55E')
                Text(elapsedClock(this.elapsedSec))
                  .fontSize(11)
                  .fontWeight(FontWeight.Medium)
                  .fontColor('#FFFFFF')
              }
              .padding({ left: 8, right: 9, top: 4, bottom: 4 })
              .borderRadius(12)
              .backgroundColor('#73000000')

              Blank()

              Button() {
                SymbolGlyph(this.locked ? $r('sys.symbol.lock_fill') : $r('sys.symbol.lock_open_fill'))
                  .fontSize(16)
                  .fontColor(['#FFFFFF'])
              }
              .width(32)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .onClick(() => {
                this.locked = !this.locked;
              })

              if (!this.locked && this.pipSupported) {
                Button() {
                  SymbolGlyph($r('sys.symbol.play_round_rectangle_fill'))
                    .fontSize(16)
                    .fontColor(['#FFFFFF'])
                }
                .width(32)
                .height(32)
                .padding(0)
                .type(ButtonType.Circle)
                .backgroundColor('#80000000')
                .onClick(() => this.enterPiP())
              }
            }
            .width('100%')
            .padding({ left: 10, right: 10, top: 8, bottom: 14 })
            .linearGradient({
              direction: GradientDirection.Bottom,
              colors: [['#88000000', 0.0], ['#00000000', 1.0]],
            })
          }

          Blank()

          if (!this.locked) {
            // 底部平滑渐变图标控制栏（永不溢出）
            Row({ space: 6 }) {
              Button() {
                SymbolGlyph(this.paused ? $r('sys.symbol.play_fill') : $r('sys.symbol.pause_fill'))
                  .fontSize(17)
                  .fontColor(['#FFFFFF'])
              }
              .width(34)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .onClick(() => this.setPaused(!this.paused))

              Button() {
                SymbolGlyph(this.danmakuEnabled ? $r('sys.symbol.ellipsis_message_fill') : $r('sys.symbol.ellipsis_message'))
                  .fontSize(17)
                  .fontColor([this.danmakuEnabled ? '#FFFFFF' : '#CBD5E1'])
              }
              .width(34)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor(this.danmakuEnabled ? withAlpha(AppSettings.shared().accentColor, 'CC') : '#80000000')
              .onClick(() => {
                this.danmakuEnabled = !this.danmakuEnabled;
                AppSettings.shared().danmakuEnabled = this.danmakuEnabled;
                AppSettings.shared().saveAll();
              })

              Button() {
                SymbolGlyph(this.muted ? $r('sys.symbol.speaker_slash_fill') : $r('sys.symbol.speaker_wave_2_fill'))
                  .fontSize(17)
                  .fontColor([this.muted ? '#FCA5A5' : '#FFFFFF'])
              }
              .width(34)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor(this.muted ? '#99EF4444' : '#80000000')
              .onClick(() => {
                this.muted = !this.muted;
                NativeBridge.playerSetMuted(this.muted);
              })

              Blank()

        if (this.qualities.length > 0) {
                Button(this.currentQualityLabel())
                  .fontSize(11.5)
                  .fontWeight(FontWeight.Medium)
                  .height(30)
                  .padding({ left: 10, right: 10 })
                  .borderRadius(15)
                  .controlSize(ControlSize.SMALL)
                  .backgroundColor('#80000000')
                  .border({ width: 0.5, color: '#38FFFFFF' })
                  .fontColor('#FFFFFF')
                  .onClick(() => {
                    this.activeSheet = 'quality';
                    this.sheetOpen = true;
                  })
              }

              if (this.sources.length > 1) {
                Button(`线路${this.selectedSourceIdx + 1}`)
                  .fontSize(11.5)
                  .fontWeight(FontWeight.Medium)
                  .height(30)
                  .padding({ left: 10, right: 10 })
                  .borderRadius(15)
                  .controlSize(ControlSize.SMALL)
                  .backgroundColor('#80000000')
                  .border({ width: 0.5, color: '#38FFFFFF' })
                  .fontColor('#FFFFFF')
                  .onClick(() => {
                    this.activeSheet = 'source';
                    this.sheetOpen = true;
                  })
              }

              Button() {
                SymbolGlyph(
                  this.fullscreen
                    ? $r('sys.symbol.arrow_down_right_and_arrow_up_left')
                    : $r('sys.symbol.arrow_up_left_and_arrow_down_right')
                )
                  .fontSize(16)
                  .fontColor(['#FFFFFF'])
              }
              .width(32)
              .height(32)
              .padding(0)
              .type(ButtonType.Circle)
              .backgroundColor('#80000000')
              .onClick(() => this.toggleFullscreen())
            }
            .width('100%')
            .padding({
              left: this.fullscreen ? this.fsPadLeft() : 10,
              right: this.fullscreen ? this.fsPadRight() : 10,
              top: 18,
              bottom: this.fullscreen ? this.fsPadBottom() : 8,
            })
            .linearGradient({
              direction: GradientDirection.Bottom,
              colors: [['#00000000', 0.0], ['#D8000000', 1.0]],
            })
          }
        }
        .width('100%')
        .height('100%')
      }
    }
    .backgroundColor('#000000')
    .clip(true)
    .width('100%')
    .height(this.fullscreen || this.isHalfFolded || this.isDualPane || this.isLandscape ? '100%' : undefined)
    .aspectRatio(this.fullscreen || this.isHalfFolded || this.isDualPane || this.isLandscape ? undefined : 16 / 9)
    .onAreaChange((_oldVal: Area, newVal: Area) => {
      const w = Number(newVal.width);
      const h = Number(newVal.height);
      if (w > 0 && h > 0 && (Math.abs(w - this.stageWidth) > 0.5 || Math.abs(h - this.stageHeight) > 0.5)) {
        this.stageWidth = w;
        this.stageHeight = h;
      }
    })
    .onClick(() => {
      if (this.portrait) { return; }
      this.showControls = !this.showControls;
      if (this.showControls) {
        this.scheduleHideControls();
      }
    })
    .gesture(
      TapGesture({ count: 2 }).onAction(() => {
        if (!this.portrait && !this.locked) {
          if (AppSettings.shared().doubleTapPause) {
            this.setPaused(!this.paused);
          } else {
            this.toggleFullscreen();
          }
        }
      })
    )
    .onKeyEvent((ev: KeyEvent) => {
      if (ev.type !== KeyType.Down) {
        return;
      }
      if (ev.keyCode === 2050) {
        this.setPaused(!this.paused);
      } else if (ev.keyCode === 2070 && this.fullscreen) {
        this.toggleFullscreen(false);
      }
    })
  }

  @Builder
  ChatPanel() {
    Column() {
      // 互动/简介选项卡顶栏
      Row({ space: 20 }) {
        Column({ space: 5 }) {
          Text('互动')
            .fontSize(14.5)
            .fontWeight(this.activePanelTab === 0 ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.activePanelTab === 0 ? $r('app.color.sl_text_primary') : $r('app.color.sl_text_secondary'))
          Row()
            .width(20)
            .height(3)
            .borderRadius(1.5)
            .backgroundColor(this.activePanelTab === 0 ? AppSettings.shared().accentColor : Color.Transparent)
        }
        .onClick(() => {
          this.activePanelTab = 0;
          if (this.chatAutoFollow) {
            this.scrollChatToBottom(50);
          }
        })

        Column({ space: 5 }) {
          Text('简介')
            .fontSize(14.5)
            .fontWeight(this.activePanelTab === 1 ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.activePanelTab === 1 ? $r('app.color.sl_text_primary') : $r('app.color.sl_text_secondary'))
          Row()
            .width(20)
            .height(3)
            .borderRadius(1.5)
            .backgroundColor(this.activePanelTab === 1 ? AppSettings.shared().accentColor : Color.Transparent)
        }
        .onClick(() => {
          this.activePanelTab = 1;
        })

        Column({ space: 5 }) {
          Text('关注')
            .fontSize(14.5)
            .fontWeight(this.activePanelTab === 2 ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.activePanelTab === 2 ? $r('app.color.sl_text_primary') : $r('app.color.sl_text_secondary'))
          Row()
            .width(20)
            .height(3)
            .borderRadius(1.5)
            .backgroundColor(this.activePanelTab === 2 ? AppSettings.shared().accentColor : Color.Transparent)
        }
        .onClick(() => {
          this.activePanelTab = 2;
          this.loadRoomFavorites();
        })

        Blank()

        Row({ space: 4 }) {
          SymbolGlyph($r('sys.symbol.arrow_clockwise'))
            .fontSize(12)
            .fontColor([$r('app.color.sl_text_secondary')])
          Text('刷新线路')
            .fontSize(11.5)
            .fontWeight(FontWeight.Medium)
            .fontColor($r('app.color.sl_text_secondary'))
        }
        .height(28)
        .padding({ left: 10, right: 10 })
        .borderRadius(14)
        .backgroundColor($r('app.color.sl_pill_bg'))
        .onClick(() => this.openRoomTicket(false))
      }
      .width('100%')
      .alignItems(VerticalAlign.Center)
      .padding({ left: 16, right: 14, top: 9, bottom: 7 })
      .backgroundColor($r('app.color.sl_card_bg'))

      Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

      if (this.activePanelTab === 2) {
        this.FavoritesListContent()
      } else if (this.activePanelTab === 0) {
        if (AppSettings.shared().showPlayerSc && this.pinnedSc.length > 0) {
          Scroll() {
            Row({ space: 8 }) {
              ForEach(this.pinnedSc, (sc: ScPinItem) => {
                Column({ space: 3 }) {
                  Row({ space: 5 }) {
                    if (sc.priceLabel.length > 0) {
                      Text(sc.priceLabel)
                        .fontSize(10.5)
                        .fontWeight(FontWeight.Bold)
                        .fontColor('#FFFFFF')
                        .padding({ left: 5, right: 5, top: 1, bottom: 1 })
                        .borderRadius(6)
                        .backgroundColor('#33000000')
                    }
                    Text(sc.user)
                      .fontSize(11)
                      .fontColor('#FFFFFF')
                      .fontWeight(FontWeight.Medium)
                  }
                  Text(sc.text).fontSize(11.5).fontColor('#FFFFFF').maxLines(2)
                }
                .padding({ left: 10, right: 10, top: 7, bottom: 7 })
                .borderRadius(10)
                .backgroundColor(sc.color)
                .shadow({ radius: 6, color: '#18000000', offsetY: 2 })
              }, (sc: ScPinItem) => sc.id + String(sc.placeholder))
            }
            .padding({ left: 12, right: 12, top: 8, bottom: 4 })
          }
          .scrollable(ScrollDirection.Horizontal)
          .align(Alignment.Start)
          .scrollBar(BarState.Off)
          .width('100%')
        }

        Stack({ alignContent: Alignment.BottomEnd }) {
          List({ space: Math.max(4, AppSettings.shared().chatAppearance.gap), scroller: this.chatScroller }) {
            ForEach(this.chatRows, (row: ChatRowItem) => {
              ListItem() {
                if (row.isSc) {
                  Column({ space: 4 }) {
                    Row({ space: 6 }) {
                      Text(row.priceLabel ? 'SC ' + row.priceLabel : 'SC')
                        .fontSize(11)
                        .fontWeight(FontWeight.Bold)
                        .fontColor('#FFFFFF')
                        .padding({ left: 6, right: 6, top: 1.5, bottom: 1.5 })
                        .borderRadius(6)
                        .backgroundColor('#33000000')
                      Text(row.user)
                        .fontSize(12)
                        .fontColor('#FFFFFF')
                        .fontWeight(FontWeight.Medium)
                    }
                    Text(row.text)
                      .fontSize(AppSettings.shared().chatAppearance.size)
                      .fontColor('#FFFFFF')
                  }
                  .width('100%')
                  .padding(10)
                  .borderRadius(12)
                  .backgroundColor(row.color)
                  .alignItems(HorizontalAlign.Start)
                } else {
                  Text() {
                    Span(row.user.length > 0 ? `${row.user}: ` : '')
                      .fontColor($r('app.color.sl_text_secondary'))
                      .fontWeight(FontWeight.Medium)
                    ForEach(this.inlineParts(row), (part: InlineChatPart) => {
                      if (part.emote !== undefined) {
                        ImageSpan(part.emote)
                          .height(AppSettings.shared().chatAppearance.size * 1.2)
                          .objectFit(ImageFit.Contain)
                          .verticalAlign(ImageSpanAlignment.CENTER)
                      } else {
                        Span(part.text ?? '')
                          .fontColor(row.useSystemColor ? $r('app.color.sl_text_primary') : row.color)
                      }
                    })
                  }
                  .fontSize(AppSettings.shared().chatAppearance.size)
                  .lineHeight(AppSettings.shared().chatAppearance.size + 6)
                  .padding(AppSettings.shared().chatAppearance.bubbles ? { left: 10, right: 10, top: 6, bottom: 6 } : { left: 2, right: 2, top: 2, bottom: 2 })
                  .borderRadius(10)
                  .backgroundColor(AppSettings.shared().chatAppearance.bubbles ? $r('app.color.sl_card_bg') : Color.Transparent)
                  .width('100%')
                }
              }
            }, (row: ChatRowItem) => `${row.id}-${row.placeholder}`)
          }
          .width('100%')
          .height('100%')
          .padding({ left: 14, right: 14, top: 8, bottom: 14 + this.safeBottom })
          .onTouch((ev: TouchEvent) => {
            if (ev.type === TouchType.Down) {
              this.userDraggingChat = true;
            }
          })
          .onScrollIndex((_start: number, end: number) => {
            this.lastVisibleChatEnd = end;
            if (this.userDraggingChat && this.chatRows.length > 0) {
              this.chatAutoFollow = end >= this.chatRows.length - 2;
            }
          })
          .onReachEnd(() => {
            this.chatAutoFollow = true;
            this.userDraggingChat = false;
          })
          .onScrollStop(() => {
            if (this.userDraggingChat && this.chatRows.length > 0) {
              this.chatAutoFollow = this.lastVisibleChatEnd >= this.chatRows.length - 2;
              this.userDraggingChat = false;
            }
          })

          if (!this.chatAutoFollow && this.chatRows.length > 0) {
            Button() {
              Row({ space: 4 }) {
                SymbolGlyph($r('sys.symbol.arrow_down'))
                  .fontSize(13)
                  .fontColor(['#FFFFFF'])
                Text('回到最新')
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .fontColor('#FFFFFF')
              }
              .padding({ left: 12, right: 12 })
            }
            .height(32)
            .borderRadius(16)
            .backgroundColor(AppSettings.shared().accentColor)
            .shadow({ radius: 10, color: '#26000000', offsetY: 3 })
            .margin({ right: 14, bottom: 14 + this.safeBottom })
            .onClick(() => {
              this.chatAutoFollow = true;
              this.userDraggingChat = false;
              this.scrollChatToBottom(0);
            })
          }
        }
        .layoutWeight(1)
        .width('100%')
      } else {
        Scroll() {
          Column({ space: 12 }) {
            Column({ space: 10 }) {
              Text(this.room.title.length > 0 ? this.room.title : this.room.anchor)
                .fontSize(17)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
                .width('100%')

              Row({ space: 8 }) {
                Image(platformMediaRes(this.room.site))
                  .width(20)
                  .height(20)
                  .borderRadius(5)
                Text(this.room.anchor)
                  .fontSize(13.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor($r('app.color.sl_text_primary'))
                Text(`房号 ${this.room.id}`)
                  .fontSize(11)
                  .fontColor($r('app.color.sl_text_secondary'))
                  .padding({ left: 7, right: 7, top: 2, bottom: 2 })
                  .borderRadius(8)
                  .backgroundColor($r('app.color.sl_pill_bg'))
              }
              .width('100%')

              if (this.intro.length > 0) {
                Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))
                Text(this.intro)
                  .fontSize(13)
                  .lineHeight(20)
                  .fontColor($r('app.color.sl_text_secondary'))
                  .width('100%')
              }
            }
            .width('100%')
            .padding(16)
            .borderRadius(14)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })

            Row({ space: 10 }) {
              Button() {
                Row({ space: 6 }) {
                  SymbolGlyph($r('sys.symbol.link'))
                    .fontSize(15)
                    .fontColor(['#FFFFFF'])
                  Text('复制房间链接').fontSize(13).fontWeight(FontWeight.Medium).fontColor('#FFFFFF')
                }
              }
              .layoutWeight(1)
              .height(42)
              .borderRadius(21)
              .backgroundColor(AppSettings.shared().accentColor)
              .onClick(() => this.copyRoomUrl())

              Button() {
                Row({ space: 6 }) {
                  SymbolGlyph($r('sys.symbol.play_circle_fill'))
                    .fontSize(15)
                    .fontColor([$r('app.color.sl_text_primary')])
                  Text('复制播放直链')
                    .fontSize(13)
                    .fontWeight(FontWeight.Medium)
                    .fontColor($r('app.color.sl_text_primary'))
                }
              }
              .layoutWeight(1)
              .height(42)
              .borderRadius(21)
              .backgroundColor($r('app.color.sl_card_bg'))
              .border({ width: 0.5, color: $r('app.color.sl_card_border') })
              .onClick(() => this.copyTempStreamLink())
            }
            .width('100%')
          }
          .padding({ left: 14, right: 14, top: 14, bottom: 14 + this.safeBottom })
        }
        .align(Alignment.Top)
        .layoutWeight(1)
        .width('100%')
      }
    }
    .layoutWeight(1)
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
    .gesture(
      PanGesture({ direction: PanDirection.Horizontal, distance: 48 })
        .onActionEnd((ev: GestureEvent) => {
          if (Math.abs(ev.offsetX) < 56 || Math.abs(ev.offsetX) < Math.abs(ev.offsetY) * 1.4) {
            return;
          }
          const nextTab = ev.offsetX < 0 ? this.activePanelTab + 1 : this.activePanelTab - 1;
          if (nextTab >= 0 && nextTab <= 2) {
            this.activePanelTab = nextTab;
            if (nextTab === 2) {
              this.loadRoomFavorites();
            } else if (nextTab === 0 && this.chatAutoFollow) {
              this.scrollChatToBottom(50);
            }
          }
        })
    )
  }

  @Builder
  FavoritesListContent() {
    Column({ space: 8 }) {
      Row({ space: 8 }) {
        Text('直播中')
          .fontSize(12)
          .fontWeight(this.followFilter === 'live' ? FontWeight.Bold : FontWeight.Normal)
          .padding({ left: 12, right: 12, top: 5, bottom: 5 })
          .borderRadius(14)
          .backgroundColor(this.followFilter === 'live' ? AppSettings.shared().accentColor : $r('app.color.sl_card_bg'))
          .fontColor(this.followFilter === 'live' ? '#FFFFFF' : $r('app.color.sl_text_primary'))
          .onClick(() => { this.followFilter = 'live'; })
        Text('全部')
          .fontSize(12)
          .fontWeight(this.followFilter === 'all' ? FontWeight.Bold : FontWeight.Normal)
          .padding({ left: 12, right: 12, top: 5, bottom: 5 })
          .borderRadius(14)
          .backgroundColor(this.followFilter === 'all' ? AppSettings.shared().accentColor : $r('app.color.sl_card_bg'))
          .fontColor(this.followFilter === 'all' ? '#FFFFFF' : $r('app.color.sl_text_primary'))
          .onClick(() => { this.followFilter = 'all'; })
        Blank()
        Text(this.followLoading ? '刷新中…' : '刷新')
          .fontSize(12)
          .fontColor(AppSettings.shared().accentColor)
          .onClick(() => this.loadRoomFavorites())
      }
      .width('100%')
      .padding({ left: 14, right: 14, top: 10 })

      if (this.filteredFollowRooms().length === 0) {
        Text(this.followRooms.length === 0 ? '还没有关注的主播' : '暂无符合条件的关注，可切换到「全部」')
          .fontSize(12.5)
          .fontColor($r('app.color.sl_text_secondary'))
          .padding(20)
      } else {
        List({ space: 8 }) {
          ForEach(this.filteredFollowRooms(), (r: RoomInfo) => {
            ListItem() {
              Row({ space: 10 }) {
                Image(r.avatar.length > 0 ? r.avatar : platformMediaRes(r.site))
                  .width(36).height(36).borderRadius(18).objectFit(ImageFit.Cover)
                Column({ space: 2 }) {
                  Text(r.anchor || r.id)
                    .fontSize(13.5).fontWeight(FontWeight.Medium)
                    .fontColor($r('app.color.sl_text_primary'))
                    .maxLines(1).textOverflow({ overflow: TextOverflow.Ellipsis })
                  Text(`${getPlatformInfo(r.site)?.shortName ?? r.site} · ${r.site === this.room.site && r.id === this.room.id ? '正在观看' : (r.live ? '直播中' : '未开播')}`)
                    .fontSize(11)
                    .fontColor(r.live ? '#22C55E' : $r('app.color.sl_text_secondary'))
                    .maxLines(1).textOverflow({ overflow: TextOverflow.Ellipsis })
                }
                .layoutWeight(1).alignItems(HorizontalAlign.Start)
              }
              .width('100%').padding(10).borderRadius(12)
              .backgroundColor(r.site === this.room.site && r.id === this.room.id ? withAlpha(AppSettings.shared().accentColor, '1A') : $r('app.color.sl_card_bg'))
              .border({ width: 0.5, color: r.site === this.room.site && r.id === this.room.id ? AppSettings.shared().accentColor : $r('app.color.sl_card_border') })
              .onClick(() => this.switchToRoom(r))
            }
          }, (r: RoomInfo) => `${r.site}_${r.id}_${r.live ? 1 : 0}`)
        }
        .layoutWeight(1)
        .width('100%')
        .padding({ left: 12, right: 12, bottom: 14 + this.safeBottom })
      }
    }
    .layoutWeight(1)
    .width('100%')
  }

  @Builder
  FavoritesSheetBuilder() {
    Column() {
      this.SheetHeader('关注列表')
      this.FavoritesListContent()
    }
    .width('100%')
    .height('100%')
  }

  // 浮层开合只认 sheetOpen：收起动画期间保持面板内容不变，
  // activeSheet 统一交给 bindSheet 的 onDisappear 清理；同一帧清空面板内容会让半模态收不起来。
  private closeSheet(): void {
    this.sheetOpen = false;
  }

  // 横屏（含横屏全屏）时屏幕可用高度被大幅压缩，MEDIUM 只有半个屏幕，改用 LARGE 并依靠面板内部滚动。
  private sheetTall(): boolean {
    return this.isLandscape || (this.fullscreen && !this.portrait);
  }

  @Builder
  SheetHeader(title: string) {
    Row() {
      Text(title)
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor($r('app.color.sl_text_primary'))
      Blank()
      Button() {
        SymbolGlyph($r('sys.symbol.xmark'))
          .fontSize(15)
          .fontColor([$r('app.color.sl_text_secondary')])
      }
      .width(32)
      .height(32)
      .padding(0)
      .type(ButtonType.Circle)
      .backgroundColor($r('app.color.sl_pill_bg'))
      .onClick(() => this.closeSheet())
    }
    .width('100%')
    .alignItems(VerticalAlign.Center)
    .padding({ bottom: 4 })
  }

  @Builder
  QualitySheetBuilder() {
    Column() {
      // 标题固定在顶部，列表超出面板高度时只滚动列表区域
      Column() {
        this.SheetHeader('选择画质')
      }
      .width('100%')
      .padding({ left: 18, right: 18, top: 18 })

      Scroll() {
        Column({ space: 10 }) {
          ForEach(this.qualities, (q: QualityInfo) => {
            Row() {
              Text(q.label)
                .fontSize(15)
                .fontWeight(this.selectedQualityId === q.id ? FontWeight.Bold : FontWeight.Normal)
                .fontColor(this.selectedQualityId === q.id ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary'))
                .layoutWeight(1)
              if (this.selectedQualityId === q.id) {
                SymbolGlyph($r('sys.symbol.checkmark_circle_fill'))
                  .fontSize(20)
                  .fontColor([AppSettings.shared().accentColor])
              }
            }
            .width('100%')
            .height(48)
            .padding({ left: 16, right: 16 })
            .borderRadius(12)
            .backgroundColor(
              this.selectedQualityId === q.id
                ? withAlpha(AppSettings.shared().accentColor, '1A')
                : $r('app.color.sl_card_elevated')
            )
            .onClick(() => this.switchQuality(q.id))
          }, (q: QualityInfo) => q.id)
        }
        .width('100%')
        .padding({ left: 18, right: 18, top: 10, bottom: 18 })
      }
      .layoutWeight(1)
      .width('100%')
      .align(Alignment.Top)
      .scrollBar(BarState.Auto)
      .edgeEffect(EdgeEffect.Spring)
    }
    .width('100%')
    .height('100%')
  }

  @Builder
  SourceSheetBuilder() {
    Column() {
      // 标题固定在顶部，线路较多时只滚动列表区域
      Column() {
        this.SheetHeader('选择播放线路')
      }
      .width('100%')
      .padding({ left: 18, right: 18, top: 18 })

      Scroll() {
        Column({ space: 10 }) {
          ForEach(this.sources, (s: SourceInfo, idx: number) => {
            Row({ space: 8 }) {
              Text(s.label)
                .fontSize(14.5)
                .fontWeight(this.selectedSourceIdx === idx ? FontWeight.Bold : FontWeight.Normal)
                .fontColor(this.selectedSourceIdx === idx ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary'))
                .layoutWeight(1)
              Text(s.hls ? 'HLS' : 'FLV')
                .fontSize(10.5)
                .fontWeight(FontWeight.Medium)
                .fontColor($r('app.color.sl_text_secondary'))
                .padding({ left: 6, right: 6, top: 2, bottom: 2 })
                .borderRadius(6)
                .backgroundColor($r('app.color.sl_pill_bg'))
              if (this.selectedSourceIdx === idx) {
                SymbolGlyph($r('sys.symbol.checkmark_circle_fill'))
                  .fontSize(20)
                  .fontColor([AppSettings.shared().accentColor])
              }
            }
            .width('100%')
            .height(48)
            .padding({ left: 16, right: 14 })
            .borderRadius(12)
            .backgroundColor(
              this.selectedSourceIdx === idx
                ? withAlpha(AppSettings.shared().accentColor, '1A')
                : $r('app.color.sl_card_elevated')
            )
            .onClick(() => {
              this.closeSheet();
              this.cancelRoomRequest();
              this.recovery.selectSource(idx);
              this.startStream(idx);
            })
          }, (s: SourceInfo, idx: number) => `${idx}_${s.label}`)
        }
        .width('100%')
        .padding({ left: 18, right: 18, top: 10, bottom: 18 })
      }
      .layoutWeight(1)
      .width('100%')
      .align(Alignment.Top)
      .scrollBar(BarState.Auto)
      .edgeEffect(EdgeEffect.Spring)
    }
    .width('100%')
    .height('100%')
  }

  @Builder
  QuickSettingsBuilder() {
    Column() {
      // 标题固定在顶部，内容超出面板高度时只滚动下方区域
      Column() {
        this.SheetHeader('播放快捷设置')
      }
      .width('100%')
      .padding({ left: 18, right: 18, top: 16 })

      Scroll() {
        Column({ space: 14 }) {
          // 顶部快捷功能卡片
          Row({ space: 10 }) {
            if (this.pipSupported) {
              Column({ space: 6 }) {
                SymbolGlyph($r('sys.symbol.play_round_rectangle_fill'))
                  .fontSize(22)
                  .fontColor([$r('app.color.sl_text_primary')])
                Text('画中画').fontSize(12.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_primary'))
              }
              .layoutWeight(1)
              .padding({ top: 14, bottom: 12 })
              .borderRadius(14)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .onClick(() => {
                this.closeSheet();
                this.enterPiP();
              })
            }

            Column({ space: 6 }) {
              SymbolGlyph($r('sys.symbol.camera_fill'))
                .fontSize(22)
                .fontColor([$r('app.color.sl_text_primary')])
              Text('画面截图').fontSize(12.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_primary'))
            }
            .layoutWeight(1)
            .padding({ top: 14, bottom: 12 })
            .borderRadius(14)
            .backgroundColor($r('app.color.sl_card_elevated'))
            .onClick(() => {
              // 截图面板直接替换当前浮层内容，避免刚收起就重新打开导致半模态状态错乱
              this.captureSnapshot();
            })

            Column({ space: 6 }) {
              SymbolGlyph($r('sys.symbol.headphones_fill'))
                .fontSize(22)
                .fontColor([this.backgroundListening ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary')])
              Text(this.backgroundListening ? '关闭后台听' : '后台听')
                .fontSize(12.5)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.backgroundListening ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary'))
            }
            .layoutWeight(1)
            .padding({ top: 14, bottom: 12 })
            .borderRadius(14)
            .backgroundColor(
              this.backgroundListening
                ? withAlpha(AppSettings.shared().accentColor, '1A')
                : $r('app.color.sl_card_elevated')
            )
            .enabled(!this.backgroundPending)
            .onClick(() => this.toggleBackgroundAudio())
          }
          .width('100%')

          if (this.fullscreen && this.phonePlayer) {
            Row({ space: 8 }) {
              Button(this.portrait ? '切换到横屏' : '切换到竖屏')
                .layoutWeight(1).fontSize(14).backgroundColor(AppSettings.shared().accentColor)
                .onClick(() => {
                  this.closeSheet();
                  this.directionOverride = this.portrait ? 'landscape' : 'portrait';
                  this.updateFullscreen();
                })
              if (this.sources.length > 0) {
                Button('切换线路').layoutWeight(1).fontSize(14).backgroundColor(AppSettings.shared().accentColor)
                  .onClick(() => { this.activeSheet = 'source'; })
              }
            }.width('100%')
            if (this.portrait) {
              PlaybackChoice({
                title: '竖屏全屏消息样式', values: ['chat', 'scroll', 'off'],
                labels: ['聊天列表', '滚动弹幕', '关闭'], selected: this.portraitMessages,
                onSelect: (value: string) => this.setPortraitMessages(value),
              })
              PlaybackChoice({
                title: '定时关闭', values: ['0', '15', '30', '60'],
                labels: ['取消', '15 分', '30 分', '60 分'], selected: this.closeAt === 0 ? '0' : '',
                onSelect: (value: string) => {
                  this.closeAt = value === '0' ? 0 : Date.now() + Number(value) * 60000;
                  showToast(this.getUIContext(), value === '0' ? '已取消定时关闭' : value + ' 分钟后关闭直播间');
                },
              })
            }
          }

          // 画面比例（标题在上，分段胶囊在下，永不换行）
          Column({ space: 8 }) {
            Text('画面比例')
              .fontSize(13)
              .fontWeight(FontWeight.Medium)
              .fontColor($r('app.color.sl_text_secondary'))
              .width('100%')
            Row({ space: 4 }) {
              ForEach(this.portrait ? ['fill', 'fit'] : VIDEO_SCALES, (sc: string) => {
                Text(videoScaleLabel(sc))
                  .layoutWeight(1)
                  .textAlign(TextAlign.Center)
                  .height(34)
                  .fontSize(12)
                  .fontWeight(this.currentScale() === sc ? FontWeight.Bold : FontWeight.Normal)
                  .borderRadius(10)
                  .backgroundColor(this.currentScale() === sc ? AppSettings.shared().accentColor : Color.Transparent)
                  .fontColor(this.currentScale() === sc ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                  .onClick(() => {
                    if (this.portrait) {
                      this.portraitScale = sc;
                      AppSettings.shared().portraitScale = sc;
                    } else {
                      this.videoScale = sc;
                      AppSettings.shared().videoScale = sc;
                    }
                    AppSettings.shared().saveAll();
                  })
              }, (sc: string) => `${sc}_${this.currentScale() === sc ? 1 : 0}`)
            }
            .padding(3)
            .borderRadius(12)
            .backgroundColor($r('app.color.sl_card_elevated'))
            .width('100%')
          }
          .width('100%')

          // 缓冲档位
          Column({ space: 8 }) {
            Text('缓冲档位')
              .fontSize(13)
              .fontWeight(FontWeight.Medium)
              .fontColor($r('app.color.sl_text_secondary'))
              .width('100%')
            Row({ space: 4 }) {
              ForEach(BUFFER_PROFILES, (bp: BufferProfileConfig) => {
                Text(bp.label)
                  .layoutWeight(1)
                  .textAlign(TextAlign.Center)
                  .height(34)
                  .fontSize(12)
                  .fontWeight(this.bufferProfileId === bp.id ? FontWeight.Bold : FontWeight.Normal)
                  .borderRadius(10)
                  .backgroundColor(this.bufferProfileId === bp.id ? AppSettings.shared().accentColor : Color.Transparent)
                  .fontColor(this.bufferProfileId === bp.id ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                  .onClick(() => {
                    this.bufferProfileId = bp.id;
                    AppSettings.shared().bufferProfile = bp.id;
                    AppSettings.shared().saveAll();
                    this.applyBufferProfile();
                  })
              }, (bp: BufferProfileConfig) => `${bp.id}_${this.bufferProfileId === bp.id ? 1 : 0}`)
            }
            .padding(3)
            .borderRadius(12)
            .backgroundColor($r('app.color.sl_card_elevated'))
            .width('100%')
          }
          .width('100%')

          // 开关与直链操作组
          Column() {
            Row() {
              Text('播放诊断信息').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
              Toggle({ type: ToggleType.Switch, isOn: this.diagnosticsOn })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((on: boolean) => {
                  this.diagnosticsOn = on;
                  AppSettings.shared().diagnosticsEnabled = on;
                  AppSettings.shared().saveAll();
                })
            }
            .width('100%')
            .padding({ left: 14, right: 12, top: 8, bottom: 8 })

            Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 14 })

            Row() {
              Text('优先软解').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
              Toggle({ type: ToggleType.Switch, isOn: AppSettings.shared().preferSoftwareDecode })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((on: boolean) => {
                  AppSettings.shared().preferSoftwareDecode = on;
                  AppSettings.shared().saveAll();
                  NativeBridge.playerSetPreferSoftware(on);
                  showToast(this.getUIContext(), '切换线路或重进房间生效');
                })
            }
            .width('100%')
            .padding({ left: 14, right: 12, top: 8, bottom: 8 })

            Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 14 })

            Row() {
              Text('复制播放直链（临时有效）').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
              Button('复制')
                .height(30)
                .padding({ left: 14, right: 14 })
                .fontSize(12)
                .borderRadius(15)
                .backgroundColor(AppSettings.shared().accentColor)
                .fontColor('#FFFFFF')
                .onClick(() => this.copyTempStreamLink())
            }
            .width('100%')
            .padding({ left: 14, right: 12, top: 10, bottom: 10 })
          }
          .borderRadius(14)
          .backgroundColor($r('app.color.sl_card_elevated'))
          .width('100%')
        }
        .width('100%')
        .padding({ left: 18, right: 18, top: 14, bottom: 24 })
      }
      .layoutWeight(1)
      .width('100%')
      .align(Alignment.Top)
      .scrollBar(BarState.Auto)
      .edgeEffect(EdgeEffect.Spring)
    }
    .width('100%')
    .height('100%')
  }

  @Builder
  SnapshotBuilder() {
    Column() {
      // 标题固定在顶部，截图在横屏下可能高于面板可用高度，交给下方滚动区域
      Column() {
        this.SheetHeader('画面截图')
      }
      .width('100%')
      .padding({ left: 18, right: 18, top: 18 })

      Scroll() {
        Column({ space: 14 }) {
          if (this.snapshotPixelMap !== null) {
            Image(this.snapshotPixelMap)
              .width('100%')
              .aspectRatio(Math.max(0.5, this.videoWidth / Math.max(1, this.videoHeight)))
              .objectFit(ImageFit.Contain)
              .borderRadius(14)
              .border({ width: 0.5, color: $r('app.color.sl_card_border') })
              .shadow({ radius: 14, color: '#1A000000', offsetY: 4 })
          }
          Button('关闭')
            .width('100%')
            .height(42)
            .borderRadius(21)
            .fontSize(14)
            .fontWeight(FontWeight.Medium)
            .backgroundColor(AppSettings.shared().accentColor)
            .fontColor('#FFFFFF')
            .onClick(() => this.closeSheet())
        }
        .width('100%')
        .padding({ left: 18, right: 18, top: 14, bottom: 18 })
      }
      .layoutWeight(1)
      .width('100%')
      .align(Alignment.Top)
      .scrollBar(BarState.Auto)
      .edgeEffect(EdgeEffect.Spring)
    }
    .width('100%')
    .height('100%')
  }

  @Builder
  ActiveSheetBuilder() {
    if (this.activeSheet === 'chat') {
      Column() {
        this.ChatPanel()
      }.width('100%').height('100%')
    } else if (this.activeSheet === 'quality') {
      this.QualitySheetBuilder()
    } else if (this.activeSheet === 'source') {
      this.SourceSheetBuilder()
    } else if (this.activeSheet === 'quick') {
      this.QuickSettingsBuilder()
    } else if (this.activeSheet === 'favorites') {
      this.FavoritesSheetBuilder()
    } else if (this.activeSheet === 'snapshot') {
      this.SnapshotBuilder()
    }
  }

  private beside(): boolean {
    return !this.fullscreen && (this.isHalfFolded ? this.foldVertical : this.isDualPane || this.isLandscape);
  }

  build() {
    // 固定 XComponent 所在节点。全屏与折叠只改变容器约束和相邻面板，不重新绑定视频表面。
    Column() {
      if (!this.fullscreen && this.safeTop > 0) {
        Row().width('100%').height(this.safeTop).backgroundColor($r('app.color.sl_card_bg'))
      }
      Row() {
        Column() {
          if (!this.fullscreen) {
            this.RoomTopBar()
          }
          Column() {
            this.PlayerArea()
          }
          .width('100%')
          .layoutWeight(this.fullscreen || this.beside() || this.isHalfFolded ? 1 : 0)
          if (!this.fullscreen && !this.beside() && !this.isHalfFolded) {
            this.ChatPanel()
          }
        }
        .width(this.beside() ? (this.isHalfFolded ? Math.max(1, this.foldStart - this.safeLeft) : '70%') : '100%')
        .height('100%')
        if (this.beside()) {
          if (this.isHalfFolded) {
            Column().width(this.foldGap).height('100%')
          }
          Column() {
            this.ChatPanel()
          }
          .layoutWeight(1).height('100%')
        }
      }
      .width('100%')
      .height(!this.fullscreen && this.isHalfFolded && !this.foldVertical ? Math.max(1, this.foldStart - this.safeTop) : undefined)
      .layoutWeight(!this.fullscreen && this.isHalfFolded && !this.foldVertical ? 0 : 1)
      if (!this.fullscreen && this.isHalfFolded && !this.foldVertical) {
        Row().height(this.foldGap).width('100%')
        this.ChatPanel()
      }
    }
    .padding({ left: this.fullscreen ? 0 : this.safeLeft, right: this.fullscreen ? 0 : this.safeRight })
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
    .bindSheet($$this.sheetOpen, this.ActiveSheetBuilder(), {
      // 横屏/横屏全屏下 MEDIUM 只剩很矮的一段，改用 LARGE，内容由面板内部滚动承载
      height: this.sheetTall() ? SheetSize.LARGE : SheetSize.MEDIUM,
      showClose: false,
      backgroundColor: $r('app.color.sl_card_bg'),
      onDisappear: () => {
        // 收起动画结束前若已重新打开新的面板，保留当前内容
        if (!this.sheetOpen) {
          this.activeSheet = '';
        }
        this.followFloating = true;
        if (this.portrait) {
          this.scrollChatToBottom();
        }
      },
    })
  }
}
