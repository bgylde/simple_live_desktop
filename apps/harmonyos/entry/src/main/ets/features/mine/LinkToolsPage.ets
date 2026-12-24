import { showToast } from '../common/Feedback';
import { ALL_PLATFORMS, PlatformInfo, RoomInfo, errorLabel, platformMediaRes } from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { SubPageHeader } from '../common/CommonViews';

@Component
export struct LinkToolsPage {
  public onBack: () => void = () => {};
  public onOpenRoom: (room: RoomInfo) => void = () => {};

  @State private input: string = '';
  @State private status: string = '';
  @State private loading: boolean = false;

  private async resolve(): Promise<void> {
    const text = this.input.trim();
    if (text.length === 0) {
      return;
    }
    this.loading = true;
    this.status = '正在解析…';
    const req = NativeBridge.reqNew();
    try {
      const room = await NativeBridge.siteResolveShare(req, text);
      if (room === null) {
        this.status = '未识别出有效的直播间分享链接';
      } else {
        this.status = '';
        this.onOpenRoom(room);
      }
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'InvalidInput';
      this.status = errorLabel(code);
      showToast(this.getUIContext(), this.status);
    } finally {
      NativeBridge.releaseHandle(req);
      this.loading = false;
    }
  }

  build() {
    Column() {
      SubPageHeader({
        title: '链接解析',
        subtitle: '粘贴分享链接或文案直达直播间',
        onBack: () => this.onBack(),
      })

      Scroll() {
        Column({ space: 14 }) {
          Column({ space: 12 }) {
            Text('支持的平台')
              .fontSize(13)
              .fontWeight(FontWeight.Medium)
              .fontColor($r('app.color.sl_text_secondary'))
              .width('100%')
            Row({ space: 12 }) {
              ForEach(ALL_PLATFORMS, (p: PlatformInfo) => {
                Column({ space: 5 }) {
                  Image(platformMediaRes(p.id))
                    .width(34)
                    .height(34)
                    .borderRadius(9)
                  Text(p.shortName)
                    .fontSize(11)
                    .fontColor($r('app.color.sl_text_secondary'))
                }
                .layoutWeight(1)
              }, (p: PlatformInfo) => p.id)
            }
            .width('100%')
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')

          Column({ space: 12 }) {
            TextArea({ text: this.input, placeholder: '在此粘贴直播间 URL 或 App 分享文案…' })
              .height(140)
              .borderRadius(14)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .fontColor($r('app.color.sl_text_primary'))
              .placeholderColor($r('app.color.sl_text_tertiary'))
              .onChange((v: string) => {
                this.input = v;
              })

            Button() {
              Row({ space: 6 }) {
                SymbolGlyph($r('sys.symbol.link'))
                  .fontSize(16)
                  .fontColor(['#FFFFFF'])
                Text(this.loading ? '解析中…' : '解析并进入直播间')
                  .fontSize(14.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor('#FFFFFF')
              }
            }
            .width('100%')
            .height(46)
            .borderRadius(23)
            .backgroundColor(AppSettings.shared().accentColor)
            .onClick(() => this.resolve())

            if (this.status.length > 0) {
              Text(this.status)
                .fontSize(12.5)
                .fontColor($r('app.color.sl_text_secondary'))
                .width('100%')
            }
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')
        }
        .padding({ left: 16, right: 16, top: 4, bottom: 24 })
      }
      .align(Alignment.Top)
      .layoutWeight(1)
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
  }
}
