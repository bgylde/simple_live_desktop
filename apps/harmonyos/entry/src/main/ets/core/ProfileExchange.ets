import {
  COLOR_SWATCHES,
  DEFAULT_HOME_ORDER,
  DEFAULT_SITE_ORDER,
  STARTING_QUALITIES,
  VIDEO_SCALES,
  BUFFER_PROFILES,
} from './AppModels';
import { AppSettings } from './AppSettings';

export interface ProfileDocument {
  platform: string;
  values: Map<string, Object>;
  words: string[];
  skipped: number;
}

export class ProfileExchange {
  private static readonly VALID_PLATFORMS: string[] = [
    'android',
    'ios',
    'windows',
    'macos',
    'linux',
    'harmonyos',
    'fuchsia',
  ];
  private static readonly VALID_SPEEDS: number[] = [50, 75, 100, 125, 150, 200];

  public static exportJson(settings: AppSettings, words: string[]): string {
    const config: Record<string, Object> = {};
    config['ThemeMode'] = settings.themeMode;
    config['kStyleColor'] = settings.accentHex;
    config['SiteSort'] = settings.siteOrder.join(',');
    config['HomeSort'] = settings.homeOrder.join(',');
    config['AutoUpdateFollowEnable'] = settings.autoUpdateFollowEnable;
    config['AutoUpdateFollowDuration'] = settings.autoUpdateFollowDuration;
    config['UpdateFollowThreadCount'] = settings.updateFollowThreadCount;
    config['DanmuEnable'] = settings.danmakuEnabled;
    config['DanmuSize'] = settings.danmaku.size;
    config['DanmuFontWeight'] = settings.danmaku.fontWeight;
    config['DanmuArea'] = settings.danmaku.area / 100.0;
    config['DanmuOpacity'] = settings.danmaku.opacity / 100.0;
    config['DanmuTopMargin'] = settings.danmaku.topMargin;
    config['DanmuBottomMargin'] = settings.danmaku.bottomMargin;
    config['ChatTextSize'] = settings.chatAppearance.size;
    config['ChatTextGap'] = settings.chatAppearance.gap;
    config['ChatBubbleStyle'] = settings.chatAppearance.bubbles;
    config['PlayerShowSuperChat'] = settings.showPlayerSc;
    config['AutoExitEnable'] = settings.autoTimer;
    config['AutoExitDuration'] = settings.timerMinutes;
    config['RoomAutoExitDuration'] = settings.roomTimerMinutes;
    config['AutoFullScreen'] = settings.autoFullscreen;
    config['PIPHideDanmu'] = settings.hidePipDanmaku;
    config['ScaleMode'] = Math.max(0, VIDEO_SCALES.indexOf(settings.videoScale));
    config['QualityLevel'] = Math.max(0, STARTING_QUALITIES.indexOf(settings.defaultQuality));
    config['QualityLevelCellular'] = Math.max(0, STARTING_QUALITIES.indexOf(settings.cellularQuality));
    config['kIsDynamic'] = false;

    const harmonyos: Record<string, Object> = {};
    harmonyos['buffer'] = settings.bufferProfile;
    harmonyos['doubleTapPause'] = settings.doubleTapPause;
    harmonyos['adaptiveDanmaku'] = settings.danmaku.adaptive;
    harmonyos['messages'] = settings.danmaku.messages;
    harmonyos['superChats'] = settings.danmaku.superChats;
    harmonyos['color'] = settings.danmaku.color;
    harmonyos['fps'] = settings.danmaku.fps;
    harmonyos['speed'] = settings.danmaku.speed;

    const shield: Record<string, string> = {};
    for (let i = 0; i < words.length; i++) {
      const w = words[i];
      if (w.length > 0 && !ProfileExchange.looksLikePattern(w)) {
        shield[w] = w;
      }
    }

    const payload: Record<string, Object> = {};
    payload['type'] = 'simple_live';
    payload['version'] = 1;
    payload['platform'] = 'harmonyos';
    payload['time'] = Date.now();
    payload['config'] = config;
    payload['harmonyos'] = harmonyos;
    payload['shield'] = shield;
    return JSON.stringify(payload, null, 2);
  }

