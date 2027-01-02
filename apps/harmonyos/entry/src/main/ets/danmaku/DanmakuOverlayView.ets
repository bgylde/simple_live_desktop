import { displaySync } from '@kit.ArkGraphics2D';
import { display, window } from '@kit.ArkUI';
import { util } from '@kit.ArkTS';
import { image } from '@kit.ImageKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { ChatImageData, ChatImageSpan, ChatItem, argbToCssHex } from '../core/AppModels';
import { DanmakuSettings } from '../core/AppSettings';
import { NativeBridge } from '../core/NativeBridge';

const MAX_EMOTE_CACHE = 96;

export interface CachedEmote {
  pixelMap: image.PixelMap;
  width: number;
  height: number;
}

export class EmotePixelCache {
  private entries: Map<number, CachedEmote> = new Map();
  private order: number[] = [];
  private helper: util.Base64Helper = new util.Base64Helper();

  public get(id: number): CachedEmote | undefined {
    return this.entries.get(id);
  }

  public async ingest(images?: ChatImageData[]): Promise<void> {
    if (images === undefined || images.length === 0) {
      return;
    }
    for (let i = 0; i < images.length; i++) {
      const img = images[i];
      if (this.entries.has(img.id) || img.width <= 0 || img.height <= 0 || img.rgbaBase64.length === 0) {
        continue;
      }
      try {
        const bytes = this.helper.decodeSync(img.rgbaBase64);
        const expected = img.width * img.height * 4;
        if (bytes.byteLength < expected) {
          continue;
        }
        const buf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + expected);
        const pm = await image.createPixelMap(buf, {
          size: { width: img.width, height: img.height },
          pixelFormat: image.PixelMapFormat.RGBA_8888,
          editable: false,
        });
        this.put(img.id, { pixelMap: pm, width: img.width, height: img.height });
      } catch {
        // 表情解码失败时自动回退至纯文字渲染。
      }
    }
  }

  private put(id: number, entry: CachedEmote): void {
    if (this.entries.size >= MAX_EMOTE_CACHE) {
      const oldest = this.order.shift();
      if (oldest !== undefined) {
        const prev = this.entries.get(oldest);
        this.entries.delete(oldest);
        try {
          prev?.pixelMap.release();
        } catch {
          // ignore
        }
      }
    }
    this.entries.set(id, entry);
    this.order.push(id);
  }

  public clear(): void {
    this.entries.forEach((entry: CachedEmote) => {
      try {
        entry.pixelMap.release();
      } catch {
        // ignore
      }
    });
    this.entries.clear();
    this.order = [];
  }
}

export interface DanmakuSegment {
  text?: string;
  emote?: CachedEmote;
  width: number;
}

// Rust 每批最多接收 64 条。分摊文字测量开销，给同帧的绘制和界面交互留出时间。
const LAYOUT_BATCH = 12;

export class DanmakuFeed {
  private items: ChatItem[] = [];
  private sampleStartNs: number = -1;
  private sampleCount: number = 0;
  public frameInfo: string = '';

  // 由播放器的低频诊断事件读取，帧回调不修改 ArkUI 响应式状态。
  public recordFrame(timestampNs: number, hz: number): void {
    if (this.sampleStartNs < 0) {
      this.sampleStartNs = timestampNs;
      return;
    }
    this.sampleCount++;
    const elapsedNs = timestampNs - this.sampleStartNs;
    if (elapsedNs >= 1000000000) {
      const fps = this.sampleCount * 1000000000 / elapsedNs;
      this.frameInfo = `弹幕 ${fps.toFixed(1)} FPS` + (hz > 0 ? ` · 屏幕 ${hz} Hz` : '');
      this.sampleCount = 0;
      this.sampleStartNs = timestampNs;
    }
  }

  public resetFrames(): void {
    this.sampleStartNs = -1;
    this.sampleCount = 0;
    this.frameInfo = '';
  }

  public push(batch: ChatItem[]): void {
    for (let i = 0; i < batch.length; i++) {
      this.items.push(batch[i]);
    }
    if (this.items.length > 512) {
      this.items.splice(0, this.items.length - 512);
    }
  }

  public hasPending(): boolean {
    return this.items.length > 0;
  }

  public takeBatch(): ChatItem[] {
    if (this.items.length > LAYOUT_BATCH) {
      return this.items.splice(0, LAYOUT_BATCH);
    }
    const out = this.items;
    this.items = [];
    return out;
  }

  public clear(): void {
    this.items = [];
  }
}

