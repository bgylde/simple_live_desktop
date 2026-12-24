import { AccountSnapshot, errorLabel } from './AppModels';
import { NativeBridge } from './NativeBridge';
import { preferences } from '@kit.ArkData';
import { common } from '@kit.AbilityKit';

export class AccountManager {
  private static instance: AccountManager | null = null;
  private snapshots: Map<string, AccountSnapshot> = new Map();
  private listeners: Array<() => void> = [];
  private nameCache: Map<string, string> = new Map();
  private activeReq: number = 0;

  public static shared(): AccountManager {
    if (AccountManager.instance === null) {
      AccountManager.instance = new AccountManager();
    }
    return AccountManager.instance;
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

  private notify(): void {
    for (let i = 0; i < this.listeners.length; i++) {
      this.listeners[i]();
    }
  }

  public getSnapshot(site: string): AccountSnapshot {
    const existing = this.snapshots.get(site);
    if (existing !== undefined) {
      return existing;
    }
    try {
      const snap = NativeBridge.accountSnapshot(site);
      this.snapshots.set(site, snap);
      return snap;
    } catch {
      return {
        site: site,
        displayName: null,
        userId: null,
        visitorOnly: false,
        state: 'loggedOut',
        verifiedAt: 0,
      };
    }
  }

  public refreshFromRust(): void {
    try {
      const all = NativeBridge.allAccountSnapshots();
      for (let i = 0; i < all.length; i++) {
        this.snapshots.set(all[i].site, all[i]);
        if (all[i].state === 'authenticated' && all[i].displayName !== null) {
          this.saveCachedName(all[i].site, all[i].displayName as string);
        }
      }
      this.notify();
    } catch {
      // ignore
    }
  }

  public async restoreAllInBackground(): Promise<void> {
    this.loadCachedNames();
    const sites = ['bilibili', 'douyu', 'huya', 'douyin'];
    if (this.activeReq > 0) {
      NativeBridge.releaseHandle(this.activeReq);
    }
    const req = NativeBridge.reqNew();
    this.activeReq = req;
    for (let i = 0; i < sites.length; i++) {
      const site = sites[i];
      try {
        const cached = this.nameCache.get(site) ?? null;
        const snap = await NativeBridge.accountRestore(req, site, cached);
        this.snapshots.set(site, snap);
        if (snap.state === 'authenticated' && snap.displayName !== null) {
          this.saveCachedName(site, snap.displayName);
        }
        this.notify();
      } catch {
        // continue with next site
      }
    }
  }

  public async verifyAllInBackground(): Promise<void> {
    const sites = ['bilibili', 'douyu', 'huya', 'douyin'];
    const req = NativeBridge.reqNew();
    try {
      for (let i = 0; i < sites.length; i++) {
        const site = sites[i];
        const cached = this.nameCache.get(site) ?? null;
        const snap = await NativeBridge.accountVerify(req, site, cached);
        this.snapshots.set(site, snap);
        if (snap.state === 'authenticated' && snap.displayName !== null) {
          this.saveCachedName(site, snap.displayName);
        }
      }
      this.notify();
    } catch {
      // ignore
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  public async verifySite(site: string): Promise<AccountSnapshot> {
    const req = NativeBridge.reqNew();
    try {
      const cached = this.nameCache.get(site) ?? null;
      const snap = await NativeBridge.accountVerify(req, site, cached);
      this.snapshots.set(site, snap);
      if (snap.state === 'authenticated' && snap.displayName !== null) {
        this.saveCachedName(site, snap.displayName);
      }
      this.notify();
      return snap;
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  public async loginCookie(site: string, rawCookie: string): Promise<AccountSnapshot> {
    const req = NativeBridge.reqNew();
    try {
      const snap = await NativeBridge.accountLoginCookie(req, site, rawCookie);
      this.snapshots.set(site, snap);
      if (snap.displayName !== null) {
        this.saveCachedName(site, snap.displayName);
      }
      this.notify();
      return snap;
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  public async signOut(site: string): Promise<void> {
    await NativeBridge.accountSignOut(site);
    this.nameCache.delete(site);
    this.clearCachedName(site);
    this.snapshots.set(site, NativeBridge.accountSnapshot(site));
    this.notify();
  }

  public acceptSnapshot(snap: AccountSnapshot): void {
    this.snapshots.set(snap.site, snap);
    if (snap.state === 'authenticated' && snap.displayName !== null) {
      this.saveCachedName(snap.site, snap.displayName);
    }
    this.notify();
  }

  public static stateLabel(snap: AccountSnapshot): string {
    switch (snap.state) {
      case 'authenticated':
        return snap.visitorOnly ? '访客已配置' : '已登录';
      case 'verifying':
        return '正在核验…';
      case 'pendingRetry':
        return '待重试';
      case 'expired':
        return '登录已过期';
      case 'storageUnavailable':
        return '加密存储不可用';
      default:
        return '未登录';
    }
  }

  public static formatAccountError(code: string): string {
    if (code === 'InvalidInput') {
      return 'Cookie 字段不完整或格式有误';
    }
    return errorLabel(code);
  }

  private loadCachedNames(): void {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    try {
      const p = preferences.getPreferencesSync(ctx, { name: 'simple_live_account_names' });
      const sites = ['bilibili', 'douyu', 'huya', 'douyin'];
      for (let i = 0; i < sites.length; i++) {
        const val = p.getSync(sites[i], '') as string;
        if (val.length > 0) {
          this.nameCache.set(sites[i], val);
        }
      }
    } catch {
      // ignore
    }
  }

  private saveCachedName(site: string, name: string): void {
    this.nameCache.set(site, name);
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    try {
      const p = preferences.getPreferencesSync(ctx, { name: 'simple_live_account_names' });
      p.putSync(site, name);
      p.flush();
    } catch {
      // ignore
    }
  }

  private clearCachedName(site: string): void {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    try {
      const p = preferences.getPreferencesSync(ctx, { name: 'simple_live_account_names' });
      p.deleteSync(site);
      p.flush();
    } catch {
      // ignore
    }
  }
}
