export interface PlatformInfo {
  id: string;
  name: string;
  shortName: string;
  mediaName: string;
}

export const ALL_PLATFORMS: PlatformInfo[] = [
  { id: 'bilibili', name: '哔哩哔哩', shortName: 'B站', mediaName: 'bilibili' },
  { id: 'douyu', name: '斗鱼', shortName: '斗鱼', mediaName: 'douyu' },
  { id: 'huya', name: '虎牙', shortName: '虎牙', mediaName: 'huya' },
  { id: 'douyin', name: '抖音', shortName: '抖音', mediaName: 'douyin' },
];

export const DEFAULT_SITE_ORDER: string[] = ['bilibili', 'douyu', 'huya', 'douyin'];
export const DEFAULT_HOME_ORDER: string[] = ['recommend', 'follow', 'category', 'user'];

export function getPlatformInfo(id: string): PlatformInfo | undefined {
  for (let i = 0; i < ALL_PLATFORMS.length; i++) {
    if (ALL_PLATFORMS[i].id === id) {
      return ALL_PLATFORMS[i];
    }
  }
  return undefined;
}

export function withAlpha(hex6: string, alphaHex: string): string {
  const clean = hex6.startsWith('#') ? hex6.substring(1) : hex6;
  if (clean.length === 6) {
    return `#${alphaHex}${clean}`;
  }
  return hex6;
}

export function platformMediaRes(site: string): Resource {
  switch (site) {
    case 'douyu':
      return $r('app.media.douyu');
    case 'huya':
      return $r('app.media.huya');
    case 'douyin':
      return $r('app.media.douyin');
    default:
      return $r('app.media.bilibili');
  }
}

export function getHomePageLabel(id: string): string {
  switch (id) {
    case 'recommend':
      return '首页';
    case 'follow':
      return '关注';
    case 'category':
      return '分类';
    case 'user':
      return '我的';
    default:
      return id;
  }
}

export interface RoomInfo {
  site: string;
  id: string;
  title: string;
  anchor: string;
  cover: string;
  avatar: string;
  online: number;
  live: boolean;
}

export interface CardCoverRef {
  handle: number;
  cacheKey: string;
}

export interface RoomPage {
  rooms: RoomInfo[];
  hasMore: boolean;
  covers?: Map<string, CardCoverRef>;
}

export interface CategoryInfo {
  id: string;
  parentId: string;
  name: string;
  parentName: string;
  icon: string;
}

export interface QualityInfo {
  id: string;
  label: string;
}

export interface SourceInfo {
  label: string;
  hls: boolean;
}

export interface RoomEntry {
  room: RoomInfo;
  qualities: QualityInfo[];
  sources: SourceInfo[];
  ticket: number;
}

export interface FollowStatus {
  live: boolean;
  startedAt: number | null;
  title?: string | null;
  cover?: string | null;
  online?: number | null;
  coverRef?: CardCoverRef | null;
}

export interface WatchInfo {
  room: RoomInfo;
  watchedAt: string;
}

export interface WatchPage {
  records: WatchInfo[];
  hasMore: boolean;
}

export interface FollowTag {
  id: string;
  name: string;
  members: string[];
}

export interface ChatImageSpan {
  startUtf16: number;
  endUtf16: number;
  image: number;
}

export interface ChatDecoration {
  index: number;
  blockable: boolean;
  spans: ChatImageSpan[];
}

export interface ChatImageData {
  id: number;
  width: number;
  height: number;
  rgbaBase64: string;
}

export interface ChatItem {
  text: string;
  color: number;
  placement: string;
  blockable?: boolean;
  spans?: ChatImageSpan[];
}

export interface ChatDetailRow {
  kind: string;
  index?: number;
  user: string;
  messageId?: string | null;
  text?: string;
  price?: number;
  priceLabel?: string | null;
  placeholder?: boolean;
  displayFrom?: number;
  startTime?: number;
  endTime?: number | null;
  color?: number;
  bottomColor?: number;
}

export interface ChatUpdate {
  items: ChatItem[];
  dropped: number;
  reconnecting: boolean;
  revision: number;
  rows: ChatDetailRow[];
  decorations?: ChatDecoration[];
  images?: ChatImageData[];
}