interface ActiveDanmaku {
  text: string;
  color: string;
  fromX: number;
  velocity: number;
  centerY: number;
  startMs: number;
  durationMs: number;
  segments?: DanmakuSegment[];
}

// 排版与绘制共用同一条时间轴。帧时间单位为纳秒，只有跨桥时才取整到毫秒。
class DanmakuClock {
  private previousNs: number = -1;
  private elapsedMs: number = 0;

  public advance(timestampNs: number, speed: number): number {
    if (this.previousNs >= 0) {
      const deltaMs = Math.max(0, timestampNs - this.previousNs) / 1000000;
      this.elapsedMs += deltaMs * (speed / 100);
    }
    this.previousNs = timestampNs;
    return this.elapsedMs;
  }

  public suspend(): void {
    this.previousNs = -1;
  }
}

@Component
export struct DanmakuOverlayView {
  @Prop @Watch('onSettingsChanged') enabledFlag: boolean = true;
  @Prop @Watch('onSettingsChanged') settingsVersion: number = 0;
  @Prop @Watch('onBatchChanged') batchVersion: number = 0;
  @Prop @Watch('onPausedChanged') paused: boolean = false;
  @Prop @Watch('onDiagnosticsChanged') diagnosticsOn: boolean = false;

  public feed: DanmakuFeed = new DanmakuFeed();
  public emoteCache: EmotePixelCache | null = null;
  public blockedWords: string[] = [];
  public config: DanmakuSettings = {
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

  private canvasCtx: CanvasRenderingContext2D = new CanvasRenderingContext2D(new RenderingContextSettings(true));
  private syncTimer: displaySync.DisplaySync | null = null;
  private layoutHandle: number = 0;
  private batchId: number = 0;
  private viewWidth: number = 0;
  private viewHeight: number = 0;
  private active: ActiveDanmaku[] = [];
  private clock: DanmakuClock = new DanmakuClock();
  private textWidths: Map<string, number> = new Map();
  private hostWindow: window.Window | undefined = undefined;
  private refreshRate: number = 0;
  private onDisplayChange: (id: number) => void = (_id: number): void => {
    this.updateFrameRate();
  };
  private lastSubmittedVersion: number = 0;

  aboutToAppear(): void {
    this.hostWindow = AppStorage.get<window.Window>('sl_window');
    try {
      display.on('change', this.onDisplayChange);
      if (deviceInfo.sdkApiVersion >= 14) {
        this.hostWindow?.on('displayIdChange', this.onDisplayChange);
      }
    } catch {
      // 不支持屏幕切换通知的设备仍可在启动帧同步时读取刷新率。
    }
  }

  aboutToDisappear(): void {
    this.stopDisplaySync();
    try {
      display.off('change', this.onDisplayChange);
      if (deviceInfo.sdkApiVersion >= 14) {
        this.hostWindow?.off('displayIdChange', this.onDisplayChange);
      }
    } catch {
      // 窗口可能已经释放。
    }
    this.feed.clear();
    if (this.layoutHandle > 0) {
      NativeBridge.releaseHandle(this.layoutHandle);
      this.layoutHandle = 0;
    }
  }

  private onSettingsChanged(): void {
    this.feed.clear();
    this.stopDisplaySync();
    if (!this.enabledFlag) {
      this.active = [];
      this.clearCanvas();
      return;
    }
    this.recreateLayout();
  }

  private onPausedChanged(): void {
    if (this.paused) {
      this.feed.clear();
      this.stopDisplaySync();
    } else if (this.enabledFlag) {
      this.startDisplaySync();
    }
  }

  private onDiagnosticsChanged(): void {
    this.feed.resetFrames();
  }

  private onBatchChanged(): void {
    if (!this.enabledFlag || this.batchVersion === this.lastSubmittedVersion) {
      return;
    }
    this.lastSubmittedVersion = this.batchVersion;
    if (this.paused) {
      this.feed.clear();
      return;
    }
    if (this.layoutHandle <= 0) {
      this.recreateLayout();
    }
    this.startDisplaySync();
  }

  private buildSegments(text: string, spans?: ChatImageSpan[]): DanmakuSegment[] | undefined {
    if (this.config.blockEmotes || spans === undefined || spans.length === 0 || this.emoteCache === null) {
      return undefined;
    }
    const sorted = spans.slice().sort((a: ChatImageSpan, b: ChatImageSpan) => a.startUtf16 - b.startUtf16);
    const segments: DanmakuSegment[] = [];
    let cursor = 0;
    let hasEmote = false;
    const emoteH = this.config.size * 1.25;
    for (let i = 0; i < sorted.length; i++) {
      const sp = sorted[i];
      if (sp.startUtf16 < cursor || sp.endUtf16 > text.length || sp.endUtf16 <= sp.startUtf16) {
        continue;
      }
      if (sp.startUtf16 > cursor) {
        const part = text.substring(cursor, sp.startUtf16);
        segments.push({ text: part, width: this.canvasCtx.measureText(part).width });
      }
      const cached = this.emoteCache.get(sp.image);
      if (cached !== undefined) {
        hasEmote = true;
        const w = Math.max(emoteH * 0.5, emoteH * (cached.width / Math.max(1, cached.height)));
        segments.push({ emote: cached, width: w });
      } else {
        const fallback = text.substring(sp.startUtf16, sp.endUtf16);
        segments.push({ text: fallback, width: this.canvasCtx.measureText(fallback).width });
      }
      cursor = sp.endUtf16;
    }
    if (!hasEmote) {
      return undefined;
    }
    if (cursor < text.length) {
      const tail = text.substring(cursor);
      segments.push({ text: tail, width: this.canvasCtx.measureText(tail).width });
    }
    return segments;
  }

  private placeBatch(now: number): void {
    const rawItems = this.feed.takeBatch();
    const items = this.config.blockEmotes
      ? rawItems.filter((it: ChatItem) => it.blockable !== true)
      : rawItems;
    if (items.length === 0) {
      return;
    }
    try {
      this.batchId++;
      const bid = this.batchId;
      const t = Math.floor(now);
      const needed = NativeBridge.overlayPrepare(this.layoutHandle, bid, t, items);
      const widths: number[] = [];
      const segsMap: Map<number, DanmakuSegment[]> = new Map();
      for (let i = 0; i < items.length; i++) {
        widths.push(0);
      }
      for (let i = 0; i < needed.length; i++) {
        const idx = needed[i];
        if (idx >= 0 && idx < items.length) {
          const segs = this.buildSegments(items[idx].text, items[idx].spans);
          if (segs !== undefined) {
            segsMap.set(idx, segs);
            let total = 6;
            for (let s = 0; s < segs.length; s++) {
              total += segs[s].width;
            }
            widths[idx] = Math.max(12, total);
          } else {
            const text = items[idx].text;
            let width = this.textWidths.get(text);
            if (width === undefined) {
              width = Math.max(12, this.canvasCtx.measureText(text).width + 6);
              if (this.textWidths.size >= 256) {
                this.textWidths.clear();
              }
              this.textWidths.set(text, width);
            }
            widths[idx] = width;
          }
        }
      }
      const frame = NativeBridge.overlayPlace(this.layoutHandle, bid, t, widths);
      for (let i = 0; i < frame.added.length; i++) {
        const m = frame.added[i];
        const src = items[m.index];
        if (src === undefined) {
          continue;
        }
        const duration = Math.max(1, m.durationMs);
        this.active.push({
          text: src.text,
          color: this.config.color ? argbToCssHex(src.color) : '#FFFFFF',
          fromX: m.fromX,
          velocity: src.placement === 'scroll' ? (m.toX - m.fromX) / duration : 0,
          centerY: m.centerY + this.config.topMargin,
          startMs: now,
          durationMs: duration,
          segments: segsMap.get(m.index),
        });
      }
      if (this.active.length > 260) {
        this.active.splice(0, this.active.length - 260);
      }
    } catch {
      // 跳过无效批次。
    }
  }

  private recreateLayout(): void {
    this.stopDisplaySync();
    this.active = [];
    this.textWidths.clear();
    this.clearCanvas();
    if (this.layoutHandle > 0) {
      NativeBridge.releaseHandle(this.layoutHandle);
      this.layoutHandle = 0;
    }
    if (this.viewWidth < 16 || this.viewHeight < 16) {
      return;
    }
    const usableH = Math.max(16, this.viewHeight - this.config.topMargin - this.config.bottomMargin);
    try {
      this.layoutHandle = NativeBridge.overlayCreate(
        this.viewWidth,
        usableH,
        this.config.size,
        this.config.area,
        this.blockedWords,
        this.config.patterns
      );
      this.batchId = 0;
      this.clock = new DanmakuClock();
      this.configureCanvas();
      this.startDisplaySync();
    } catch {
      this.layoutHandle = 0;
    }
  }

  private configureCanvas(): void {
    const weight = Math.max(100, Math.min(900, this.config.fontWeight * 100));
    const ctx = this.canvasCtx;
    ctx.globalAlpha = Math.max(0.1, Math.min(1.0, this.config.opacity / 100.0));
    ctx.font = `${weight} ${this.config.size}vp sans-serif`;
    ctx.textBaseline = 'middle';
    ctx.lineWidth = 2.2;
    ctx.strokeStyle = 'rgba(0,0,0,0.68)';
  }

  private updateFrameRate(): void {
    const ds = this.syncTimer;
    if (ds === null) {
      return;
    }
    try {
      const id = this.hostWindow?.getWindowProperties().displayId;
      const screen = id === undefined ? display.getDefaultDisplaySync() : display.getDisplayByIdSync(id);
      const hz = Math.round(screen.refreshRate);
      if (Number.isFinite(hz) && hz > 0 && hz !== this.refreshRate) {
        // 老版本同步过来的 fps 不再限制当前屏幕，系统仍可按功耗策略调整实际频率。
        ds.setExpectedFrameRateRange({ min: 0, expected: hz, max: hz });
        this.refreshRate = hz;
        this.feed.resetFrames();
      }
    } catch {
      // 部分系统不允许指定帧率，保留系统默认的帧同步回调。
    }
  }

  private startDisplaySync(): void {
    if (this.syncTimer !== null || this.layoutHandle <= 0 || !this.enabledFlag || this.paused ||
      (this.active.length === 0 && !this.feed.hasPending())) {
      return;
    }
    try {
      const ds = displaySync.create();
      this.syncTimer = ds;
      this.updateFrameRate();
      ds.on('frame', (tick: displaySync.IntervalInfo) => {
        if (this.syncTimer !== ds) {
          return;
        }
        this.renderFrame(tick.timestamp);
      });
      ds.start();
    } catch {
      this.stopDisplaySync();
    }
  }

  private stopDisplaySync(): void {
    const ds = this.syncTimer;
    if (ds !== null) {
      this.syncTimer = null;
      this.refreshRate = 0;
      this.clock.suspend();
      this.feed.resetFrames();
      try {
        ds.stop();
        ds.off('frame');
      } catch {
        // ignore
      }
    }
  }

  private clearCanvas(): void {
    if (this.viewWidth > 0 && this.viewHeight > 0) {
      this.canvasCtx.clearRect(0, 0, this.viewWidth, this.viewHeight);
    }
  }

  private renderFrame(timestampNs: number): void {
    if (!this.enabledFlag || this.paused || this.viewWidth <= 0 || this.viewHeight <= 0) {
      return;
    }
    const now = this.clock.advance(timestampNs, this.config.speed);
    // 一帧至多排一批，避免突发消息长时间占用界面线程。
    if (this.feed.hasPending()) {
      this.placeBatch(now);
    }
    const ctx = this.canvasCtx;
    ctx.clearRect(0, 0, this.viewWidth, this.viewHeight);

    let alive = 0;
    let fill = '';
    for (let i = 0; i < this.active.length; i++) {
      const d = this.active[i];
      const elapsed = now - d.startMs;
      if (elapsed >= d.durationMs) {
        continue;
      }
      const x = d.fromX + d.velocity * elapsed;
      if (fill !== d.color) {
        fill = d.color;
        ctx.fillStyle = fill;
      }
      if (d.segments !== undefined) {
        let curX = x;
        const emoteH = this.config.size * 1.25;
        for (let s = 0; s < d.segments.length; s++) {
          const seg = d.segments[s];
          if (seg.emote !== undefined) {
            ctx.drawImage(seg.emote.pixelMap, curX, d.centerY - emoteH / 2, seg.width, emoteH);
          } else if (seg.text !== undefined) {
            ctx.strokeText(seg.text, curX, d.centerY);
            ctx.fillText(seg.text, curX, d.centerY);
          }
          curX += seg.width;
        }
      } else {
        ctx.strokeText(d.text, x, d.centerY);
        ctx.fillText(d.text, x, d.centerY);
      }
      this.active[alive++] = d;
    }
    this.active.length = alive;
    if (this.diagnosticsOn && alive > 0) {
      this.feed.recordFrame(timestampNs, this.refreshRate);
    }
    if (alive === 0 && !this.feed.hasPending()) {
      this.stopDisplaySync();
    }
  }

  build() {
    Canvas(this.canvasCtx)
      .width('100%')
      .height('100%')
      .hitTestBehavior(HitTestMode.None)
      .onReady(() => this.configureCanvas())
      .onAreaChange((_old, area) => {
        const w = Number(area.width);
        const h = Number(area.height);
        if (Math.abs(w - this.viewWidth) > 1 || Math.abs(h - this.viewHeight) > 1) {
          this.viewWidth = w;
          this.viewHeight = h;
          if (this.enabledFlag) {
            this.recreateLayout();
          }
        }
      })
  }
}
