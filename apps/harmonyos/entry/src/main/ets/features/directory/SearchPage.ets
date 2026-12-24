import {
  CardCoverRef,
  RoomInfo,
  errorLabel,
  getPlatformInfo,
  platformMediaRes,
  withAlpha,
} from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { EmptyStateView, IconCircleButton, RoomCard } from '../common/CommonViews';

@Component
export struct SearchPage {
  public onBack: () => void = () => {};
  public onOpenRoom: (room: RoomInfo) => void = () => {};

  @StorageProp('sl_grid_cols') gridCols: number = 2;

  @State private query: string = '';
  @State private activeSite: string = AppSettings.shared().siteOrder[0] ?? 'bilibili';
  @State private anchorMode: boolean = false;
  @State private rooms: RoomInfo[] = [];
  @State private covers: Map<string, CardCoverRef> = new Map();
  @State private searched: boolean = false;
  @State private loading: boolean = false;
  @State private errorText: string = '';
  private activeReq: number = 0;

  aboutToDisappear(): void {
    this.cancelSearch();
    NativeBridge.releaseCovers(this.covers);
  }

  private cancelSearch(): void {
    if (this.activeReq > 0) {
      NativeBridge.reqCancel(this.activeReq);
      NativeBridge.releaseHandle(this.activeReq);
      this.activeReq = 0;
    }
  }