export interface OverlayMotion {
  index: number;
  fromX: number;
  toX: number;
  centerY: number;
  durationMs: number;
}

export interface OverlayFrame {
  added: OverlayMotion[];
  received: number;
  blocked: number;
  invalid: number;
  expired: number;
  limited: number;
  displayed: number;
}

export interface QrMatrix {
  side: number;
  modules: number[];
}

export interface QrLoginData {
  session: number;
  side: number;
  modules: number[];
}

export interface AccountSnapshot {
  site: string;
  displayName: string | null;
  userId: string | null;
  visitorOnly: boolean;
  state: string;
  verifiedAt: number;
}

export interface WebLoginConfig {
  site: string;
  userAgent: string | null;
  loginUrl: string;
  qrLoginUrl: string;
  allowedHosts: string[];
  cookieUrls: string[];
  requiredCookies: string[];
  nativeQr: boolean;
}

export interface ImportSummary {
  collection: string;
  sourceIp: string | null;
  requestedOverlay: boolean;
  overlayRemovals: number | null;
  tagCount: number | null;
  added: number;
  conflicts: number;
  skipped: number;
  duplicates: number;
  unchanged: number;
  invalid: number;
  unsupported: number;
  localTimes: number;
  normalized: number;
  reviewRows: number[];
  mergeUpdates: number;
  canMerge: boolean;
  hasMergeChanges: boolean;
  hasOverlayChanges: boolean;
  plan: number;
}

export interface SyncScope {
  favorites: boolean;
  history: boolean;
  keywords: boolean;
}

export interface SyncReport {
  localAdded: number;
  localUpdated: number;
  localRemoved: number;
  remoteAdded: number;
  remoteUpdated: number;
  remoteRemoved: number;
  localChanged: boolean;
  remoteChanged: boolean;
  summary: string;
}

export interface LanStatus {
  receiving: boolean;
  discovering: boolean;
  devices: number;
  pending: number;
  addresses: string[];
}

export interface LanDeviceInfo {
  id: string;
  name: string;
  platform: string;
  address: string;
  version: string;
}

export interface LanPeerInfo {
  handle: number;
  label: string;
  supportsV2: boolean;
  info: LanDeviceInfo;
}

export interface LanPendingInfo {
  sourceIp: string;
  kindLabel: string;
  overlay: boolean;
  count: number;
}

export interface LanSyncedEvent {
  sourceIp: string;
  deviceName: string;
  report: SyncReport;
}

export interface LanApprovalInfo {
  sourceIp: string;
  deviceName: string;
  mode: string;
  scope: SyncScope;
}

export interface LanIncomingV3 {
  kind: string;
  summary?: ImportSummary;
  site?: string;
  sourceIp?: string;
  account?: number;
  url?: string;
  username?: string;
  isPlainHttp?: boolean;
  config?: number;
}

export interface PendingLanAccountInfo {
  pending: number;
  site: string;
  sourceIp: string;
  displayName: string;
}

export interface DavAddressInfo {
  normalizedUrl: string;
  isPlainHttp: boolean;
  isArchive: boolean;
}

export interface DavSyncResult {
  kind: string;
  report?: SyncReport;
  note?: string;
}

export interface DavReview {
  note: string;
  confirmation: string | null;
  choices: string[];
  canSave: boolean;
  plan: number;
}

export interface AppUpdateStatus {
  status: string;
  version?: string;
  versionCode?: number;
  notes?: string;
  page?: string;
}

export interface ColorSwatch {
  hex: number;
  cssColor: string;
  label: string;
}

export const COLOR_SWATCHES: ColorSwatch[] = [
  { hex: 0xffef5350, cssColor: '#EF5350', label: '红色' },
  { hex: 0xff3498db, cssColor: '#3498DB', label: '蓝色' },
  { hex: 0xfff06292, cssColor: '#F06292', label: '粉色' },
  { hex: 0xff9575cd, cssColor: '#9575CD', label: '紫色' },
  { hex: 0xff26c6da, cssColor: '#26C6DA', label: '青色' },
  { hex: 0xff26a69a, cssColor: '#26A69A', label: '青绿' },
  { hex: 0xfffff176, cssColor: '#FFF176', label: '黄色' },
  { hex: 0xffff9800, cssColor: '#FF9800', label: '橙色' },
];

