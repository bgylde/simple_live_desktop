import { preferences } from '@kit.ArkData';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { common } from '@kit.AbilityKit';
import {
  DEFAULT_HOME_ORDER,
  DEFAULT_SITE_ORDER,
  cssColorFromHex,
  COLOR_SWATCHES,
  VIDEO_SCALES,
  STARTING_QUALITIES,
  BUFFER_PROFILES,
} from './AppModels';

export interface DanmakuSettings {
  size: number;
  speed: number;
  area: number;
  opacity: number;
  fps: number;
  blockEmotes: boolean;
  color: boolean;
  messages: boolean;
  superChats: boolean;
  patterns: string[];
  adaptive: boolean;
  topMargin: number;
  bottomMargin: number;
  fontWeight: number;
}

export interface ChatAppearance {
  size: number;
  gap: number;
  bubbles: boolean;
}

export class AppSettings {
  private static readonly STORE_NAME: string = 'simple_live_prefs';
  private static instance: AppSettings | null = null;
  private prefs: preferences.Preferences | null = null;
  private listeners: Array<() => void> = [];
  private themeListener: (() => void) | null = null;

  public themeMode: number = 0; // 0 system, 1 light, 2 dark
  public accentHex: number = 0xff3498db;
  public homeOrder: string[] = DEFAULT_HOME_ORDER.slice();
  public siteOrder: string[] = DEFAULT_SITE_ORDER.slice();

  public autoUpdateFollowEnable: boolean = true;
  public autoUpdateFollowDuration: number = 10;
  public updateFollowThreadCount: number = 0;

  public bufferProfile: string = 'balanced';
  public videoScale: string = 'fit';
  public defaultQuality: string = 'medium';
  public cellularQuality: string = 'medium';
  public autoListen: boolean = false;
  public autoFullscreen: boolean = false;
  public defaultWatchMode: string = 'standard';
  public autoSwitchOnOffline: boolean = false;
  public autoSwitchIntervalMinutes: number = 0;
  public fullscreenDirection: string = 'auto';
  public portraitMessages: string = 'chat';
  public portraitScale: string = 'fill';
  public doubleTapPause: boolean = false;
  public hidePipDanmaku: boolean = true;
  public showPlayerSc: boolean = true;
  public preferSoftwareDecode: boolean = false;

  public autoTimer: boolean = false;
  public timerMinutes: number = 60;
  public roomTimerMinutes: number = 60;

  public chatAppearance: ChatAppearance = { size: 14, gap: 4, bubbles: false };

  public danmakuEnabled: boolean = true;
  public danmaku: DanmakuSettings = {
    size: 16,
    speed: 100,
    area: 50,
    opacity: 85,
    fps: 0,
    blockEmotes: false,
    color: true,
    messages: true,
    superChats: true,
    patterns: [],
    adaptive: true,
    topMargin: 0,
    bottomMargin: 0,
    fontWeight: 4,
  };

  public disclaimerRead: boolean = false;
  public autoCheckUpdate: boolean = true;
  public diagnosticsEnabled: boolean = false;

  public davUrl: string = '';
  public davUsername: string = '';
  public davHasPassword: boolean = false;
  public davAutoOnStart: boolean = false;
  public davAutoOnChange: boolean = false;
  public davLastSyncAt: number = 0;
  public davLastSyncSummary: string = '';
  public lanAskBeforeWrite: boolean = false;

  public static shared(): AppSettings {
    if (AppSettings.instance === null) {
      AppSettings.instance = new AppSettings();
    }
    return AppSettings.instance;
  }

  public addListener(fn: () => void): void {
    this.listeners.push(fn);
  }

  public removeListener(fn: () => void): void {
    const idx = this.listeners.indexOf(fn);
    if (idx >= 0) {
      this.listeners.splice(idx, 1);
    }
  }

  public setThemeListener(fn: (() => void) | null): void {
    this.themeListener = fn;
  }

  private notify(): void {
    if (this.themeListener !== null) {
      this.themeListener();
    }
    for (let i = 0; i < this.listeners.length; i++) {
      this.listeners[i]();
    }
  }

  public get accentColor(): string {
    return cssColorFromHex(this.accentHex);
  }

  public get davConfigured(): boolean {
    return this.davUrl.trim().length > 0;
  }

  public get davIsPlainHttp(): boolean {
    return this.davUrl.trim().toLowerCase().startsWith('http://');
  }

