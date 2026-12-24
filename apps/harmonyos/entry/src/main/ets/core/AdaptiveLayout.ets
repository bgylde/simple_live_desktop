import { display, window } from '@kit.ArkUI';
import { deviceInfo } from '@kit.BasicServicesKit';

export type WindowBreakpoint = 'sm' | 'md' | 'lg' | 'xl';

export interface CreaseRect {
  leftVp: number;
  topVp: number;
  widthVp: number;
  heightVp: number;
}

export interface AdaptiveSnapshot {
  widthVp: number;
  heightVp: number;
  breakpoint: WindowBreakpoint;
  isLandscape: boolean;
  isSidebar: boolean;
  isDualPane: boolean;
  is2in1: boolean;
  isFoldable: boolean;
  isHalfFolded: boolean;
  creaseRect: CreaseRect | null;
  gridColumns: number;
  categoryColumns: number;
  safeTopVp: number;
  safeBottomVp: number;
  safeLeftVp: number;
  safeRightVp: number;
}

export class AdaptiveLayout {
  private static instance: AdaptiveLayout | null = null;
  private win: window.Window | null = null;
  private listeners: Array<(snap: AdaptiveSnapshot) => void> = [];
  private snapshot: AdaptiveSnapshot;
  private avoidRefreshTimer: number = -1;

  private constructor() {
    const devType = deviceInfo.deviceType;
    const foldable = this.safeIsFoldable();
    this.snapshot = {
      widthVp: 390,
      heightVp: 844,
      breakpoint: 'sm',
      isLandscape: false,
      isSidebar: false,
      isDualPane: false,
      is2in1: devType === '2in1',
      isFoldable: foldable,
      isHalfFolded: false,
      creaseRect: null,
      gridColumns: 2,
      categoryColumns: 3,
      safeTopVp: 0,
      safeBottomVp: 0,
      safeLeftVp: 0,
      safeRightVp: 0,
    };
  }

  public static shared(): AdaptiveLayout {
    if (AdaptiveLayout.instance === null) {
      AdaptiveLayout.instance = new AdaptiveLayout();
    }
    return AdaptiveLayout.instance;
  }

  public current(): AdaptiveSnapshot {
    return this.snapshot;
  }

  public addListener(fn: (snap: AdaptiveSnapshot) => void): void {
    this.listeners.push(fn);
    fn(this.snapshot);
  }

  public removeListener(fn: (snap: AdaptiveSnapshot) => void): void {
    const idx = this.listeners.indexOf(fn);
    if (idx >= 0) {
      this.listeners.splice(idx, 1);
    }
  }

  public attachWindow(win: window.Window): void {
    this.win = win;
    try {
      if (!this.snapshot.is2in1) {
        win.setWindowLayoutFullScreen(true);
      }
    } catch {
      // ignore on previewer
    }
    try {
      const props = win.getWindowProperties();
      this.refreshAvoidAreas();
      this.updateSize(props.windowRect.width, props.windowRect.height);
    } catch {
      // ignore on previewer
    }

    try {
      win.on('windowSizeChange', (size: window.Size) => {
        this.refreshAvoidAreas();
        this.updateSize(size.width, size.height);
        if (this.avoidRefreshTimer >= 0) {
          clearTimeout(this.avoidRefreshTimer);
        }
        this.avoidRefreshTimer = setTimeout(() => {
          this.avoidRefreshTimer = -1;
          this.refreshAvoidAreas();
          this.publish();
        }, 180);
      });
    } catch {
      // ignore
    }

    try {
      win.on('avoidAreaChange', (data: window.AvoidAreaOptions) => {
        if (
          data.type === window.AvoidAreaType.TYPE_SYSTEM ||
          data.type === window.AvoidAreaType.TYPE_CUTOUT ||
          data.type === window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR
        ) {
          this.refreshAvoidAreas();
          this.publish();
        }
      });
    } catch {
      // ignore
    }

    if (this.snapshot.isFoldable) {
      try {
        this.snapshot.isHalfFolded = display.getFoldStatus() === display.FoldStatus.FOLD_STATUS_HALF_FOLDED;
        display.on('foldStatusChange', (status: display.FoldStatus) => {
          this.snapshot.isHalfFolded = status === display.FoldStatus.FOLD_STATUS_HALF_FOLDED;
          this.refreshCrease();
          this.publish();
        });
        // 2in1 可以报告折叠状态，但不支持订阅折叠显示模式。
        if (!this.snapshot.is2in1) {
          if (canIUse('SystemCapability.Window.SessionManager')) {
            display.on('foldDisplayModeChange', () => {
              this.refreshCrease();
              this.publish();
            });
          }
        }
      } catch {
        // ignore
      }
      this.refreshCrease();
      this.publish();
    }
  }