export function cssColorFromHex(hex: number): string {
  for (let i = 0; i < COLOR_SWATCHES.length; i++) {
    if (COLOR_SWATCHES[i].hex === hex) {
      return COLOR_SWATCHES[i].cssColor;
    }
  }
  return '#3498DB';
}

export function argbToCssHex(argb: number): string {
  const u = argb >>> 0;
  const rgb = (u & 0x00ffffff).toString(16).padStart(6, '0');
  return '#' + rgb;
}

export interface BufferProfileConfig {
  id: string;
  label: string;
  targetBufferMs: number;
  resumeBufferMs: number;
  catchUpStartMs: number;
  catchUpStopMs: number;
  maxDropAheadMs: number;
}

export const BUFFER_PROFILES: BufferProfileConfig[] = [
  {
    id: 'lowLatency',
    label: '低延迟',
    targetBufferMs: 250,
    resumeBufferMs: 300,
    catchUpStartMs: 1100,
    catchUpStopMs: 450,
    maxDropAheadMs: 2400,
  },
  {
    id: 'balanced',
    label: '均衡',
    targetBufferMs: 600,
    resumeBufferMs: 650,
    catchUpStartMs: 1800,
    catchUpStopMs: 900,
    maxDropAheadMs: 4000,
  },
  {
    id: 'stable',
    label: '流畅优先',
    targetBufferMs: 1500,
    resumeBufferMs: 1500,
    catchUpStartMs: 3000,
    catchUpStopMs: 1800,
    maxDropAheadMs: 7000,
  },
];

export function getBufferProfile(id: string): BufferProfileConfig {
  for (let i = 0; i < BUFFER_PROFILES.length; i++) {
    if (BUFFER_PROFILES[i].id === id) {
      return BUFFER_PROFILES[i];
    }
  }
  return BUFFER_PROFILES[1];
}

export const VIDEO_SCALES: string[] = ['fit', 'stretch', 'fill', 'wide', 'classic'];

export function videoScaleLabel(id: string): string {
  switch (id) {
    case 'fit':
      return '适应';
    case 'stretch':
      return '拉伸';
    case 'fill':
      return '铺满';
    case 'wide':
      return '16:9';
    case 'classic':
      return '4:3';
    default:
      return '适应';
  }
}

export function videoScaleIndex(id: string): number {
  const idx = VIDEO_SCALES.indexOf(id);
  return idx >= 0 ? idx : 0;
}

export const STARTING_QUALITIES: string[] = ['low', 'medium', 'high'];

export function qualityLevelLabel(id: string): string {
  switch (id) {
    case 'low':
      return '最低';
    case 'medium':
      return '中等';
    case 'high':
      return '最高';
    default:
      return '中等';
  }
}

export function qualityLevelIndex(id: string): number {
  const idx = STARTING_QUALITIES.indexOf(id);
  return idx >= 0 ? idx : 1;
}

export function themeModeLabel(mode: number): string {
  switch (mode) {
    case 1:
      return '浅色模式';
    case 2:
      return '深色模式';
    default:
      return '跟随系统';
  }
}

export function audienceLabel(value: number): string {
  if (value >= 100000000) {
    const whole = Math.floor(value / 100000000);
    const tenth = Math.floor((value % 100000000) / 10000000);
    return tenth === 0 ? `${whole}亿` : `${whole}.${tenth}亿`;
  }
  if (value >= 10000) {
    const whole = Math.floor(value / 10000);
    const tenth = Math.floor((value % 10000) / 1000);
    return tenth === 0 ? `${whole}万` : `${whole}.${tenth}万`;
  }
  return value > 0 ? `${value}` : '';
}

export function liveDurationLabel(startedAt: number | null, nowSec: number): string | null {
  if (startedAt === null || startedAt <= 0 || startedAt > nowSec) {
    return null;
  }
  const minutes = Math.floor((nowSec - startedAt) / 60);
  if (minutes === 0) {
    return '开播了不足1分钟';
  }
  if (minutes >= 60) {
    const h = Math.floor(minutes / 60);
    const m = minutes % 60;
    return m === 0 ? `开播了${h}小时` : `开播了${h}小时${m}分钟`;
  }
  return `开播了${minutes}分钟`;
}

