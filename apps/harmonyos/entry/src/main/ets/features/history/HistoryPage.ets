import { RoomInfo, WatchInfo, historyTimeLabel, matchesRoomSearch } from '../../core/AppModels';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { EmptyStateView, IconCircleButton, RoomCard, SubPageHeader } from '../common/CommonViews';

@Component
export struct HistoryPage {
  public onBack: () => void = () => {};
  public onOpenRoom: (room: RoomInfo) => void = () => {};

  @StorageProp('sl_grid_cols') gridCols: number = 2;

  @State private records: WatchInfo[] = [];
  @State private hasMore: boolean = false;
  @State private page: number = 1;
  @State private query: string = '';

  private listener: () => void = () => {
    this.load(true);
  };

  aboutToAppear(): void {
    SyncCoordinator.shared().addListener(this.listener);
    this.load(true);
  }

  aboutToDisappear(): void {
    SyncCoordinator.shared().removeListener(this.listener);
  }

  private async load(reset: boolean): Promise<void> {
    const next = reset ? 1 : this.page + 1;
    const res = await SyncCoordinator.shared().loadHistory(next);
    this.records = reset ? res.records : this.records.concat(res.records);
    this.page = next;
    this.hasMore = res.hasMore;
  }

  private filtered(): WatchInfo[] {
    if (this.query.trim().length === 0) {
      return this.records;
    }
    return this.records.filter((r: WatchInfo) => matchesRoomSearch(r.room, this.query));
  }

  private confirmClear(): void {
    this.getUIContext().showAlertDialog({
      title: '清空观看记录',
      message: '确定清空全部历史观看记录吗？',
      primaryButton: { value: '取消', action: () => {} },
      secondaryButton: {
        value: '清空',
        fontColor: '#EF4444',
        action: () => {
          SyncCoordinator.shared().clearHistory();
        },
      },
    });
  }

  private columnTemplate(): string {
    const out: string[] = [];
    for (let i = 0; i < this.gridCols; i++) {
      out.push('1fr');
    }
    return out.join(' ');
  }

  @Builder
  ClearAction() {
    if (this.records.length > 0) {
      IconCircleButton({
        symbol: $r('sys.symbol.trash'),
        iconSize: 17,
        btnSize: 36,
        tint: '#EF4444',
        bgColor: $r('app.color.sl_danger_bg'),
        onTap: () => this.confirmClear(),
      })
    }
  }

  build() {
    Column({ space: 10 }) {
      SubPageHeader({
        title: '观看记录',
        subtitle: this.records.length > 0 ? `共 ${this.records.length} 条记录` : '',
        onBack: () => this.onBack(),
        trailing: () => {
          this.ClearAction();
        },
      })

      Row({ space: 6 }) {
        SymbolGlyph($r('sys.symbol.magnifyingglass'))
          .fontSize(16)
          .fontColor([$r('app.color.sl_text_tertiary')])
        TextInput({ text: this.query, placeholder: '搜索历史记录' })
          .layoutWeight(1)
          .height(36)
          .backgroundColor(Color.Transparent)
          .padding({ left: 2, right: 2 })
          .fontColor($r('app.color.sl_text_primary'))
          .placeholderColor($r('app.color.sl_text_tertiary'))
          .onChange((v: string) => {
            this.query = v;
          })
        if (this.query.length > 0) {
          SymbolGlyph($r('sys.symbol.xmark_circle_fill'))
            .fontSize(15)
            .fontColor([$r('app.color.sl_text_tertiary')])
            .onClick(() => {
              this.query = '';
            })
        }
      }
      .height(38)
      .margin({ left: 16, right: 16 })
      .padding({ left: 12, right: 10 })
      .borderRadius(19)
      .backgroundColor($r('app.color.sl_card_bg'))
      .border({ width: 0.5, color: $r('app.color.sl_card_border') })

      if (this.filtered().length === 0) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.clock_fill'),
            title: '暂无观看记录',
            subtitle: '看过的主播会自动保存于此，方便随时回访',
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else {
        Grid() {
          ForEach(this.filtered(), (rec: WatchInfo) => {
            GridItem() {
              Stack({ alignContent: Alignment.TopEnd }) {
                RoomCard({
                  room: rec.room,
                  subLabel: historyTimeLabel(rec.watchedAt),
                  onOpenRoom: this.onOpenRoom,
                })
                Button() {
                  SymbolGlyph($r('sys.symbol.xmark'))
                    .fontSize(11)
                    .fontColor(['#FFFFFF'])
                }
                .width(24)
                .height(24)
                .padding(0)
                .type(ButtonType.Circle)
                .backgroundColor('#99000000')
                .margin({ top: 7, right: 7 })
                .onClick(() => {
                  SyncCoordinator.shared().removeHistory(rec.room.site, rec.room.id);
                })
              }
            }
          }, (rec: WatchInfo) => `${rec.room.site}_${rec.room.id}_${rec.watchedAt}`)

          if (this.hasMore) {
            GridItem() {
              Button('加载更多')
                .width('60%')
                .height(40)
                .fontSize(13)
                .borderRadius(20)
                .backgroundColor($r('app.color.sl_card_bg'))
                .fontColor($r('app.color.sl_text_primary'))
                .border({ width: 0.5, color: $r('app.color.sl_card_border') })
                .onClick(() => this.load(false))
            }
            .columnStart(0)
            .columnEnd(this.gridCols - 1)
            .padding({ top: 6, bottom: 8 })
          }
        }
        .columnsTemplate(this.columnTemplate())
        .columnsGap(11)
        .rowsGap(11)
        .padding({ left: 12, right: 12, bottom: 16 })
        .layoutWeight(1)
        .width('100%')
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
  }
}