  public async init(context: common.UIAbilityContext): Promise<void> {
    if (this.prefs !== null) {
      return;
    }
    try {
      const p = await preferences.getPreferences(context, AppSettings.STORE_NAME);
      this.themeMode = this.clamp(p.getSync('ThemeMode', 0) as number, 0, 2);
      const hex = p.getSync('kStyleColor', 0xff3498db) as number;
      this.accentHex = COLOR_SWATCHES.some((s) => s.hex === hex) ? hex : 0xff3498db;
      this.homeOrder = this.loadOrder(p.getSync('HomeSort', '') as string, DEFAULT_HOME_ORDER);
      this.siteOrder = this.loadOrder(p.getSync('SiteSort', '') as string, DEFAULT_SITE_ORDER);

      this.autoUpdateFollowEnable = p.getSync('autoUpdateFollowEnable', true) as boolean;
      this.autoUpdateFollowDuration = this.clamp(p.getSync('autoUpdateFollowDuration', 10) as number, 1, 1439);
      this.updateFollowThreadCount = this.clamp(p.getSync('updateFollowThreadCount', 0) as number, 0, 20);

      const bp = p.getSync('bufferProfile', 'balanced') as string;
      this.bufferProfile = BUFFER_PROFILES.some((b) => b.id === bp) ? bp : 'balanced';
      const sc = p.getSync('scale', 'fit') as string;
      this.videoScale = VIDEO_SCALES.indexOf(sc) >= 0 ? sc : 'fit';
      const dq = p.getSync('quality', 'medium') as string;
      this.defaultQuality = STARTING_QUALITIES.indexOf(dq) >= 0 ? dq : 'medium';
      const cq = p.getSync('mobileQuality', 'medium') as string;
      this.cellularQuality = STARTING_QUALITIES.indexOf(cq) >= 0 ? cq : 'medium';

      this.autoListen = p.getSync('autoListen', false) as boolean;
      this.autoFullscreen = p.getSync('autoFullscreen', false) as boolean;
      const watchMode = p.getSync('defaultWatchMode', 'standard') as string;
      this.defaultWatchMode = watchMode === 'portrait' ? 'portrait' : 'standard';
      this.autoSwitchOnOffline = p.getSync('autoSwitchOnOffline', false) as boolean;
      const swMin = p.getSync('autoSwitchIntervalMinutes', 0) as number;
      this.autoSwitchIntervalMinutes = [0, 5, 10, 15, 30, 60].indexOf(swMin) >= 0 ? swMin : 0;
      const direction = p.getSync('fullscreenDirection', 'auto') as string;
      this.fullscreenDirection = direction === 'portrait' || direction === 'landscape' ? direction : 'auto';
      const messages = p.getSync('portraitMessages', 'chat') as string;
      this.portraitMessages = messages === 'off' || messages === 'scroll' ? messages : 'chat';
      this.portraitScale = p.getSync('portraitScale', 'fill') === 'fit' ? 'fit' : 'fill';
      this.doubleTapPause = p.getSync('doubleTapPause', false) as boolean;
      this.hidePipDanmaku = p.getSync('hidePipDanmaku', true) as boolean;
      this.showPlayerSc = p.getSync('showPlayerSc', true) as boolean;
      this.preferSoftwareDecode = p.getSync('preferSoftwareDecode', false) as boolean;
      this.autoTimer = p.getSync('autoTimer', false) as boolean;
      this.timerMinutes = this.clamp(p.getSync('timerMinutes', 60) as number, 1, 1439);
      this.roomTimerMinutes = this.clamp(p.getSync('roomTimerMinutes', 60) as number, 1, 1439);

      this.chatAppearance = {
        size: this.clamp(p.getSync('chatSize', 14) as number, 8, 36),
        gap: this.clamp(p.getSync('chatGap', 4) as number, 0, 12),
        bubbles: p.getSync('chatBubbles', false) as boolean,
      };

      this.danmakuEnabled = p.getSync('danmaku', true) as boolean;
      const rawPatterns = p.getSync('patterns', '') as string;
      const patterns = rawPatterns.length > 0 ? rawPatterns.split('\n').filter((s) => s.length > 0) : [];
      const speed = p.getSync('speed', 100) as number;
      this.danmaku = {
        size: this.clamp(p.getSync('size', 16) as number, 10, 40),
        speed: [50, 75, 100, 125, 150, 200].indexOf(speed) >= 0 ? speed : 100,
        area: this.clamp(p.getSync('area', 50) as number, 10, 100),
        opacity: this.clamp(p.getSync('opacity', 85) as number, 10, 100),
        fps: Math.max(0, p.getSync('fps', 0) as number),
        blockEmotes: p.getSync('DanmuBlockRoomEmoji', false) as boolean,
        color: p.getSync('color', true) as boolean,
        messages: p.getSync('messages', true) as boolean,
        superChats: p.getSync('superChats', true) as boolean,
        patterns: patterns,
        adaptive: p.getSync('adaptiveDanmaku', true) as boolean,
        topMargin: this.clamp(p.getSync('danmuTop', 0) as number, 0, 48),
        bottomMargin: this.clamp(p.getSync('danmuBottom', 0) as number, 0, 48),
        fontWeight: this.clamp(p.getSync('danmuFontWeight', 4) as number, 1, 9),
      };

      this.disclaimerRead = p.getSync('disclaimerRead', false) as boolean;
      this.autoCheckUpdate = p.getSync('autoCheckUpdate', true) as boolean;
      this.diagnosticsEnabled = p.getSync('diagnosticsEnabled', false) as boolean;

      this.davUrl = p.getSync('davUrlV2', '') as string;
      this.davUsername = p.getSync('davUsernameV2', '') as string;
      this.davHasPassword = p.getSync('davHasPasswordV2', false) as boolean;
      this.davAutoOnStart = p.getSync('davAutoOnStartV2', false) as boolean;
      this.davAutoOnChange = p.getSync('davAutoOnChangeV2', false) as boolean;
      this.davLastSyncAt = p.getSync('davLastSyncAtV2', 0) as number;
      this.davLastSyncSummary = p.getSync('davLastSyncSummaryV2', '') as string;
      this.lanAskBeforeWrite = p.getSync('lanAskBeforeWriteV2', false) as boolean;
      // 所有设置读取成功后才允许写回，防止读取中断后用默认值覆盖旧配置。
      this.prefs = p;
    } catch {
      hilog.error(0x3201, 'SimpleLiveSettings', '无法读取偏好设置，本次运行仅使用内存设置');
    }
    this.notify();
  }

