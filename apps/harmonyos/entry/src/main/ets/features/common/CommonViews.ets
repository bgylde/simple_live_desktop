import { image } from '@kit.ImageKit';
import {
  CardCoverRef,
  RoomInfo,
  audienceLabel,
  getPlatformInfo,
  platformMediaRes,
  sanitizeCoverUrl,
} from '../../core/AppModels';
import { NativeBridge } from '../../core/NativeBridge';

@Component
export struct IconCircleButton {
  public symbol: Resource = $r('sys.symbol.chevron_left');
  public iconSize: number = 18;
  public btnSize: number = 36;
  public tint: ResourceColor = $r('app.color.sl_text_primary');
  public bgColor: ResourceColor = $r('app.color.sl_icon_btn_bg');
  public onTap: () => void = () => {};

  build() {
    Button() {
      SymbolGlyph(this.symbol)
        .fontSize(this.iconSize)
        .fontColor([this.tint])
    }
    .width(this.btnSize)
    .height(this.btnSize)
    .padding(0)
    .type(ButtonType.Circle)
    .backgroundColor(this.bgColor)
    .onClick(() => this.onTap())
  }
}

@Component
export struct IconBadge {
  public symbol: Resource = $r('sys.symbol.gearshape_fill');
  public iconSize: number = 18;
  public boxSize: number = 34;
  public radius: number = 10;
  public tint: ResourceColor = $r('app.color.sl_text_primary');
  public bgColor: ResourceColor = $r('app.color.sl_pill_bg');

  build() {
    Row() {
      SymbolGlyph(this.symbol)
        .fontSize(this.iconSize)
        .fontColor([this.tint])
    }
    .width(this.boxSize)
    .height(this.boxSize)
    .borderRadius(this.radius)
    .backgroundColor(this.bgColor)
    .justifyContent(FlexAlign.Center)
    .alignItems(VerticalAlign.Center)
  }
}

@Component
export struct SubPageHeader {
  @Prop title: string = '';
  @Prop subtitle: string = '';
  public onBack: () => void = () => {};
  @BuilderParam trailing?: () => void;

  build() {
    Row({ space: 10 }) {
      IconCircleButton({
        symbol: $r('sys.symbol.chevron_left'),
        iconSize: 20,
        btnSize: 36,
        onTap: () => this.onBack(),
      })

      Column({ space: 1 }) {
        Text(this.title)
          .fontSize(18)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
        if (this.subtitle.length > 0) {
          Text(this.subtitle)
            .fontSize(11)
            .fontColor($r('app.color.sl_text_secondary'))
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
        }
      }
      .layoutWeight(1)
      .alignItems(HorizontalAlign.Start)

      if (this.trailing !== undefined) {
        this.trailing()
      }
    }
    .width('100%')
    .padding({ left: 16, right: 16, top: 10, bottom: 8 })
  }
}

@Component
export struct SectionLabel {
  @Prop label: string = '';

  build() {
    Text(this.label)
      .fontSize(12)
      .fontWeight(FontWeight.Medium)
      .fontColor($r('app.color.sl_text_secondary'))
      .width('100%')
      .padding({ left: 4, top: 4, bottom: 2 })
  }
}

@Component
export struct EmptyStateView {
  public symbol: Resource = $r('sys.symbol.dot_grid_2x2');
  @Prop title: string = '';
  @Prop subtitle: string = '';
  @Prop actionLabel: string = '';
  @Prop accentColor: string = '#3498DB';
  public onAction: () => void = () => {};

  build() {
    Column({ space: 12 }) {
      Row() {
        SymbolGlyph(this.symbol)
          .fontSize(28)
          .fontColor([$r('app.color.sl_text_tertiary')])
      }
      .width(68)
      .height(68)
      .borderRadius(34)
      .backgroundColor($r('app.color.sl_pill_bg'))
      .justifyContent(FlexAlign.Center)
      .alignItems(VerticalAlign.Center)

      Text(this.title)
        .fontSize(15)
        .fontWeight(FontWeight.Medium)
        .fontColor($r('app.color.sl_text_primary'))
        .textAlign(TextAlign.Center)

      if (this.subtitle.length > 0) {
        Text(this.subtitle)
          .fontSize(12.5)
          .fontColor($r('app.color.sl_text_secondary'))
          .textAlign(TextAlign.Center)
          .maxLines(2)
      }

      if (this.actionLabel.length > 0) {
        Button(this.actionLabel)
          .height(38)
          .padding({ left: 24, right: 24 })
          .fontSize(13.5)
          .fontWeight(FontWeight.Medium)
          .borderRadius(19)
          .backgroundColor(this.accentColor)
          .fontColor('#FFFFFF')
          .margin({ top: 4 })
          .onClick(() => this.onAction())
      }
    }
    .padding(24)
    .width('100%')
    .justifyContent(FlexAlign.Center)
    .alignItems(HorizontalAlign.Center)
  }
}