  public windowBrightness(): number {
    try {
      return this.win?.getWindowProperties().brightness ?? -1;
    } catch {
      return -1;
    }
  }

  public async setWindowBrightness(value: number): Promise<void> {
    try {
      await this.win?.setWindowBrightness(value);
    } catch {
      // 页面退出时窗口可能已销毁。
    }
  }

  public async setFullscreenOrientation(direction: string): Promise<void> {
    if (this.win === null || this.snapshot.is2in1) {
      return;
    }
    if (canIUse('SystemCapability.WindowManager.WindowManager.Core')) {
      try {
        // 退出全屏后恢复窗口的默认旋转策略，避免给横向平板和展开的折叠屏锁定竖屏。
        const target = direction === 'portrait' ? window.Orientation.PORTRAIT :
          direction === 'landscape' ? window.Orientation.USER_ROTATION_LANDSCAPE :
            window.Orientation.AUTO_ROTATION_UNSPECIFIED;
        await this.win.setPreferredOrientation(target);
      } catch {
        // 窗口可能已销毁。
      }
    }
  }

  public async setSystemBarVisible(visible: boolean, keepStatus: boolean = false): Promise<void> {
    if (this.win === null || this.snapshot.is2in1) {
      return;
    }
    if (canIUse('SystemCapability.WindowManager.WindowManager.Core')) {
      try {
        await this.win.setWindowSystemBarEnable(visible ? ['status', 'navigation'] : (keepStatus ? ['status'] : []));
      } catch {
        // 窗口可能已销毁。
      }
    }
  }

  public setKeepScreenOn(keep: boolean): void {
    if (this.win === null) {
      return;
    }
    try {
      this.win.setWindowKeepScreenOn(keep);
    } catch {
      // ignore
    }
  }

  private safeIsFoldable(): boolean {
    try {
      return display.isFoldable();
    } catch {
      return false;
    }
  }

  private density(): number {
    try {
      const d = display.getDefaultDisplaySync();
      return d.densityPixels > 0 ? d.densityPixels : 1;
    } catch {
      return 1;
    }
  }