export function elapsedClock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600).toString().padStart(2, '0');
  const m = Math.floor((s % 3600) / 60).toString().padStart(2, '0');
  const sec = (s % 60).toString().padStart(2, '0');
  return `${h}:${m}:${sec}`;
}

export function historyTimeLabel(watchedAt: string): string {
  const now = new Date();
  const y = now.getFullYear().toString();
  const m = (now.getMonth() + 1).toString().padStart(2, '0');
  const d = now.getDate().toString().padStart(2, '0');
  const today = `${y}-${m}-${d}`;
  const normalized = watchedAt.replace('T', ' ').substring(0, 16);
  if (normalized.startsWith(today) && normalized.length >= 16) {
    return normalized.substring(11);
  }
  if (normalized.startsWith(y + '-') && normalized.length >= 10) {
    return normalized.substring(5);
  }
  return normalized;
}

export function sanitizeCoverUrl(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 2048) {
    return '';
  }
  const normalized = trimmed.startsWith('//') ? 'https:' + trimmed : trimmed;
  if (normalized.startsWith('https://') || normalized.startsWith('http://')) {
    return normalized;
  }
  return '';
}

export function validRoomId(id: string): boolean {
  if (id.length < 1 || id.length > 64) {
    return false;
  }
  let hasAlnum = false;
  for (let i = 0; i < id.length; i++) {
    const code = id.charCodeAt(i);
    const isNum = code >= 48 && code <= 57;
    const isUpper = code >= 65 && code <= 90;
    const isLower = code >= 97 && code <= 122;
    const isSep = code === 95 || code === 45;
    if (!isNum && !isUpper && !isLower && !isSep) {
      return false;
    }
    if (!isSep) {
      hasAlnum = true;
    }
  }
  return hasAlnum;
}

export function roomWebUrl(site: string, id: string): string | null {
  if (!validRoomId(id)) {
    return null;
  }
  let host = '';
  switch (site) {
    case 'bilibili':
      host = 'live.bilibili.com';
      break;
    case 'douyu':
      host = 'www.douyu.com';
      break;
    case 'huya':
      host = 'www.huya.com';
      break;
    case 'douyin':
      host = 'live.douyin.com';
      break;
    default:
      return null;
  }
  return `https://${host}/${id}`;
}

export function parseLanAddress(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 128) {
    return null;
  }
  let candidate = trimmed.split(';')[0].trim();
  const schemeIdx = candidate.indexOf('://');
  if (schemeIdx >= 0) {
    candidate = candidate.substring(schemeIdx + 3);
  }
  const slashIdx = candidate.indexOf('/');
  if (slashIdx >= 0) {
    candidate = candidate.substring(0, slashIdx);
  }
  const colonIdx = candidate.indexOf(':');
  if (colonIdx >= 0) {
    candidate = candidate.substring(0, colonIdx);
  }
  const parts = candidate.split('.');
  if (parts.length !== 4) {
    return null;
  }
  const octets: number[] = [];
  for (let i = 0; i < 4; i++) {
    const p = parts[i];
    if (p.length === 0 || p.length > 3) {
      return null;
    }
    if (p.length > 1 && p.startsWith('0')) {
      return null;
    }
    let val = 0;
    for (let j = 0; j < p.length; j++) {
      const c = p.charCodeAt(j);
      if (c < 48 || c > 57) {
        return null;
      }
      val = val * 10 + (c - 48);
    }
    if (val > 255) {
      return null;
    }
    octets.push(val);
  }
  if (octets[0] === 0 || octets[0] === 127 || octets[0] >= 224) {
    return null;
  }
  const isPrivate =
    octets[0] === 10 ||
    (octets[0] === 172 && octets[1] >= 16 && octets[1] <= 31) ||
    (octets[0] === 192 && octets[1] === 168) ||
    (octets[0] === 169 && octets[1] === 254);
  if (!isPrivate) {
    return null;
  }
  return `${octets[0]}.${octets[1]}.${octets[2]}.${octets[3]}`;
}

