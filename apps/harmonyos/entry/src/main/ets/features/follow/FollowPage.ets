import { CardCoverRef, FollowTag, RoomInfo, liveDurationLabel, matchesRoomSearch } from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { NativeBridge } from '../../core/NativeBridge';
import { EmptyStateView, IconCircleButton, RoomCard } from '../common/CommonViews';

@Component
export struct FollowPage {
  public onOpenRoom: (room: RoomInfo) => void = () => {};

  @StorageProp('sl_grid_cols') gridCols: number = 2;

  @State private rooms: RoomInfo[] = [];
  @State private tags: FollowTag[] = [];
  @State private tagsRaw: string = '[]';
  @State private selectedTagId: string = '';
  @State private searchQuery: string = '';
  @State private refreshing: boolean = false;
  @State private pullRefreshing: boolean = false;
  @State private statusNote: string = '';
  @State private newTagName: string = '';
  @State private showTagSheet: boolean = false;
  @State private liveStartedMap: Map<string, number> = new Map();
  @State private followCovers: Map<string, CardCoverRef> = new Map();

  private listener: () => void = () => {
    this.loadLocal();
  };
  private refreshReq: number = 0;

  aboutToAppear(): void {
    SyncCoordinator.shared().addListener(this.listener);
    this.loadLocal().then(() => {
      if (AppSettings.shared().autoUpdateFollowEnable && this.rooms.length > 0) {
        this.refreshStatuses();
      }
    });
  }

  aboutToDisappear(): void {
    SyncCoordinator.shared().removeListener(this.listener);
    if (this.refreshReq > 0) {
      NativeBridge.reqCancel(this.refreshReq);
      NativeBridge.releaseHandle(this.refreshReq);
      this.refreshReq = 0;
    }
    NativeBridge.releaseCovers(this.followCovers);
  }

  private async loadLocal(): Promise<void> {
    try {
      const list = await SyncCoordinator.shared().loadFavorites();
      const raw = await SyncCoordinator.shared().loadTagsRaw();
      this.tagsRaw = raw;
      this.tags = SyncCoordinator.shared().parseTags(raw);
      const prevMap = new Map<string, RoomInfo>();
      for (let i = 0; i < this.rooms.length; i++) {
        prevMap.set(`${this.rooms[i].site}_${this.rooms[i].id}`, this.rooms[i]);
      }
      const merged: RoomInfo[] = [];
      for (let i = 0; i < list.length; i++) {
        const r = list[i];
        const prev = prevMap.get(`${r.site}_${r.id}`);
        if (prev !== undefined) {
          r.live = prev.live;
          r.online = prev.online;
          if (r.title.length === 0) {
            r.title = prev.title;
          }
        }
        merged.push(r);
      }
      this.rooms = merged;
    } catch {
      // ignore
    }
  }

  private async refreshStatuses(): Promise<void> {
    if (this.rooms.length === 0 || this.refreshing) {
      return;
    }
    this.refreshing = true;
    this.statusNote = '刷新中…';
    if (this.refreshReq > 0) {
      NativeBridge.reqCancel(this.refreshReq);
      NativeBridge.releaseHandle(this.refreshReq);
    }
    const req = NativeBridge.reqNew();
    this.refreshReq = req;
    const workers = Math.max(1, Math.min(AppSettings.shared().followWorkerLimit(), this.rooms.length));
    const copy = this.rooms.slice();
    const starts = new Map<string, number>(this.liveStartedMap);
    const nextCovers = new Map<string, CardCoverRef>();
    let cursor = 0;
    let done = 0;

    const runWorker = async (): Promise<void> => {
      while (this.refreshReq === req) {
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
          if (st.coverRef !== undefined && st.coverRef !== null && st.coverRef.handle > 0) {
            nextCovers.set(`${r.site}_${r.id}`, st.coverRef);
          }
          if (st.startedAt !== null && st.startedAt > 0) {
            starts.set(`${r.site}_${r.id}`, st.startedAt);
          }
        } catch {
          // keep previous status
        }
        done++;
      }
    };