  public static parse(raw: string): ProfileDocument {
    let text = raw;
    if (text.length > 0 && text.charCodeAt(0) === 0xfeff) {
      text = text.substring(1);
    }
    const root = JSON.parse(text) as Record<string, Object>;
    if (root['type'] !== 'simple_live' || root['version'] !== 1) {
      throw new Error('配置文件类型或版本不兼容');
    }
    const platform = root['platform'] as string;
    if (ProfileExchange.VALID_PLATFORMS.indexOf(platform) < 0) {
      throw new Error('不支持的来源平台');
    }
    const config = root['config'] as Record<string, Object> | undefined;
    const shield = root['shield'] as Record<string, Object> | undefined;
    if (config === undefined || shield === undefined) {
      throw new Error('配置文件缺少必要字段');
    }

    const values = new Map<string, Object>();
    let skipped = 0;
    const keys = Object.keys(config);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const v = config[k];
      if (k === 'ThemeMode' && typeof v === 'number' && v >= 0 && v <= 2) {
        values.set(k, Math.round(v));
      } else if (k === 'kStyleColor' && typeof v === 'number' && COLOR_SWATCHES.some((s) => s.hex === v)) {
        values.set(k, v);
      } else if (k === 'SiteSort' && typeof v === 'string' && ProfileExchange.validOrder(v, DEFAULT_SITE_ORDER)) {
        values.set(k, v);
      } else if (k === 'HomeSort' && typeof v === 'string' && ProfileExchange.validOrder(v, DEFAULT_HOME_ORDER)) {
        values.set(k, v);
      } else if (
        (k === 'AutoUpdateFollowEnable' ||
          k === 'DanmuEnable' ||
          k === 'ChatBubbleStyle' ||
          k === 'PlayerShowSuperChat' ||
          k === 'AutoExitEnable' ||
          k === 'AutoFullScreen' ||
          k === 'PIPHideDanmu') &&
        typeof v === 'boolean'
      ) {
        values.set(k, v);
      } else if (
        (k === 'AutoUpdateFollowDuration' || k === 'AutoExitDuration' || k === 'RoomAutoExitDuration') &&
        typeof v === 'number' &&
        v >= 1 &&
        v <= 1439
      ) {
        values.set(k, Math.round(v));
      } else if (k === 'UpdateFollowThreadCount' && typeof v === 'number' && v >= 0 && v <= 20) {
        values.set(k, Math.round(v));
      } else if (k === 'DanmuSize' && typeof v === 'number' && v >= 10 && v <= 40) {
        values.set(k, Math.round(v));
      } else if (k === 'DanmuFontWeight' && typeof v === 'number' && v >= 1 && v <= 9) {
        values.set(k, Math.round(v));
      } else if ((k === 'DanmuArea' || k === 'DanmuOpacity') && typeof v === 'number' && v >= 0.1 && v <= 1.0) {
        values.set(k, Math.round(v * 100));
      } else if ((k === 'DanmuTopMargin' || k === 'DanmuBottomMargin') && typeof v === 'number' && v >= 0 && v <= 48) {
        values.set(k, Math.round(v));
      } else if (k === 'ChatTextSize' && typeof v === 'number' && v >= 8 && v <= 36) {
        values.set(k, Math.round(v));
      } else if (k === 'ChatTextGap' && typeof v === 'number' && v >= 0 && v <= 12) {
        values.set(k, Math.round(v));
      } else if (k === 'ScaleMode' && typeof v === 'number' && v >= 0 && v < VIDEO_SCALES.length) {
        values.set(k, Math.round(v));
      } else if (
        (k === 'QualityLevel' || k === 'QualityLevelCellular') &&
        typeof v === 'number' &&
        v >= 0 &&
        v < STARTING_QUALITIES.length
      ) {
        values.set(k, Math.round(v));
      } else {
        skipped++;
      }
    }

    const extra = (root['harmonyos'] ?? root['ios']) as Record<string, Object> | undefined;
    if (extra !== undefined) {
      const eKeys = Object.keys(extra);
      for (let i = 0; i < eKeys.length; i++) {
        const k = eKeys[i];
        const v = extra[k];
        if (k === 'buffer' && typeof v === 'string' && BUFFER_PROFILES.some((b) => b.id === v)) {
          values.set('ext.buffer', v);
        } else if (
          (k === 'doubleTapPause' ||
            k === 'adaptiveDanmaku' ||
            k === 'messages' ||
            k === 'superChats' ||
            k === 'color') &&
          typeof v === 'boolean'
        ) {
          values.set('ext.' + k, v);
        } else if (k === 'speed' && typeof v === 'number' && ProfileExchange.VALID_SPEEDS.indexOf(v) >= 0) {
          values.set('ext.speed', v);
        } else if (k === 'fps' && typeof v === 'number' && (v === 0 || v === 20 || v === 30 || v >= 60)) {
          values.set('ext.fps', Math.round(v));
        }
      }
    }