  private async runSearch(): Promise<void> {
    const kw = this.query.trim();
    if (kw.length === 0) {
      return;
    }
    this.cancelSearch();
    const req = NativeBridge.reqNew();
    this.activeReq = req;
    this.loading = true;
    this.searched = true;
    this.errorText = '';
    try {
      const resolved = await NativeBridge.siteResolveShare(req, kw);
      if (this.activeReq !== req) {
        return;
      }
      if (resolved !== null) {
        this.loading = false;
        this.onOpenRoom(resolved);
        return;
      }
      const res = this.anchorMode
        ? await NativeBridge.siteSearchAnchors(req, this.activeSite, kw, 1)
        : await NativeBridge.siteSearch(req, this.activeSite, kw, 1);
      if (this.activeReq !== req) {
        NativeBridge.releaseCovers(res.covers);
        return;
      }
      this.covers = NativeBridge.mergeCovers(this.covers, res, true);
      this.rooms = res.rooms;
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

  build() {
    Column({ space: 10 }) {
      // 顶部搜索栏
      Row({ space: 8 }) {
        IconCircleButton({
          symbol: $r('sys.symbol.chevron_left'),
          iconSize: 20,
          btnSize: 36,
          onTap: () => this.onBack(),
        })

        Row({ space: 6 }) {
          SymbolGlyph($r('sys.symbol.magnifyingglass'))
            .fontSize(16)
            .fontColor([$r('app.color.sl_text_tertiary')])
          TextInput({ text: this.query, placeholder: '搜索关键词或粘贴分享链接' })
            .layoutWeight(1)
            .height(38)
            .backgroundColor(Color.Transparent)
            .padding({ left: 2, right: 2 })
            .fontColor($r('app.color.sl_text_primary'))
            .placeholderColor($r('app.color.sl_text_tertiary'))
            .onChange((v: string) => {
              this.query = v;
            })
            .onSubmit(() => this.runSearch())
          if (this.query.length > 0) {
            SymbolGlyph($r('sys.symbol.xmark_circle_fill'))
              .fontSize(16)
              .fontColor([$r('app.color.sl_text_tertiary')])
              .onClick(() => {
                this.query = '';
                this.cancelSearch();
                this.loading = false;
                NativeBridge.releaseCovers(this.covers);
                this.covers = new Map();
                this.rooms = [];
                this.searched = false;
                this.errorText = '';
              })
          }
        }
        .layoutWeight(1)
        .height(40)
        .padding({ left: 12, right: 10 })
        .borderRadius(20)
        .backgroundColor($r('app.color.sl_card_bg'))
        .border({ width: 0.5, color: $r('app.color.sl_card_border') })

        Button('搜索')
          .height(36)
          .padding({ left: 14, right: 14 })
          .fontSize(13)
          .fontWeight(FontWeight.Medium)
          .borderRadius(18)
          .backgroundColor(AppSettings.shared().accentColor)
          .fontColor('#FFFFFF')
          .onClick(() => this.runSearch())
      }
      .width('100%')
      .padding({ left: 14, right: 14, top: 10 })

      // 平台筛选胶囊（独占一行，完整展示全部平台）
      Scroll() {
        Row({ space: 8 }) {
          ForEach(AppSettings.shared().siteOrder, (site: string) => {
            Row({ space: 5 }) {
              Image(platformMediaRes(site))
                .width(15)
                .height(15)
                .borderRadius(4)
              Text(getPlatformInfo(site)?.name ?? site)
                .fontSize(12.5)
                .fontWeight(this.activeSite === site ? FontWeight.Bold : FontWeight.Medium)
                .fontColor(this.activeSite === site ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary'))
            }
            .height(32)
            .padding({ left: 10, right: 12 })
            .borderRadius(16)
            .backgroundColor(
              this.activeSite === site
                ? withAlpha(AppSettings.shared().accentColor, '1A')
                : $r('app.color.sl_card_bg')
            )
            .border({
              width: this.activeSite === site ? 1 : 0.5,
              color: this.activeSite === site
                ? withAlpha(AppSettings.shared().accentColor, '80')
                : $r('app.color.sl_card_border'),
            })
            .onClick(() => {
              this.activeSite = site;
              if (this.query.trim().length > 0) {
                this.runSearch();
              }
            })
          }, (site: string) => `${site}_${this.activeSite === site ? 1 : 0}`)
        }
        .padding({ left: 14, right: 14 })
      }
      .scrollable(ScrollDirection.Horizontal)
      .align(Alignment.Start)
      .scrollBar(BarState.Off)
      .width('100%')

      // 搜索类型分段切换（直播间 / 主播）
      Row({ space: 4 }) {
        Text('直播间')
          .layoutWeight(1)
          .textAlign(TextAlign.Center)
          .fontSize(12.5)
          .fontWeight(!this.anchorMode ? FontWeight.Bold : FontWeight.Medium)
          .fontColor(!this.anchorMode ? AppSettings.shared().accentColor : $r('app.color.sl_text_secondary'))
          .height(30)
          .borderRadius(15)
          .backgroundColor(!this.anchorMode ? $r('app.color.sl_card_bg') : Color.Transparent)
          .shadow(!this.anchorMode ? { radius: 4, color: '#0A000000', offsetY: 1 } : { radius: 0, color: Color.Transparent })
          .onClick(() => {
            if (this.anchorMode) {
              this.anchorMode = false;
              if (this.query.trim().length > 0) {
                this.runSearch();
              }
            }
          })
        Text('主播')
          .layoutWeight(1)
          .textAlign(TextAlign.Center)
          .fontSize(12.5)
          .fontWeight(this.anchorMode ? FontWeight.Bold : FontWeight.Medium)
          .fontColor(this.anchorMode ? AppSettings.shared().accentColor : $r('app.color.sl_text_secondary'))
          .height(30)
          .borderRadius(15)
          .backgroundColor(this.anchorMode ? $r('app.color.sl_card_bg') : Color.Transparent)
          .shadow(this.anchorMode ? { radius: 4, color: '#0A000000', offsetY: 1 } : { radius: 0, color: Color.Transparent })
          .onClick(() => {
            if (!this.anchorMode) {
              this.anchorMode = true;
              if (this.query.trim().length > 0) {
                this.runSearch();
              }
            }
          })
      }
      .padding(3)
      .borderRadius(18)
      .backgroundColor($r('app.color.sl_pill_bg'))
      .margin({ left: 14, right: 14 })

      if (this.loading) {
        Column({ space: 10 }) {
          LoadingProgress().width(32).height(32).color(AppSettings.shared().accentColor)
          Text('正在搜索…')
            .fontSize(12.5)
            .fontColor($r('app.color.sl_text_secondary'))
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else if (this.errorText.length > 0) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.ohos_wifi'),
            title: this.errorText,
            actionLabel: '重试',
            accentColor: AppSettings.shared().accentColor,
            onAction: () => this.runSearch(),
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else if (!this.searched) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.magnifyingglass'),
            title: '发现感兴趣的主播与直播',
            subtitle: '支持输入关键词，或直接粘贴四平台直播间分享链接',
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else if (this.rooms.length === 0) {
        Column() {
          EmptyStateView({
            symbol: $r('sys.symbol.magnifyingglass'),
            title: '未找到相关结果',
            subtitle: '可以尝试切换平台或更换关键词',
          })
        }
        .layoutWeight(1)
        .width('100%')
        .justifyContent(FlexAlign.Center)
      } else {
        Grid() {
          ForEach(this.rooms, (room: RoomInfo) => {
            GridItem() {
              RoomCard({ room: room, coverRef: this.covers.get(room.id), onOpenRoom: this.onOpenRoom })
            }
          }, (room: RoomInfo) => `${room.site}_${room.id}`)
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