    const jobs: Array<Promise<void>> = [];
    for (let w = 0; w < workers; w++) {
      jobs.push(runWorker());
    }
    await Promise.all(jobs);
    if (this.refreshReq === req) {
      NativeBridge.releaseCovers(this.followCovers);
      this.followCovers = nextCovers;
      this.rooms = copy;
      this.liveStartedMap = starts;
      this.statusNote = `已刷新 ${done}`;
      this.refreshing = false;
      this.pullRefreshing = false;
    } else {
      NativeBridge.releaseCovers(nextCovers);
    }
  }

  private liveCount(): number {
    let n = 0;
    for (let i = 0; i < this.rooms.length; i++) {
      if (this.rooms[i].live) {
        n++;
      }
    }
    return n;
  }

  private filteredRooms(): RoomInfo[] {
    let list = this.rooms.slice();
    if (this.selectedTagId.length > 0) {
      const tag = this.tags.find((t: FollowTag) => t.id === this.selectedTagId);
      if (tag !== undefined) {
        const memberSet = new Set<string>(tag.members);
        list = list.filter((r: RoomInfo) => memberSet.has(`${r.site}_${r.id}`));
      }
    }
    if (this.searchQuery.trim().length > 0) {
      list = list.filter((r: RoomInfo) => matchesRoomSearch(r, this.searchQuery));
    }
    list.sort((a: RoomInfo, b: RoomInfo) => {
      if (a.live !== b.live) {
        return a.live ? -1 : 1;
      }
      return b.online - a.online;
    });
    return list;
  }

  private async addTag(): Promise<void> {
    const name = this.newTagName.trim();
    if (name.length === 0) {
      return;
    }
    const next = this.tags.slice();
    next.push({ id: `${Date.now()}`, name: name, members: [] });
    await SyncCoordinator.shared().saveTags(this.tagsRaw, next);
    this.newTagName = '';
  }

  private async removeTag(id: string): Promise<void> {
    const next = this.tags.filter((t: FollowTag) => t.id !== id);
    await SyncCoordinator.shared().saveTags(this.tagsRaw, next);
    if (this.selectedTagId === id) {
      this.selectedTagId = '';
    }
  }

  private columnTemplate(): string {
    const out: string[] = [];
    for (let i = 0; i < this.gridCols; i++) {
      out.push('1fr');
    }
    return out.join(' ');
  }

  private durationFor(room: RoomInfo): string {
    if (!room.live) {
      return '';
    }
    const started = this.liveStartedMap.get(`${room.site}_${room.id}`) ?? null;
    const label = liveDurationLabel(started, Math.floor(Date.now() / 1000));
    return label ?? '';
  }

  @Builder
  TagManagerBuilder() {
    Column({ space: 14 }) {
      Text('管理关注分组')
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor($r('app.color.sl_text_primary'))
        .width('100%')

      Row({ space: 8 }) {
        TextInput({ text: this.newTagName, placeholder: '输入新分组名称' })
          .layoutWeight(1)
          .height(40)
          .borderRadius(20)
          .backgroundColor($r('app.color.sl_card_elevated'))
          .fontColor($r('app.color.sl_text_primary'))
          .onChange((v: string) => {
            this.newTagName = v;
          })
        Button('添加')
          .height(40)
          .padding({ left: 18, right: 18 })
          .borderRadius(20)
          .backgroundColor(AppSettings.shared().accentColor)
          .fontColor('#FFFFFF')
          .onClick(() => this.addTag())
      }

      if (this.tags.length === 0) {
        EmptyStateView({
          symbol: $r('sys.symbol.folder'),
          title: '暂无自定义分组',
          subtitle: '创建一个分组来归类常看的主播',
        })
      } else {
        List({ space: 8 }) {
          ForEach(this.tags, (tag: FollowTag) => {
            ListItem() {
              Row({ space: 10 }) {
                SymbolGlyph($r('sys.symbol.folder_fill'))
                  .fontSize(18)
                  .fontColor([AppSettings.shared().accentColor])
                Text(tag.name)
                  .fontSize(14)
                  .fontWeight(FontWeight.Medium)
                  .fontColor($r('app.color.sl_text_primary'))
                  .layoutWeight(1)
                Text(`${tag.members.length} 位`)
                  .fontSize(12)
                  .fontColor($r('app.color.sl_text_secondary'))
                IconCircleButton({
                  symbol: $r('sys.symbol.trash'),
                  iconSize: 16,
                  btnSize: 32,
                  tint: '#EF4444',
                  bgColor: $r('app.color.sl_danger_bg'),
                  onTap: () => this.removeTag(tag.id),
                })
              }
              .width('100%')
              .padding({ left: 14, right: 10, top: 10, bottom: 10 })
              .borderRadius(12)
              .backgroundColor($r('app.color.sl_card_elevated'))
            }
          }, (tag: FollowTag) => tag.id)
        }
        .layoutWeight(1)
        .width('100%')
      }
    }
    .padding(18)
    .width('100%')
    .height('100%')
  }

  build() {
    Column({ space: 10 }) {
      Row({ space: 8 }) {
        Text('我的关注')
          .fontSize(24)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))

        if (this.rooms.length > 0) {
          Row({ space: 4 }) {
            Row()
              .width(6)
              .height(6)
              .borderRadius(3)
              .backgroundColor(this.liveCount() > 0 ? '#16A34A' : $r('app.color.sl_text_tertiary'))
            Text(`直播中 ${this.liveCount()}`)
              .fontSize(11)
              .fontWeight(FontWeight.Medium)
              .fontColor(this.liveCount() > 0 ? '#16A34A' : $r('app.color.sl_text_secondary'))
          }
          .padding({ left: 8, right: 8, top: 3.5, bottom: 3.5 })
          .borderRadius(10)
          .backgroundColor(this.liveCount() > 0 ? $r('app.color.sl_success_bg') : $r('app.color.sl_pill_bg'))
        }

        Blank()

        IconCircleButton({
          symbol: $r('sys.symbol.folder'),
          iconSize: 18,
          btnSize: 38,
          bgColor: $r('app.color.sl_card_bg'),
          onTap: () => {
            this.showTagSheet = true;
          },
        })
        IconCircleButton({
          symbol: $r('sys.symbol.arrow_clockwise'),
          iconSize: 18,
          btnSize: 38,
          bgColor: $r('app.color.sl_card_bg'),
          onTap: () => this.refreshStatuses(),
        })
      }
      .width('100%')
      .padding({ left: 16, right: 16, top: 12 })

      // 筛选输入框
      Row({ space: 6 }) {
        SymbolGlyph($r('sys.symbol.magnifyingglass'))
          .fontSize(16)
          .fontColor([$r('app.color.sl_text_tertiary')])
        TextInput({ text: this.searchQuery, placeholder: '筛选主播、标题或房号' })
          .layoutWeight(1)
          .height(36)
          .backgroundColor(Color.Transparent)
          .padding({ left: 2, right: 2 })
          .fontColor($r('app.color.sl_text_primary'))
          .placeholderColor($r('app.color.sl_text_tertiary'))
          .onChange((v: string) => {
            this.searchQuery = v;
          })
        if (this.searchQuery.length > 0) {
          SymbolGlyph($r('sys.symbol.xmark_circle_fill'))
            .fontSize(15)
            .fontColor([$r('app.color.sl_text_tertiary')])
            .onClick(() => {
              this.searchQuery = '';
            })
        }
      }
      .height(38)
      .margin({ left: 16, right: 16 })
      .padding({ left: 12, right: 10 })
      .borderRadius(19)
      .backgroundColor($r('app.color.sl_card_bg'))
      .border({ width: 0.5, color: $r('app.color.sl_card_border') })

      Scroll() {
        Row({ space: 8 }) {
          Text('全部')
            .fontSize(12.5)
            .fontWeight(this.selectedTagId.length === 0 ? FontWeight.Bold : FontWeight.Medium)
            .padding({ left: 14, right: 14, top: 6, bottom: 6 })
            .borderRadius(15)
            .backgroundColor(this.selectedTagId.length === 0 ? AppSettings.shared().accentColor : $r('app.color.sl_card_bg'))
            .fontColor(this.selectedTagId.length === 0 ? '#FFFFFF' : $r('app.color.sl_text_primary'))
            .border({ width: this.selectedTagId.length === 0 ? 0 : 0.5, color: $r('app.color.sl_card_border') })
            .onClick(() => {
              this.selectedTagId = '';
            })
          ForEach(this.tags, (tag: FollowTag) => {
            Text(tag.name)
              .fontSize(12.5)
              .fontWeight(this.selectedTagId === tag.id ? FontWeight.Bold : FontWeight.Medium)
              .padding({ left: 14, right: 14, top: 6, bottom: 6 })
              .borderRadius(15)
              .backgroundColor(this.selectedTagId === tag.id ? AppSettings.shared().accentColor : $r('app.color.sl_card_bg'))
              .fontColor(this.selectedTagId === tag.id ? '#FFFFFF' : $r('app.color.sl_text_primary'))
              .border({ width: this.selectedTagId === tag.id ? 0 : 0.5, color: $r('app.color.sl_card_border') })
              .onClick(() => {
                this.selectedTagId = tag.id;
              })
          }, (tag: FollowTag) => `${tag.id}_${this.selectedTagId === tag.id ? 1 : 0}`)
        }
        .padding({ left: 16, right: 16 })
      }
      .scrollable(ScrollDirection.Horizontal)
      .align(Alignment.Start)
      .scrollBar(BarState.Off)
      .width('100%')

      if (this.filteredRooms().length === 0) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.heart'),
            title: this.rooms.length === 0 ? '还没有关注的主播' : '未匹配到关注主播',
            subtitle: this.rooms.length === 0 ? '在直播间点击关注，即可随时掌握开播动态' : '试试清空筛选关键词或切换分组',
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else {
        Refresh({ refreshing: $$this.pullRefreshing }) {
          Grid() {
            ForEach(this.filteredRooms(), (room: RoomInfo) => {
              GridItem() {
                RoomCard({
                  room: room,
                  coverRef: this.followCovers.get(`${room.site}_${room.id}`),
                  showStatusBadge: true,
                  subLabel: this.durationFor(room),
                  onOpenRoom: this.onOpenRoom,
                })
              }
            }, (room: RoomInfo) => `${room.site}_${room.id}_${room.live ? 1 : 0}_${this.durationFor(room)}`)
          }
          .columnsTemplate(this.columnTemplate())
          .columnsGap(11)
          .rowsGap(11)
          .padding({ left: 12, right: 12, top: 2, bottom: 16 })
          .width('100%')
          .height('100%')
        }
        .onRefreshing(() => {
          if (!this.refreshing) {
            this.refreshStatuses();
          } else {
            this.pullRefreshing = false;
          }
        })
        .layoutWeight(1)
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
    .gesture(
      PanGesture({ direction: PanDirection.Horizontal, distance: 45 })
        .onActionEnd((ev: GestureEvent) => {
          if (Math.abs(ev.offsetX) < 56 || Math.abs(ev.offsetX) < Math.abs(ev.offsetY) * 1.4) {
            return;
          }
          const ids: string[] = [''].concat(this.tags.map((t: FollowTag) => t.id));
          if (ids.length <= 1) {
            return;
          }
          const idx = ids.indexOf(this.selectedTagId);
          const nextIdx = ev.offsetX < 0 ? idx + 1 : idx - 1;
          if (nextIdx >= 0 && nextIdx < ids.length) {
            this.selectedTagId = ids[nextIdx];
          }
        })
    )
    .bindSheet($$this.showTagSheet, this.TagManagerBuilder(), {
      height: SheetSize.MEDIUM,
      backgroundColor: $r('app.color.sl_card_bg'),
    })
  }
}