@Component
export struct QrCodeCanvas {
  @Prop @Watch('redraw') side: number = 0;
  @Prop @Watch('redraw') modules: number[] = [];
  @Prop cardSize: number = 220;

  private ctx: CanvasRenderingContext2D = new CanvasRenderingContext2D(new RenderingContextSettings(false));

  private redraw(): void {
    const s = this.side;
    if (s <= 0 || this.modules.length < s * s) {
      return;
    }
    const px = this.cardSize;
    this.ctx.fillStyle = '#FFFFFF';
    this.ctx.fillRect(0, 0, px, px);
    const cell = px / s;
    this.ctx.fillStyle = '#111827';
    for (let y = 0; y < s; y++) {
      for (let x = 0; x < s; x++) {
        if (this.modules[y * s + x] === 1) {
          this.ctx.fillRect(x * cell, y * cell, cell + 0.35, cell + 0.35);
        }
      }
    }
  }

  build() {
    Column() {
      Canvas(this.ctx)
        .width(this.cardSize)
        .height(this.cardSize)
        .backgroundColor('#FFFFFF')
        .onReady(() => this.redraw())
    }
    .padding(14)
    .borderRadius(18)
    .backgroundColor('#FFFFFF')
    .border({ width: 1, color: '#14000000' })
    .shadow({ radius: 16, color: '#14000000', offsetY: 6 })
  }
}

@Component
export struct RoomCard {
  @Prop room: RoomInfo = {
    site: 'bilibili',
    id: '',
    title: '',
    anchor: '',
    cover: '',
    avatar: '',
    online: 0,
    live: true,
  };
  public coverRef?: CardCoverRef;
  public showStatusBadge: boolean = false;
  @Prop subLabel: string = '';
  public onOpenRoom: (room: RoomInfo) => void = () => {};

  @State private coverPixelMap: image.PixelMap | null = null;
  private coverReq: number = 0;

  aboutToAppear(): void {
    this.loadTempCoverIfNeeded();
  }

  aboutToDisappear(): void {
    if (this.coverReq > 0) {
      NativeBridge.reqCancel(this.coverReq);
      NativeBridge.releaseHandle(this.coverReq);
      this.coverReq = 0;
    }
    if (this.coverPixelMap !== null) {
      try {
        this.coverPixelMap.release();
      } catch {
        // ignore
      }
      this.coverPixelMap = null;
    }
  }

  private async loadTempCoverIfNeeded(): Promise<void> {
    if (sanitizeCoverUrl(this.room.cover).length > 0 || this.coverRef === undefined || this.coverRef.handle <= 0) {
      return;
    }
    const req = NativeBridge.reqNew();
    this.coverReq = req;
    try {
      const bytes = await NativeBridge.readCardCover(req, this.coverRef.handle);
      if (this.coverReq !== req || bytes.byteLength === 0) {
        return;
      }
      const source = image.createImageSource(bytes);
      try {
        const pm = await source.createPixelMap();
        if (this.coverReq === req) {
          this.coverPixelMap = pm;
        } else {
          pm.release();
        }
      } finally {
        source.release();
      }
    } catch {
      // ignore cancelled/failed cover loads
    } finally {
      if (this.coverReq === req) {
        NativeBridge.releaseHandle(req);
        this.coverReq = 0;
      }
    }
  }