    const words: string[] = [];
    const sKeys = Object.keys(shield);
    for (let i = 0; i < sKeys.length; i++) {
      const k = sKeys[i];
      const trimmed = k.trim();
      if (trimmed.length > 0 && k.length <= 64 && !ProfileExchange.looksLikePattern(k)) {
        words.push(k);
      }
    }

    return { platform: platform, values: values, words: words.sort(), skipped: skipped };
  }

  public static apply(doc: ProfileDocument, settings: AppSettings): void {
    doc.values.forEach((v: Object, k: string) => {
      switch (k) {
        case 'ThemeMode':
          settings.themeMode = v as number;
          break;
        case 'kStyleColor':
          settings.accentHex = v as number;
          break;
        case 'SiteSort':
          settings.siteOrder = (v as string).split(',');
          break;
        case 'HomeSort':
          settings.homeOrder = (v as string).split(',');
          break;
        case 'AutoUpdateFollowEnable':
          settings.autoUpdateFollowEnable = v as boolean;
          break;
        case 'AutoUpdateFollowDuration':
          settings.autoUpdateFollowDuration = v as number;
          break;
        case 'UpdateFollowThreadCount':
          settings.updateFollowThreadCount = v as number;
          break;
        case 'DanmuEnable':
          settings.danmakuEnabled = v as boolean;
          break;
        case 'DanmuSize':
          settings.danmaku.size = v as number;
          break;
        case 'DanmuFontWeight':
          settings.danmaku.fontWeight = v as number;
          break;
        case 'DanmuArea':
          settings.danmaku.area = v as number;
          break;
        case 'DanmuOpacity':
          settings.danmaku.opacity = v as number;
          break;
        case 'DanmuTopMargin':
          settings.danmaku.topMargin = v as number;
          break;
        case 'DanmuBottomMargin':
          settings.danmaku.bottomMargin = v as number;
          break;
        case 'ChatTextSize':
          settings.chatAppearance.size = v as number;
          break;
        case 'ChatTextGap':
          settings.chatAppearance.gap = v as number;
          break;
        case 'ChatBubbleStyle':
          settings.chatAppearance.bubbles = v as boolean;
          break;
        case 'PlayerShowSuperChat':
          settings.showPlayerSc = v as boolean;
          break;
        case 'AutoExitEnable':
          settings.autoTimer = v as boolean;
          break;
        case 'AutoExitDuration':
          settings.timerMinutes = v as number;
          break;
        case 'RoomAutoExitDuration':
          settings.roomTimerMinutes = v as number;
          break;
        case 'AutoFullScreen':
          settings.autoFullscreen = v as boolean;
          break;
        case 'PIPHideDanmu':
          settings.hidePipDanmaku = v as boolean;
          break;
        case 'ScaleMode':
          settings.videoScale = VIDEO_SCALES[v as number];
          break;
        case 'QualityLevel':
          settings.defaultQuality = STARTING_QUALITIES[v as number];
          break;
        case 'QualityLevelCellular':
          settings.cellularQuality = STARTING_QUALITIES[v as number];
          break;
        case 'ext.buffer':
          settings.bufferProfile = v as string;
          break;
        case 'ext.doubleTapPause':
          settings.doubleTapPause = v as boolean;
          break;
        case 'ext.adaptiveDanmaku':
          settings.danmaku.adaptive = v as boolean;
          break;
        case 'ext.messages':
          settings.danmaku.messages = v as boolean;
          break;
        case 'ext.superChats':
          settings.danmaku.superChats = v as boolean;
          break;
        case 'ext.color':
          settings.danmaku.color = v as boolean;
          break;
        case 'ext.speed':
          settings.danmaku.speed = v as number;
          break;
        case 'ext.fps':
          settings.danmaku.fps = v as number;
          break;
      }
    });
    settings.saveAll();
  }

  public static looksLikePattern(text: string): boolean {
    return text.length >= 2 && text.startsWith('/') && text.endsWith('/');
  }

  private static validOrder(raw: string, allowed: string[]): boolean {
    const parts = raw.split(',');
    if (parts.length !== allowed.length) {
      return false;
    }
    const set = new Set<string>(parts);
    if (set.size !== allowed.length) {
      return false;
    }
    for (let i = 0; i < allowed.length; i++) {
      if (!set.has(allowed[i])) {
        return false;
      }
    }
    return true;
  }
}
