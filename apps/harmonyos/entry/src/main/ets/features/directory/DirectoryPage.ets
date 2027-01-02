import {
  CardCoverRef,
  CategoryInfo,
  RoomInfo,
  errorLabel,
  getPlatformInfo,
  platformMediaRes,
  sanitizeCoverUrl,
  withAlpha,
} from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { EmptyStateView, IconCircleButton, RoomCard } from '../common/CommonViews';

@Component
export struct DirectoryPage {
  public mode: 'recommend' | 'categories' = 'recommend';
  public onOpenRoom: (room: RoomInfo) => void = () => {};
  public onOpenCategory: (site: string, cat: CategoryInfo) => void = () => {};
  public onOpenSearch: () => void = () => {};

  @StorageProp('sl_grid_cols') gridCols: number = 2;
  @StorageProp('sl_cat_cols') catCols: number = 3;

  @State private siteOrder: string[] = AppSettings.shared().siteOrder.slice();
  @State private activeSite: string = AppSettings.shared().siteOrder[0] ?? 'bilibili';
  @State private accentColor: string = AppSettings.shared().accentColor;

  @State private rooms: RoomInfo[] = [];
  @State private covers: Map<string, CardCoverRef> = new Map();
  @State private page: number = 1;
  @State private hasMore: boolean = false;
  @State private categories: CategoryInfo[] = [];
  @State private selectedGroup: string = '全部';
  @State private loading: boolean = false;
  @State private pullRefreshing: boolean = false;
  @State private errorText: string = '';

  private activeReq: number = 0;

  aboutToAppear(): void {
    this.loadCurrent(true);
  }

  aboutToDisappear(): void {
    this.cancelActive();
    NativeBridge.releaseCovers(this.covers);
  }

  private cancelActive(): void {
    if (this.activeReq > 0) {
      NativeBridge.reqCancel(this.activeReq);
      NativeBridge.releaseHandle(this.activeReq);
      this.activeReq = 0;
    }
  }

  private releaseCovers(): void {
    NativeBridge.releaseCovers(this.covers);
    this.covers = new Map();
  }

  private async loadCurrent(reset: boolean): Promise<void> {
    this.accentColor = AppSettings.shared().accentColor;
    this.siteOrder = AppSettings.shared().siteOrder.slice();
    if (this.siteOrder.indexOf(this.activeSite) < 0) {
      this.activeSite = this.siteOrder[0] ?? 'bilibili';
    }
    this.cancelActive();
    const req = NativeBridge.reqNew();
    this.activeReq = req;
    this.loading = true;
    this.errorText = '';
    try {
      if (this.mode === 'recommend') {
        const nextPage = reset ? 1 : this.page + 1;
        const res = await NativeBridge.siteRecommend(req, this.activeSite, nextPage);
        if (this.activeReq !== req) {
          NativeBridge.releaseCovers(res.covers);
          return;
        }
        this.covers = NativeBridge.mergeCovers(this.covers, res, reset);
        this.rooms = reset ? res.rooms : this.rooms.concat(res.rooms);
        this.page = nextPage;
        this.hasMore = res.hasMore;
      } else {
        const cats = await NativeBridge.siteCategories(req, this.activeSite);
        if (this.activeReq !== req) {
          return;
        }
        this.categories = cats;
        this.selectedGroup = '全部';
      }
    } catch (e) {
      if (this.activeReq !== req) {
        return;
      }
      const code = e instanceof BridgeError ? e.code : 'Network';
      if (code !== 'Cancelled') {
        this.errorText = errorLabel(code);
      }
    } finally {
      if (this.activeReq === req) {
        NativeBridge.releaseHandle(req);
        this.activeReq = 0;
        this.loading = false;
        this.pullRefreshing = false;
      }
    }
  }

  private categoryGroups(): string[] {
    const groups: string[] = ['全部'];
    for (let i = 0; i < this.categories.length; i++) {
      const pn = this.categories[i].parentName;
      if (pn.length > 0 && groups.indexOf(pn) < 0) {
        groups.push(pn);
      }
    }
    return groups;
  }

  private filteredCategories(): CategoryInfo[] {
    if (this.selectedGroup === '全部') {
      return this.categories;
    }
    return this.categories.filter((c: CategoryInfo) => c.parentName === this.selectedGroup);
  }

  private columnTemplate(cols: number): string {
    const parts: string[] = [];
    for (let i = 0; i < cols; i++) {
      parts.push('1fr');
    }
    return parts.join(' ');
  }