  public saveAll(): void {
    const p = this.prefs;
    if (p === null) {
      this.notify();
      return;
    }
    try {
      p.putSync('ThemeMode', this.themeMode);
      p.putSync('kStyleColor', this.accentHex);
      p.putSync('HomeSort', this.homeOrder.join(','));
      p.putSync('SiteSort', this.siteOrder.join(','));
      p.putSync('autoUpdateFollowEnable', this.autoUpdateFollowEnable);
      p.putSync('autoUpdateFollowDuration', this.autoUpdateFollowDuration);
      p.putSync('updateFollowThreadCount', this.updateFollowThreadCount);
      p.putSync('bufferProfile', this.bufferProfile);
      p.putSync('scale', this.videoScale);
      p.putSync('quality', this.defaultQuality);
      p.putSync('mobileQuality', this.cellularQuality);
      p.putSync('autoListen', this.autoListen);
      p.putSync('autoFullscreen', this.autoFullscreen);
      p.putSync('defaultWatchMode', this.defaultWatchMode);
      p.putSync('autoSwitchOnOffline', this.autoSwitchOnOffline);
      p.putSync('autoSwitchIntervalMinutes', this.autoSwitchIntervalMinutes);
      p.putSync('fullscreenDirection', this.fullscreenDirection);
      p.putSync('portraitMessages', this.portraitMessages);
      p.putSync('portraitScale', this.portraitScale);
      p.putSync('doubleTapPause', this.doubleTapPause);
      p.putSync('hidePipDanmaku', this.hidePipDanmaku);
      p.putSync('showPlayerSc', this.showPlayerSc);
      p.putSync('preferSoftwareDecode', this.preferSoftwareDecode);
      p.putSync('autoTimer', this.autoTimer);
      p.putSync('timerMinutes', this.timerMinutes);
      p.putSync('roomTimerMinutes', this.roomTimerMinutes);
      p.putSync('chatSize', this.chatAppearance.size);
      p.putSync('chatGap', this.chatAppearance.gap);
      p.putSync('chatBubbles', this.chatAppearance.bubbles);
      p.putSync('danmaku', this.danmakuEnabled);
      p.putSync('size', this.danmaku.size);
      p.putSync('speed', this.danmaku.speed);
      p.putSync('area', this.danmaku.area);
      p.putSync('opacity', this.danmaku.opacity);
      p.putSync('fps', this.danmaku.fps);
      p.putSync('DanmuBlockRoomEmoji', this.danmaku.blockEmotes);
      p.putSync('color', this.danmaku.color);
      p.putSync('messages', this.danmaku.messages);
      p.putSync('superChats', this.danmaku.superChats);
      p.putSync('patterns', this.danmaku.patterns.join('\n'));
      p.putSync('adaptiveDanmaku', this.danmaku.adaptive);
      p.putSync('danmuTop', this.danmaku.topMargin);
      p.putSync('danmuBottom', this.danmaku.bottomMargin);
      p.putSync('danmuFontWeight', this.danmaku.fontWeight);
      p.putSync('disclaimerRead', this.disclaimerRead);
      p.putSync('autoCheckUpdate', this.autoCheckUpdate);
      p.putSync('diagnosticsEnabled', this.diagnosticsEnabled);
      p.putSync('davUrlV2', this.davUrl);
      p.putSync('davUsernameV2', this.davUsername);
      p.putSync('davHasPasswordV2', this.davHasPassword);
      p.putSync('davAutoOnStartV2', this.davAutoOnStart);
      p.putSync('davAutoOnChangeV2', this.davAutoOnChange);
      p.putSync('davLastSyncAtV2', this.davLastSyncAt);
      p.putSync('davLastSyncSummaryV2', this.davLastSyncSummary);
      p.putSync('lanAskBeforeWriteV2', this.lanAskBeforeWrite);
      p.flush().catch(() => {
        hilog.error(0x3201, 'SimpleLiveSettings', '偏好设置未能写入磁盘');
      });
    } catch {
      hilog.error(0x3201, 'SimpleLiveSettings', '更新偏好设置失败');
    }
    this.notify();
  }