  build() {
    Column() {
      // 顶部 16:9 封面区域（贴合卡片圆角 + 底部渐变遮罩）
      Stack({ alignContent: Alignment.BottomStart }) {
        if (sanitizeCoverUrl(this.room.cover).length > 0) {
          Image(sanitizeCoverUrl(this.room.cover))
            .width('100%')
            .aspectRatio(16 / 9)
            .objectFit(ImageFit.Cover)
            .borderRadius({ topLeft: 14, topRight: 14 })
            .backgroundColor('#1A202C')
        } else if (this.coverPixelMap !== null) {
          Image(this.coverPixelMap)
            .width('100%')
            .aspectRatio(16 / 9)
            .objectFit(ImageFit.Cover)
            .borderRadius({ topLeft: 14, topRight: 14 })
            .backgroundColor('#1A202C')
        } else if (sanitizeCoverUrl(this.room.avatar).length > 0) {
          Image(sanitizeCoverUrl(this.room.avatar))
            .width('100%')
            .aspectRatio(16 / 9)
            .objectFit(ImageFit.Cover)
            .borderRadius({ topLeft: 14, topRight: 14 })
            .backgroundColor('#1A202C')
        } else {
          Column() {
            Image(platformMediaRes(this.room.site))
              .width(38)
              .height(38)
              .opacity(0.65)
          }
          .width('100%')
          .aspectRatio(16 / 9)
          .justifyContent(FlexAlign.Center)
          .borderRadius({ topLeft: 14, topRight: 14 })
          .backgroundColor('#1E2430')
        }

        // 底部柔和渐变暗角，保证徽章清晰可读
        Row()
          .width('100%')
          .height(42)
          .linearGradient({
            direction: GradientDirection.Bottom,
            colors: [['#00000000', 0.0], ['#B8000000', 1.0]],
          })

        // 左上角直播状态徽章（仅关注等页面开启）
        if (this.showStatusBadge) {
          Row({ space: 4 }) {
            Row()
              .width(6)
              .height(6)
              .borderRadius(3)
              .backgroundColor(this.room.live ? '#22C55E' : '#94A3B8')
            Text(this.room.live ? '直播中' : '未开播')
              .fontSize(10)
              .fontWeight(FontWeight.Medium)
              .fontColor('#FFFFFF')
          }
          .padding({ left: 7, right: 7, top: 3, bottom: 3 })
          .borderRadius(10)
          .backgroundColor(this.room.live ? '#CC0F172A' : '#B3334155')
          .position({ x: 7, y: 7 })
        }

        // 右下角人气数值徽章
        if (this.room.online > 0) {
          Row({ space: 3 }) {
            SymbolGlyph($r('sys.symbol.flame_fill'))
              .fontSize(10)
              .fontColor(['#E2E8F0'])
            Text(audienceLabel(this.room.online))
              .fontSize(10)
              .fontWeight(FontWeight.Medium)
              .fontColor('#FFFFFF')
          }
          .padding({ left: 6, right: 6, top: 2.5, bottom: 2.5 })
          .borderRadius(8)
          .backgroundColor('#99000000')
          .alignSelf(ItemAlign.End)
          .position({ right: 7, bottom: 6 })
        }
      }
      .width('100%')
      .clip(true)
      .borderRadius({ topLeft: 14, topRight: 14 })

      // 底部文字信息区
      Column({ space: 6 }) {
        Text(this.room.title.length > 0 ? this.room.title : this.room.anchor)
          .fontSize(13.5)
          .fontWeight(FontWeight.Medium)
          .fontColor($r('app.color.sl_text_primary'))
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
          .width('100%')

        Row({ space: 5 }) {
          Image(platformMediaRes(this.room.site))
            .width(15)
            .height(15)
            .borderRadius(4)
          Text(this.room.anchor.length > 0 ? this.room.anchor : (getPlatformInfo(this.room.site)?.shortName ?? this.room.site))
            .fontSize(11.5)
            .fontColor($r('app.color.sl_text_secondary'))
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .layoutWeight(1)
          if (this.subLabel.length > 0) {
            Text(this.subLabel)
              .fontSize(9.5)
              .fontColor($r('app.color.sl_text_secondary'))
              .padding({ left: 5, right: 5, top: 1.5, bottom: 1.5 })
              .borderRadius(6)
              .backgroundColor($r('app.color.sl_pill_bg'))
              .maxLines(1)
          }
        }
        .width('100%')
      }
      .padding({ left: 10, right: 10, top: 9, bottom: 10 })
      .width('100%')
    }
    .width('100%')
    .borderRadius(14)
    .backgroundColor($r('app.color.sl_card_bg'))
    .border({ width: 0.5, color: $r('app.color.sl_card_border') })
    .shadow({ radius: 10, color: '#0D000000', offsetY: 3 })
    .clip(true)
    .onClick(() => this.onOpenRoom(this.room))
  }
}
