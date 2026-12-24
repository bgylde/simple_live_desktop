import { CardCoverRef, CategoryInfo, RoomInfo, errorLabel, getPlatformInfo } from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { EmptyStateView, IconCircleButton, RoomCard, SubPageHeader } from '../common/CommonViews';

@Component
export struct CategoryRoomsPage {
  @Prop site: string = 'bilibili';
  @Prop category: CategoryInfo = { id: '', parentId: '', name: '', parentName: '', icon: '' };
  public onBack: () => void = () => {};
  public onOpenRoom: (room: RoomInfo) => void = () => {};

  @StorageProp('sl_grid_cols') gridCols: number = 2;

  @State private rooms: RoomInfo[] = [];
  @State private covers: Map<string, CardCoverRef> = new Map();
  @State private page: number = 1;
  @State private hasMore: boolean = false;
  @State private loading: boolean = false;
  @State private errorText: string = '';
  private activeReq: number = 0;

  aboutToAppear(): void {
    this.load(true);
  }

  aboutToDisappear(): void {
    if (this.activeReq > 0) {
      NativeBridge.reqCancel(this.activeReq);
      NativeBridge.releaseHandle(this.activeReq);
      this.activeReq = 0;
    }
    NativeBridge.releaseCovers(this.covers);
  }

  private async load(reset: boolean): Promise<void> {
    if (this.activeReq > 0) {
      NativeBridge.reqCancel(this.activeReq);
      NativeBridge.releaseHandle(this.activeReq);
    }
    const req = NativeBridge.reqNew();
    this.activeReq = req;
    this.loading = true;
    this.errorText = '';
    try {
      const next = reset ? 1 : this.page + 1;
      const res = await NativeBridge.siteCategoryRooms(req, this.site, this.category, next);
      if (this.activeReq !== req) {
        NativeBridge.releaseCovers(res.covers);
        return;
      }
      this.covers = NativeBridge.mergeCovers(this.covers, res, reset);
      this.rooms = reset ? res.rooms : this.rooms.concat(res.rooms);
      this.page = next;
      this.hasMore = res.hasMore;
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
      }
    }
  }

  private columnTemplate(): string {
    const out: string[] = [];
    for (let i = 0; i < this.gridCols; i++) {
      out.push('1fr');
    }
    return out.join(' ');
  }

  @Builder
  RefreshAction() {
    IconCircleButton({
      symbol: $r('sys.symbol.arrow_clockwise'),
      iconSize: 18,
      btnSize: 36,
      onTap: () => this.load(true),
    })
  }

  build() {
    Column() {
      SubPageHeader({
        title: this.category.name,
        subtitle: getPlatformInfo(this.site)?.name ?? this.site,
        onBack: () => this.onBack(),
        trailing: () => {
          this.RefreshAction();
        },
      })

      if (this.errorText.length > 0 && this.rooms.length === 0) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.ohos_wifi'),
            title: this.errorText,
            actionLabel: '重试',
            accentColor: AppSettings.shared().accentColor,
            onAction: () => this.load(true),
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else if (this.rooms.length === 0 && this.loading) {
        Column({ space: 10 }) {
          LoadingProgress().width(34).height(34).color(AppSettings.shared().accentColor)
          Text('正在加载房间列表…')
            .fontSize(12.5)
            .fontColor($r('app.color.sl_text_secondary'))
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else {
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
              Button(this.loading ? '加载中…' : '加载更多')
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
                    this.load(false);
                  }
                })
            }
            .columnStart(0)
            .columnEnd(this.gridCols - 1)
            .padding({ top: 6, bottom: 8 })
          }
        }
        .columnsTemplate(this.columnTemplate())
        .columnsGap(11)
        .rowsGap(11)
        .padding({ left: 12, right: 12, top: 2, bottom: 16 })
        .layoutWeight(1)
        .width('100%')
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
  }
}