  public resetProfile(): void {
    const keepPatterns = this.danmaku.patterns.slice();
    this.themeMode = 0;
    this.accentHex = 0xff3498db;
    this.homeOrder = DEFAULT_HOME_ORDER.slice();
    this.siteOrder = DEFAULT_SITE_ORDER.slice();
    this.autoUpdateFollowEnable = true;
    this.autoUpdateFollowDuration = 10;
    this.updateFollowThreadCount = 0;
    this.bufferProfile = 'balanced';
    this.videoScale = 'fit';
    this.defaultQuality = 'medium';
    this.cellularQuality = 'medium';
    this.autoListen = false;
    this.autoFullscreen = false;
    this.defaultWatchMode = 'standard';
    this.autoSwitchOnOffline = false;
    this.autoSwitchIntervalMinutes = 0;
    this.fullscreenDirection = 'auto';
    this.portraitMessages = 'chat';
    this.portraitScale = 'fill';
    this.doubleTapPause = false;
    this.hidePipDanmaku = true;
    this.showPlayerSc = true;
    this.preferSoftwareDecode = false;
    this.autoTimer = false;
    this.timerMinutes = 60;
    this.roomTimerMinutes = 60;
    this.chatAppearance = { size: 14, gap: 4, bubbles: false };
    this.danmakuEnabled = true;
    this.danmaku = {
      size: 16,
      speed: 100,
      area: 50,
      opacity: 85,
      fps: 0,
      blockEmotes: false,
      color: true,
      messages: true,
      superChats: true,
      patterns: keepPatterns,
      adaptive: true,
      topMargin: 0,
      bottomMargin: 0,
      fontWeight: 4,
    };
    this.diagnosticsEnabled = false;
    this.saveAll();
  }

  public saveDavConfig(url: string, username: string, hasPassword: boolean): void {
    this.davUrl = url.trim();
    this.davUsername = username.trim();
    this.davHasPassword = hasPassword;
    this.saveAll();
  }

  public clearDavConfig(): void {
    this.davUrl = '';
    this.davUsername = '';
    this.davHasPassword = false;
    this.davAutoOnStart = false;
    this.davAutoOnChange = false;
    this.davLastSyncAt = 0;
    this.davLastSyncSummary = '';
    this.saveAll();
  }

  public recordDavSync(summary: string): void {
    this.davLastSyncAt = Math.floor(Date.now() / 1000);
    this.davLastSyncSummary = summary;
    this.saveAll();
  }

  public followWorkerLimit(): number {
    if (this.updateFollowThreadCount >= 1 && this.updateFollowThreadCount <= 20) {
      return this.updateFollowThreadCount;
    }
    return 4;
  }

  private clamp(v: number, lo: number, hi: number): number {
    if (v < lo) {
      return lo;
    }
    if (v > hi) {
      return hi;
    }
    return Math.round(v);
  }

  private loadOrder(raw: string, allowed: string[]): string[] {
    const parts = raw.length > 0 ? raw.split(',').filter((s) => allowed.indexOf(s) >= 0) : [];
    const result: string[] = [];
    for (let i = 0; i < parts.length; i++) {
      if (result.indexOf(parts[i]) < 0) {
        result.push(parts[i]);
      }
    }
    for (let i = 0; i < allowed.length; i++) {
      if (result.indexOf(allowed[i]) < 0) {
        result.push(allowed[i]);
      }
    }
    return result;
  }
}