export function matchesRoomSearch(room: RoomInfo, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) {
    return true;
  }
  const info = getPlatformInfo(room.site);
  const siteName = info !== undefined ? info.name.toLowerCase() : room.site.toLowerCase();
  return (
    room.anchor.toLowerCase().includes(needle) ||
    room.title.toLowerCase().includes(needle) ||
    room.id.toLowerCase().includes(needle) ||
    siteName.includes(needle)
  );
}

export function chooseStartingQuality(
  site: string,
  level: string,
  qualityIds: string[],
  lowerLookup: (s: string, cur: string, list: string[]) => string | null
): string | null {
  if (qualityIds.length < 2 || qualityIds.length > 32) {
    return null;
  }
  const lowerMap = new Map<string, string>();
  const referenced = new Set<string>();
  for (let i = 0; i < qualityIds.length; i++) {
    const id = qualityIds[i];
    const next = lowerLookup(site, id, qualityIds);
    if (next !== null) {
      lowerMap.set(id, next);
      referenced.add(next);
    }
  }
  let highest: string | null = null;
  let topCount = 0;
  for (let i = 0; i < qualityIds.length; i++) {
    if (!referenced.has(qualityIds[i])) {
      highest = qualityIds[i];
      topCount++;
    }
  }
  if (topCount !== 1 || highest === null) {
    return null;
  }
  const ordered: string[] = [];
  let current: string | undefined = highest;
  while (current !== undefined && ordered.length < qualityIds.length) {
    if (ordered.indexOf(current) >= 0) {
      return null;
    }
    ordered.push(current);
    current = lowerMap.get(current);
  }
  if (ordered.length !== qualityIds.length) {
    return null;
  }
  if (level === 'high') {
    return ordered[0];
  }
  if (level === 'low') {
    return ordered[ordered.length - 1];
  }
  return ordered[Math.floor(ordered.length / 2)];
}

export function collectionLabel(collection: string): string {
  switch (collection) {
    case 'favorites':
      return '关注列表';
    case 'history':
      return '观看记录';
    case 'keywords':
      return '弹幕屏蔽词';
    case 'tags':
      return '关注分组';
    default:
      return collection;
  }
}

export function errorLabel(code: string): string {
  switch (code) {
    case 'Cancelled':
      return '操作已取消';
    case 'InvalidInput':
      return '参数或输入格式无效';
    case 'NotFound':
      return '未找到对应内容';
    case 'Offline':
      return '当前未开播';
    case 'Forbidden':
      return '站点拒绝访问，请稍后重试或登录账号';
    case 'VerificationRequired':
      return '站点要求人机验证，请稍后重试';
    case 'Expired':
      return '链接或操作已过期，请刷新重试';
    case 'Unsupported':
      return '当前内容或线路暂不支持';
    case 'RateLimited':
      return '请求过于频繁，请稍后再试';
    case 'Timeout':
      return '网络超时，请检查连接后重试';
    case 'Network':
      return '网络连接失败，请检查网络';
    case 'Malformed':
      return '数据格式异常';
    case 'Storage':
      return '本机存储访问失败';
    default:
      return code.length > 0 ? code : '发生未知错误';
  }
}

export function copySensitiveText(text: string): boolean {
  try {
    const pasteboard = _pasteboardRef;
    if (pasteboard !== null) {
      pasteboard(text);
      return true;
    }
    return false;
  } catch {
    return false;
  }
}

let _pasteboardRef: ((text: string) => void) | null = null;
export function registerClipboardWriter(writer: (text: string) => void): void {
  _pasteboardRef = writer;
}

let _backHandlerRef: (() => boolean) | null = null;
export function registerBackHandler(handler: (() => boolean) | null): void {
  _backHandlerRef = handler;
}

export function invokeBackHandler(): boolean {
  if (_backHandlerRef !== null) {
    return _backHandlerRef();
  }
  return false;
}

let _roomBackHandlerRef: (() => boolean) | null = null;
export function registerRoomBackHandler(handler: (() => boolean) | null): void {
  _roomBackHandlerRef = handler;
}

export function invokeRoomBackHandler(): boolean {
  if (_roomBackHandlerRef !== null) {
    return _roomBackHandlerRef();
  }
  return false;
}
