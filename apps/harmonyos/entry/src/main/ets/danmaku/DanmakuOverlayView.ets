import { displaySync } from '@kit.ArkGraphics2D';
import { display, window } from '@kit.ArkUI';
import { deviceInfo } from '@kit.BasicServicesKit';
import { ChatItem, argbToCssHex } from '../core/AppModels';
import { DanmakuSettings } from '../core/AppSettings';
import { NativeBridge } from '../core/NativeBridge';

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
  public blockedWords: string[] = [];
  public config: DanmakuSettings = {
    size: 16,
    speed: 100,
    area: 50,
    opacity: 85,
    fps: 0,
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

  private placeBatch(now: number): void {
    const items = this.feed.takeBatch();
    try {
      this.batchId++;
      const bid = this.batchId;
      const t = Math.floor(now);
      const needed = NativeBridge.overlayPrepare(this.layoutHandle, bid, t, items);
      const widths: number[] = [];
      for (let i = 0; i < items.length; i++) {
        widths.push(0);
      }
      for (let i = 0; i < needed.length; i++) {
        const idx = needed[i];
        if (idx >= 0 && idx < items.length) {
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
      ctx.strokeText(d.text, x, d.centerY);
      if (fill !== d.color) {
        fill = d.color;
        ctx.fillStyle = fill;
      }
      ctx.fillText(d.text, x, d.centerY);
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