  build() {
    Column() {
      // 顶部标题与快捷图标操作
      Row({ space: 10 }) {
        Column({ space: 1 }) {
          Text(this.mode === 'recommend' ? '热门直播' : '直播分类')
            .fontSize(24)
            .fontWeight(FontWeight.Bold)
            .fontColor($r('app.color.sl_text_primary'))
        }
        .alignItems(HorizontalAlign.Start)

        Blank()

        IconCircleButton({
          symbol: $r('sys.symbol.magnifyingglass'),
          iconSize: 18,
          btnSize: 38,
          bgColor: $r('app.color.sl_card_bg'),
          onTap: () => this.onOpenSearch(),
        })
        IconCircleButton({
          symbol: $r('sys.symbol.arrow_clockwise'),
          iconSize: 18,
          btnSize: 38,
          bgColor: $r('app.color.sl_card_bg'),
          onTap: () => this.loadCurrent(true),
        })
      }
      .width('100%')
      .padding({ left: 16, right: 16, top: 12, bottom: 10 })

      // 平台切换胶囊（含平台图标与品牌色选中态）
      Scroll() {
        Row({ space: 8 }) {
          ForEach(this.siteOrder, (site: string) => {
            Row({ space: 6 }) {
              Image(platformMediaRes(site))
                .width(17)
                .height(17)
                .borderRadius(4)
              Text(getPlatformInfo(site)?.name ?? site)
                .fontSize(13)
                .fontWeight(this.activeSite === site ? FontWeight.Bold : FontWeight.Medium)
                .fontColor(this.activeSite === site ? this.accentColor : $r('app.color.sl_text_primary'))
            }
            .height(34)
            .padding({ left: 11, right: 13 })
            .borderRadius(17)
            .backgroundColor(this.activeSite === site ? withAlpha(this.accentColor, '1A') : $r('app.color.sl_card_bg'))
            .border({
              width: this.activeSite === site ? 1 : 0.5,
              color: this.activeSite === site ? withAlpha(this.accentColor, '80') : $r('app.color.sl_card_border'),
            })
            .shadow({ radius: 4, color: '#06000000', offsetY: 1 })
            .onClick(() => {
              if (this.activeSite !== site) {
                this.activeSite = site;
                this.releaseCovers();
                this.rooms = [];
                this.categories = [];
                this.hasMore = false;
                this.errorText = '';
                this.loadCurrent(true);
              }
            })
          }, (site: string) => `${site}_${this.activeSite === site ? 1 : 0}`)
        }
        .padding({ left: 16, right: 16, top: 2, bottom: 4 })
      }
      .scrollable(ScrollDirection.Horizontal)
      .align(Alignment.Start)
      .scrollBar(BarState.Off)
      .width('100%')
      .margin({ bottom: 8 })

      if (this.mode === 'categories' && this.categoryGroups().length > 1) {
        Scroll() {
          Row({ space: 6 }) {
            ForEach(this.categoryGroups(), (g: string) => {
              Text(g)
                .fontSize(12)
                .fontWeight(this.selectedGroup === g ? FontWeight.Bold : FontWeight.Normal)
                .padding({ left: 12, right: 12, top: 6, bottom: 6 })
                .borderRadius(13)
                .backgroundColor(this.selectedGroup === g ? withAlpha(this.accentColor, '22') : $r('app.color.sl_pill_bg'))
                .fontColor(this.selectedGroup === g ? this.accentColor : $r('app.color.sl_text_secondary'))
                .onClick(() => {
                  this.selectedGroup = g;
                })
            }, (g: string) => `${g}_${this.selectedGroup === g ? 1 : 0}`)
          }
          .padding({ left: 16, right: 16 })
        }
        .scrollable(ScrollDirection.Horizontal)
        .align(Alignment.Start)
        .scrollBar(BarState.Off)
        .width('100%')
        .margin({ bottom: 10 })
      }

      if (this.errorText.length > 0 && (this.mode === 'recommend' ? this.rooms.length === 0 : this.categories.length === 0)) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.ohos_wifi'),
            title: this.errorText,
            subtitle: '可以切换平台或稍后重试',
            actionLabel: '重试',
            accentColor: this.accentColor,
            onAction: () => this.loadCurrent(true),
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else if (this.mode === 'recommend') {
        if (this.rooms.length === 0 && this.loading) {
          Column({ space: 10 }) {
            LoadingProgress().width(34).height(34).color(this.accentColor)
            Text('正在加载热门直播…')
              .fontSize(12.5)
              .fontColor($r('app.color.sl_text_secondary'))
          }
          .layoutWeight(1)
          .width('100%')
          .justifyContent(FlexAlign.Center)
        } else if (this.rooms.length === 0 && !this.loading) {
          Column() {
            EmptyStateView({
              symbol: $r('sys.symbol.video_fill'),
              title: '暂无直播间',
              subtitle: '当前平台暂时没有推荐内容',
              actionLabel: '重新加载',
              accentColor: this.accentColor,
              onAction: () => this.loadCurrent(true),
            })
          }
          .layoutWeight(1)
          .width('100%')
          .justifyContent(FlexAlign.Center)
        } else {
          Refresh({ refreshing: $$this.pullRefreshing }) {
            Grid() {
              ForEach(this.rooms, (room: RoomInfo) => {
                GridItem() {
                  RoomCard({
                    room: room,
                    coverRef: this.covers.get(room.id),
                    onOpenRoom: this.onOpenRoom,
                  })
                }
              }, (room: RoomInfo) => `${room.site}_${room.id}`)

              if (this.hasMore) {
                GridItem() {
                  Button(this.loading ? '正在加载更多…' : '加载更多')
                    .width('60%')
                    .height(40)
                    .fontSize(13)
                    .fontWeight(FontWeight.Medium)
                    .borderRadius(20)
                    .backgroundColor($r('app.color.sl_card_bg'))
                    .fontColor($r('app.color.sl_text_primary'))
                    .border({ width: 0.5, color: $r('app.color.sl_card_border') })
                    .onClick(() => {
                      if (!this.loading) {
                        this.loadCurrent(false);
                      }
                    })
                }
                .columnStart(0)
                .columnEnd(this.gridCols - 1)
                .padding({ top: 6, bottom: 8 })
              }
            }
            .columnsTemplate(this.columnTemplate(this.gridCols))
            .columnsGap(11)
            .rowsGap(11)
            .padding({ left: 12, right: 12, top: 2, bottom: 16 })
            .width('100%')
            .height('100%')
          }
          .onRefreshing(() => {
            if (!this.loading) {
              this.loadCurrent(true);
            } else {
              this.pullRefreshing = false;
            }
          })
          .layoutWeight(1)
        }
      } else if (this.categories.length === 0 && this.loading) {
        Column({ space: 10 }) {
          LoadingProgress().width(34).height(34).color(this.accentColor)
          Text('正在加载分类…')
            .fontSize(12.5)
            .fontColor($r('app.color.sl_text_secondary'))
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else {
        Grid() {
          ForEach(this.filteredCategories(), (cat: CategoryInfo) => {
            GridItem() {
              Column({ space: 8 }) {
                if (sanitizeCoverUrl(cat.icon).length > 0) {
                  Image(sanitizeCoverUrl(cat.icon))
                    .width(48)
                    .height(48)
                    .borderRadius(12)
                    .objectFit(ImageFit.Cover)
                    .backgroundColor($r('app.color.sl_card_elevated'))
                } else {
                  Text(cat.name.substring(0, 1))
                    .fontSize(20)
                    .fontWeight(FontWeight.Bold)
                    .fontColor($r('app.color.sl_text_secondary'))
                    .width(48)
                    .height(48)
                    .textAlign(TextAlign.Center)
                    .borderRadius(24)
                    .backgroundColor($r('app.color.sl_pill_bg'))
                }
                Text(cat.name)
                  .fontSize(12.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor($r('app.color.sl_text_primary'))
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
              }
              .width('100%')
              .padding({ left: 8, right: 8, top: 14, bottom: 12 })
              .borderRadius(14)
              .backgroundColor($r('app.color.sl_card_bg'))
              .border({ width: 0.5, color: $r('app.color.sl_card_border') })
              .shadow({ radius: 8, color: '#0A000000', offsetY: 2 })
              .onClick(() => this.onOpenCategory(this.activeSite, cat))
            }
          }, (cat: CategoryInfo) => `${cat.parentId}_${cat.id}`)
        }
        .columnsTemplate(this.columnTemplate(this.catCols))
        .columnsGap(10)
        .rowsGap(10)
        .padding({ left: 12, right: 12, bottom: 16 })
        .layoutWeight(1)
        .width('100%')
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
          const idx = this.siteOrder.indexOf(this.activeSite);
          if (idx < 0) {
            return;
          }
          const nextIdx = ev.offsetX < 0 ? idx + 1 : idx - 1;
          if (nextIdx >= 0 && nextIdx < this.siteOrder.length) {
            this.activeSite = this.siteOrder[nextIdx];
            this.releaseCovers();
            this.rooms = [];
            this.categories = [];
            this.hasMore = false;
            this.errorText = '';
            this.loadCurrent(true);
          }
        })
    )
  }
}
