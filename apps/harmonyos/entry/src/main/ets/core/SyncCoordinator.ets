import { NativeBridge } from './NativeBridge';
import { AppSettings } from './AppSettings';
import { FollowTag, RoomInfo, SyncReport, WatchPage } from './AppModels';

interface RawTagJson {
  id: string;
  tag: string;
  userId: string[];
}

export class SyncCoordinator {
  private static instance: SyncCoordinator | null = null;
  private libraryHandle: number = 0;
  private foreground: boolean = false;
  private lanVisibilityListener: ((visible: boolean) => void) | null = null;
  private changeSeqAtLastSync: number = 0;
  private autoSyncTimer: number = -1;
  private listeners: Array<() => void> = [];
  public lastNotice: string = '';

  public static shared(): SyncCoordinator {
    if (SyncCoordinator.instance === null) {
      SyncCoordinator.instance = new SyncCoordinator();
    }
    return SyncCoordinator.instance;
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

  public library(): number {
    return this.libraryHandle;
  }

  public async init(filesDir: string): Promise<void> {
    if (this.libraryHandle > 0) {
      return;
    }
    const dbPath = `${filesDir}/simple_live.db`;
    this.libraryHandle = await NativeBridge.libOpen(dbPath);
    try {
      this.changeSeqAtLastSync = await NativeBridge.libLocalChangeSeq(this.libraryHandle);
    } catch {
      this.changeSeqAtLastSync = 0;
    }
    this.notify();
  }

  public notifyLibraryChanged(): void {
    this.notify();
    const s = AppSettings.shared();
    if (!s.davConfigured || !s.davAutoOnChange || this.libraryHandle <= 0) {
      return;
    }
    if (this.autoSyncTimer >= 0) {
      clearTimeout(this.autoSyncTimer);
    }
    this.autoSyncTimer = setTimeout(() => {
      this.autoSyncTimer = -1;
      this.syncWebDavAuto('变更自动同步');
    }, 5000);
  }

  public async syncWebDavAuto(reason: string): Promise<void> {
    const s = AppSettings.shared();
    if (!s.davConfigured || this.libraryHandle <= 0) {
      return;
    }
    const req = NativeBridge.reqNew();
    try {
      const seq = await NativeBridge.libLocalChangeSeq(this.libraryHandle);
      if (reason === '变更自动同步' && seq === this.changeSeqAtLastSync) {
        return;
      }
      const res = await NativeBridge.davSync(
        req,
        this.libraryHandle,
        s.davUrl,
        s.davUsername,
        'bidirectional',
        false,
        null
      );
      if (res.kind === 'synced' && res.report !== undefined) {
        this.changeSeqAtLastSync = await NativeBridge.libLocalChangeSeq(this.libraryHandle);
        s.recordDavSync(res.report.summary);
        this.lastNotice = `${reason}：${res.report.summary}`;
        this.notify();
      }
    } catch {
      // 静默跳过自动同步失败
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  public setLanVisibilityListener(listener: ((visible: boolean) => void) | null): void {
    this.lanVisibilityListener = listener;
    if (listener !== null) {
      listener(this.foreground);
    }
  }

  public setForeground(visible: boolean): void {
    if (this.foreground !== visible) {
      this.foreground = visible;
      if (this.lanVisibilityListener !== null) {
        this.lanVisibilityListener(visible);
      }
    }
  }

  public async loadFavorites(): Promise<RoomInfo[]> {
    if (this.libraryHandle <= 0) {
      return [];
    }
    const all: RoomInfo[] = [];
    let page = 1;
    while (page <= 50) {
      const res = await NativeBridge.libRooms(this.libraryHandle, false, page);
      for (let i = 0; i < res.rooms.length; i++) {
        all.push(res.rooms[i]);
      }
      if (!res.hasMore) {
        break;
      }
      page++;
    }
    return all;
  }

  public async loadTagsRaw(): Promise<string> {
    if (this.libraryHandle <= 0) {
      return '[]';
    }
    return await NativeBridge.libExportList(this.libraryHandle, 'tags');
  }

  public parseTags(raw: string): FollowTag[] {
    try {
      const arr = JSON.parse(raw) as Array<Record<string, Object>>;
      const out: FollowTag[] = [];
      for (let i = 0; i < arr.length; i++) {
        const row = arr[i];
        const id = (row['id'] as string) ?? '';
        const name = (row['tag'] as string) ?? '';
        const members = (row['userId'] as string[]) ?? [];
        if (id.length > 0 && name.length > 0) {
          out.push({ id: id, name: name, members: members });
        }
      }
      return out;
    } catch {
      return [];
    }
  }

  public encodeTags(tags: FollowTag[]): string {
    const out: RawTagJson[] = [];
    for (let i = 0; i < tags.length; i++) {
      const row: RawTagJson = {
        id: tags[i].id,
        tag: tags[i].name,
        userId: tags[i].members,
      };
      out.push(row);
    }
    return JSON.stringify(out);
  }

  public async saveTags(expectedRaw: string, tags: FollowTag[]): Promise<void> {
    if (this.libraryHandle <= 0) {
      return;
    }
    await NativeBridge.libSaveFavoriteTags(this.libraryHandle, expectedRaw, this.encodeTags(tags));
    this.notifyLibraryChanged();
  }

  public async loadHistory(page: number): Promise<WatchPage> {
    if (this.libraryHandle <= 0) {
      return { records: [], hasMore: false };
    }
    return await NativeBridge.libWatchHistory(this.libraryHandle, page);
  }

  public async follow(room: RoomInfo, enabled: boolean): Promise<void> {
    if (this.libraryHandle <= 0) {
      return;
    }
    await NativeBridge.libFollow(this.libraryHandle, room, enabled);
    this.notifyLibraryChanged();
  }

  public async isFollowed(site: string, id: string): Promise<boolean> {
    if (this.libraryHandle <= 0) {
      return false;
    }
    return await NativeBridge.libFollowed(this.libraryHandle, site, id);
  }

  public async recordWatch(room: RoomInfo): Promise<void> {
    if (this.libraryHandle <= 0) {
      return;
    }
    await NativeBridge.libWatched(this.libraryHandle, room);
    this.notifyLibraryChanged();
  }

  public async removeHistory(site: string, id: string): Promise<void> {
    if (this.libraryHandle <= 0) {
      return;
    }
    await NativeBridge.libForget(this.libraryHandle, site, id);
    this.notifyLibraryChanged();
  }

  public async clearHistory(): Promise<void> {
    if (this.libraryHandle <= 0) {
      return;
    }
    await NativeBridge.libClearHistory(this.libraryHandle);
    this.notifyLibraryChanged();
  }

  public async keywords(): Promise<string[]> {
    if (this.libraryHandle <= 0) {
      return [];
    }
    return await NativeBridge.libKeywords(this.libraryHandle);
  }

  public async saveKeywords(words: string[]): Promise<void> {
    if (this.libraryHandle <= 0) {
      return;
    }
    await NativeBridge.libSaveKeywords(this.libraryHandle, JSON.stringify(words));
    this.notifyLibraryChanged();
  }

  public async undo(): Promise<number> {
    if (this.libraryHandle <= 0) {
      return 0;
    }
    const n = await NativeBridge.libUndo(this.libraryHandle);
    if (n > 0) {
      this.notifyLibraryChanged();
    }
    return n;
  }

  public async lastUndoSummary(): Promise<string | null> {
    if (this.libraryHandle <= 0) {
      return null;
    }
    return await NativeBridge.libLastUndoSummary(this.libraryHandle);
  }

  public recordSyncedReport(report: SyncReport): void {
    this.lastNotice = report.summary;
    this.notify();
  }
}