  private refreshAvoidAreas(): void {
    if (this.win === null) {
      return;
    }
    try {
      const props = this.win.getWindowProperties();
      const winW = props.windowRect.width;
      const winH = props.windowRect.height;
      const density = this.density();
      const sys = this.win.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM);
      const cut = this.win.getWindowAvoidArea(window.AvoidAreaType.TYPE_CUTOUT);
      const nav = this.win.getWindowAvoidArea(window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR);

      const topOf = (a: window.AvoidArea): number => (a.topRect.height > 0 ? Math.max(0, a.topRect.top + a.topRect.height) : 0);
      const bottomOf = (a: window.AvoidArea): number => (a.bottomRect.height > 0 ? Math.max(a.bottomRect.height, winH - a.bottomRect.top) : 0);
      const leftOf = (a: window.AvoidArea): number => (a.leftRect.width > 0 ? Math.max(0, a.leftRect.left + a.leftRect.width) : 0);
      const rightOf = (a: window.AvoidArea): number => (a.rightRect.width > 0 ? Math.max(a.rightRect.width, winW - a.rightRect.left) : 0);

      this.snapshot.safeTopVp = Math.max(0, Math.max(topOf(sys), topOf(cut)) / density);
      this.snapshot.safeBottomVp = Math.max(0, Math.max(bottomOf(nav), bottomOf(cut)) / density);
      this.snapshot.safeLeftVp = Math.max(0, Math.max(leftOf(sys), leftOf(cut), leftOf(nav)) / density);
      this.snapshot.safeRightVp = Math.max(0, Math.max(rightOf(sys), rightOf(cut), rightOf(nav)) / density);
    } catch {
      // ignore on previewer
    }
  }

  private refreshCrease(): void {
    this.snapshot.creaseRect = null;
    if (!this.snapshot.isHalfFolded || this.win === null) {
      return;
    }
    try {
      const d = display.getDefaultDisplaySync();
      const region = deviceInfo.sdkApiVersion >= 20 ? d.getLiveCreaseRegion() : display.getCurrentFoldCreaseRegion();
      if (region.creaseRects.length > 0) {
        const r = region.creaseRects[0];
        const bounds = this.win.getWindowProperties().windowRect;
        const density = d.densityPixels > 0 ? d.densityPixels : 1;
        this.snapshot.creaseRect = {
          leftVp: (r.left - bounds.left) / density,
          topVp: (r.top - bounds.top) / density,
          widthVp: r.width / density,
          heightVp: r.height / density,
        };
      }
    } catch {
      this.snapshot.creaseRect = null;
    }
  }

  private updateSize(widthPx: number, heightPx: number): void {
    const density = this.density();
    const wVp = Math.max(1, widthPx / density);
    const hVp = Math.max(1, heightPx / density);
    let bp: WindowBreakpoint = 'sm';
    if (wVp >= 1280) {
      bp = 'xl';
    } else if (wVp >= 840) {
      bp = 'lg';
    } else if (wVp >= 600) {
      bp = 'md';
    }
    const gridColumns = wVp >= 1400 ? 6 : wVp >= 1100 ? 5 : wVp >= 840 ? 4 : wVp >= 600 ? 3 : 2;
    const categoryColumns = wVp >= 1100 ? 6 : wVp >= 840 ? 5 : wVp >= 600 ? 4 : 3;
    this.snapshot = {
      widthVp: wVp,
      heightVp: hVp,
      breakpoint: bp,
      isLandscape: wVp > hVp,
      isSidebar: bp === 'md' || bp === 'lg' || bp === 'xl',
      isDualPane: bp === 'lg' || bp === 'xl',
      is2in1: this.snapshot.is2in1,
      isFoldable: this.snapshot.isFoldable,
      isHalfFolded: this.snapshot.isHalfFolded,
      creaseRect: this.snapshot.creaseRect,
      gridColumns: gridColumns,
      categoryColumns: categoryColumns,
      safeTopVp: this.snapshot.safeTopVp,
      safeBottomVp: this.snapshot.safeBottomVp,
      safeLeftVp: this.snapshot.safeLeftVp,
      safeRightVp: this.snapshot.safeRightVp,
    };
    if (this.snapshot.isFoldable) {
      this.refreshCrease();
    }
    this.publish();
  }

  private publish(): void {
    const snap = this.snapshot;
    AppStorage.setOrCreate('sl_breakpoint', snap.breakpoint);
    AppStorage.setOrCreate('sl_is_sidebar', snap.isSidebar);
    AppStorage.setOrCreate('sl_is_dual_pane', snap.isDualPane);
    AppStorage.setOrCreate('sl_is_landscape', snap.isLandscape);
    AppStorage.setOrCreate('sl_phone_player', deviceInfo.deviceType === 'phone' && !snap.isHalfFolded &&
      Math.min(snap.widthVp, snap.heightVp) < 600);
    AppStorage.setOrCreate('sl_is_2in1', snap.is2in1);
    AppStorage.setOrCreate('sl_grid_cols', snap.gridColumns);
    AppStorage.setOrCreate('sl_cat_cols', snap.categoryColumns);
    AppStorage.setOrCreate('sl_safe_top', snap.safeTopVp);
    AppStorage.setOrCreate('sl_safe_bottom', snap.safeBottomVp);
    AppStorage.setOrCreate('sl_safe_left', snap.safeLeftVp);
    AppStorage.setOrCreate('sl_safe_right', snap.safeRightVp);
    const crease = snap.creaseRect;
    const vertical = crease !== null && crease.heightVp > crease.widthVp;
    const extent = vertical ? snap.widthVp : snap.heightVp;
    const start = crease === null ? (extent - 12) / 2 : (vertical ? crease.leftVp : crease.topVp);
    const gap = crease === null ? 12 : (vertical ? crease.widthVp : crease.heightVp);
    // 分屏窗口未跨过折痕时保留普通布局。
    const split = snap.isHalfFolded && start > 0 && start + gap < extent;
    AppStorage.setOrCreate('sl_fold_vertical', vertical);
    AppStorage.setOrCreate('sl_fold_start', start);
    AppStorage.setOrCreate('sl_fold_gap', gap);
    AppStorage.setOrCreate('sl_half_folded', split);
    for (let i = 0; i < this.listeners.length; i++) {
      this.listeners[i](snap);
    }
  }
}
