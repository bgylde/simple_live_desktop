import { showToast } from '../common/Feedback';
import { AccountManager } from '../../core/AccountManager';
import {
  ALL_PLATFORMS,
  AccountSnapshot,
  PlatformInfo,
  getPlatformInfo,
  platformMediaRes,
  withAlpha,
} from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { IconCircleButton, QrCodeCanvas, SubPageHeader } from '../common/CommonViews';

@Component
export struct AccountsPage {
  public onBack: () => void = () => {};
  public onOpenWebLogin: (site: string, qrMode: boolean) => void = () => {};

  @State private snapshots: AccountSnapshot[] = [];
  @State private activeSheet: string = '';
  @State private sheetOpen: boolean = false;
  @State private cookieSite: string = 'bilibili';
  @State private cookieInput: string = '';

  @State private qrSide: number = 0;
  @State private qrModules: number[] = [];
  @State private qrSite: string = '';
  @State private qrStatusText: string = '';
  private qrReq: number = 0;
  private qrSession: number = 0;
  private qrPolling: boolean = false;

  private listener: () => void = () => this.reload();

  aboutToAppear(): void {
    AccountManager.shared().addListener(this.listener);
    this.reload();
  }

  aboutToDisappear(): void {
    AccountManager.shared().removeListener(this.listener);
    this.stopQrLogin();
  }

  private reload(): void {
    const out: AccountSnapshot[] = [];
    for (let i = 0; i < ALL_PLATFORMS.length; i++) {
      out.push(AccountManager.shared().getSnapshot(ALL_PLATFORMS[i].id));
    }
    this.snapshots = out;
  }

  private snapshotFor(site: string): AccountSnapshot {
    for (let i = 0; i < this.snapshots.length; i++) {
      if (this.snapshots[i].site === site) {
        return this.snapshots[i];
      }
    }
    return AccountManager.shared().getSnapshot(site);
  }

  private openQr(site: string): void {
    try {
      if (NativeBridge.accountWebConfig(site).nativeQr) {
        this.startQr(site);
      } else {
        this.onOpenWebLogin(site, true);
      }
    } catch {
      showToast(this.getUIContext(), '无法加载登录配置');
    }
  }

  private async startQr(site: string): Promise<void> {
    this.stopQrLogin();
    this.qrSite = site;
    this.activeSheet = 'qr';
    this.sheetOpen = true;
    this.qrStatusText = '正在生成二维码…';
    this.qrSide = 0;
    this.qrModules = [];
    const req = NativeBridge.reqNew();
    this.qrReq = req;
    try {
      const data = await NativeBridge.accountQrBegin(req, site);
      if (this.qrReq !== req) {
        NativeBridge.releaseHandle(data.session);
        return;
      }
      this.qrSession = data.session;
      this.qrSide = data.side;
      this.qrModules = data.modules;
      this.qrStatusText = `请使用${getPlatformInfo(site)?.name ?? site} App 扫码`;
      this.qrPolling = true;
      this.pollQr(req, data.session);
    } catch {
      if (this.qrReq === req) {
        this.stopQrLogin();
        this.qrStatusText = '获取二维码失败，请刷新或改用网页登录';
      }
    }
  }

  private async pollQr(req: number, session: number): Promise<void> {
    while (this.qrPolling && this.qrReq === req && this.qrSession === session) {
      await new Promise<void>((resolve) => setTimeout(resolve, 2500));
      if (!this.qrPolling || this.qrReq !== req) {
        return;
      }
      try {
        const status = await NativeBridge.accountQrPoll(req, session);
        if (this.qrReq !== req || this.qrSession !== session) {
          return;
        }
        if (status === 'scanned') {
          this.qrStatusText = '已扫码，请在手机端确认登录';
        } else if (status === 'confirmed') {
          this.qrStatusText = '登录成功';
          this.stopQrLogin();
          this.sheetOpen = false;
          this.activeSheet = '';
          AccountManager.shared().refreshFromRust();
          showToast(this.getUIContext(), `${getPlatformInfo(this.qrSite)?.name ?? this.qrSite}登录成功`);
          return;
        } else if (status === 'expired') {
          this.qrStatusText = '二维码已过期，请点击刷新';
          this.stopQrLogin();
          return;
        }
      } catch {
        if (this.qrReq === req) {
          this.stopQrLogin();
          this.qrStatusText = '未完成登录，请刷新或改用网页登录';
        }
        return;
      }
    }
  }

  private stopQrLogin(): void {
    this.qrPolling = false;
    this.qrSide = 0;
    this.qrModules = [];
    if (this.qrReq > 0) {
      NativeBridge.reqCancel(this.qrReq);
      NativeBridge.releaseHandle(this.qrReq);
      this.qrReq = 0;
    }
    if (this.qrSession > 0) {
      NativeBridge.releaseHandle(this.qrSession);
      this.qrSession = 0;
    }
  }

  private async submitCookie(): Promise<void> {
    const raw = this.cookieInput.trim();
    if (raw.length === 0) {
      return;
    }
    try {
      await AccountManager.shared().loginCookie(this.cookieSite, raw);
      this.cookieInput = '';
      this.sheetOpen = false;
      this.activeSheet = '';
      showToast(this.getUIContext(), '账号验证并加密保存成功');
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'InvalidInput';
      showToast(this.getUIContext(), AccountManager.formatAccountError(code));
    }
  }

  @Builder
  VerifyAction() {
    IconCircleButton({
      symbol: $r('sys.symbol.arrow_clockwise'),
      iconSize: 18,
      btnSize: 36,
      onTap: () => {
        AccountManager.shared().verifyAllInBackground();
        showToast(this.getUIContext(), '正在核验四平台账号…');
      },
    })
  }

  @Builder
  QrBuilder() {
    Column({ space: 16 }) {
      Text(`${getPlatformInfo(this.qrSite)?.name ?? this.qrSite}扫码登录`)
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor($r('app.color.sl_text_primary'))
      if (this.qrSide > 0) {
        QrCodeCanvas({ side: this.qrSide, modules: this.qrModules, cardSize: 210 })
      } else if (this.qrReq > 0) {
        Column() {
          LoadingProgress().width(38).height(38).color(AppSettings.shared().accentColor)
        }
        .width(238)
        .height(238)
        .borderRadius(18)
        .backgroundColor($r('app.color.sl_card_elevated'))
        .justifyContent(FlexAlign.Center)
      }
      Text(this.qrStatusText)
        .fontSize(13)
        .fontColor($r('app.color.sl_text_secondary'))
      Row({ space: 12 }) {
        Button('刷新二维码')
          .layoutWeight(1)
          .height(42)
          .borderRadius(21)
          .fontSize(13.5)
          .fontWeight(FontWeight.Medium)
          .backgroundColor(AppSettings.shared().accentColor)
          .fontColor('#FFFFFF')
          .onClick(() => this.startQr(this.qrSite))
        Button('关闭')
          .layoutWeight(1)
          .height(42)
          .borderRadius(21)
          .fontSize(13.5)
          .backgroundColor($r('app.color.sl_card_elevated'))
          .fontColor($r('app.color.sl_text_primary'))
          .onClick(() => {
            this.stopQrLogin();
            this.sheetOpen = false;
            this.activeSheet = '';
          })
      }
      .width('100%')
    }
    .padding(22)
    .width('100%')
  }

  @Builder
  CookieSheetBuilder() {
    Column({ space: 14 }) {
      Row({ space: 8 }) {
        Image(platformMediaRes(this.cookieSite)).width(26).height(26).borderRadius(7)
        Text(`输入 ${getPlatformInfo(this.cookieSite)?.name ?? this.cookieSite} Cookie`)
          .fontSize(17)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))
      }
      .width('100%')

      Row({ space: 8 }) {
        SymbolGlyph($r('sys.symbol.lock_shield_fill'))
          .fontSize(16)
          .fontColor([$r('app.color.sl_text_secondary')])
        Text(this.cookieSite === 'douyin' ? '支持完整登录 Cookie 或访客 ttwid，通过 HUKS 硬件加密存储。' : '凭据仅加密保存在本机 HUKS 密钥库，绝不写入日志或备份。')
          .fontSize(12)
          .fontColor($r('app.color.sl_text_secondary'))
          .layoutWeight(1)
      }
      .width('100%')
      .padding(12)
      .borderRadius(12)
      .backgroundColor($r('app.color.sl_card_elevated'))

      TextInput({ text: this.cookieInput, placeholder: '粘贴 Cookie 内容' })
        .type(InputType.Password)
        .height(44)
        .borderRadius(12)
        .backgroundColor($r('app.color.sl_card_elevated'))
        .fontColor($r('app.color.sl_text_primary'))
        .onChange((v: string) => {
          this.cookieInput = v;
        })

      Row({ space: 10 }) {
        Button('取消')
          .layoutWeight(1)
          .height(42)
          .borderRadius(21)
          .backgroundColor($r('app.color.sl_card_elevated'))
          .fontColor($r('app.color.sl_text_primary'))
          .onClick(() => {
            this.cookieInput = '';
            this.sheetOpen = false;
            this.activeSheet = '';
          })
        Button('验证并保存')
          .layoutWeight(1)
          .height(42)
          .borderRadius(21)
          .fontSize(13.5)
          .fontWeight(FontWeight.Medium)
          .backgroundColor(AppSettings.shared().accentColor)
          .fontColor('#FFFFFF')
          .onClick(() => this.submitCookie())
      }
      .width('100%')
    }
    .padding(20)
    .width('100%')
  }

  @Builder
  ActiveSheetBuilder() {
    if (this.activeSheet === 'qr') {
      this.QrBuilder()
    } else if (this.activeSheet === 'cookie') {
      this.CookieSheetBuilder()
    }
  }

  build() {
    Column() {
      SubPageHeader({
        title: '账号管理',
        subtitle: '凭据经 HUKS AES-256-GCM 加密保存在本机',
        onBack: () => this.onBack(),
        trailing: () => {
          this.VerifyAction();
        },
      })

      Scroll() {
        Column({ space: 12 }) {
          ForEach(ALL_PLATFORMS, (p: PlatformInfo) => {
            Column({ space: 12 }) {
              Row({ space: 12 }) {
                Image(platformMediaRes(p.id))
                  .width(42)
                  .height(42)
                  .borderRadius(12)
                Column({ space: 4 }) {
                  Text(p.name)
                    .fontSize(16)
                    .fontWeight(FontWeight.Bold)
                    .fontColor($r('app.color.sl_text_primary'))
                  Row({ space: 6 }) {
                    Row()
                      .width(6)
                      .height(6)
                      .borderRadius(3)
                      .backgroundColor(this.snapshotFor(p.id).state === 'authenticated' ? '#16A34A' : $r('app.color.sl_text_tertiary'))
                    Text(
                      this.snapshotFor(p.id).displayName !== null
                        ? `${AccountManager.stateLabel(this.snapshotFor(p.id))} · ${this.snapshotFor(p.id).displayName}`
                        : AccountManager.stateLabel(this.snapshotFor(p.id))
                    )
                      .fontSize(11.5)
                      .fontColor(this.snapshotFor(p.id).state === 'authenticated' ? '#16A34A' : $r('app.color.sl_text_secondary'))
                  }
                  .padding({ left: 8, right: 8, top: 2.5, bottom: 2.5 })
                  .borderRadius(8)
                  .backgroundColor(
                    this.snapshotFor(p.id).state === 'authenticated'
                      ? $r('app.color.sl_success_bg')
                      : $r('app.color.sl_pill_bg')
                  )
                }
                .layoutWeight(1)
                .alignItems(HorizontalAlign.Start)

                if (this.snapshotFor(p.id).state === 'authenticated') {
                  Button('退出')
                    .fontSize(12)
                    .height(30)
                    .padding({ left: 12, right: 12 })
                    .borderRadius(15)
                    .backgroundColor($r('app.color.sl_danger_bg'))
                    .fontColor('#EF4444')
                    .onClick(() => {
                      AccountManager.shared().signOut(p.id);
                    })
                }
              }
              .width('100%')

              Row({ space: 8 }) {
                Button() {
                  Row({ space: 4 }) {
                    SymbolGlyph($r('sys.symbol.qrcode'))
                      .fontSize(14)
                      .fontColor(['#FFFFFF'])
                    Text('扫码登录')
                      .fontSize(12)
                      .fontWeight(FontWeight.Medium)
                      .fontColor('#FFFFFF')
                  }
                }
                .height(36)
                .borderRadius(18)
                .layoutWeight(1)
                .backgroundColor(AppSettings.shared().accentColor)
                .onClick(() => this.openQr(p.id))

                Button('网页登录')
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .height(36)
                  .borderRadius(18)
                  .layoutWeight(1)
                  .backgroundColor($r('app.color.sl_card_elevated'))
                  .fontColor($r('app.color.sl_text_primary'))
                  .onClick(() => this.onOpenWebLogin(p.id, false))

                Button('Cookie')
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .height(36)
                  .borderRadius(18)
                  .layoutWeight(1)
                  .backgroundColor($r('app.color.sl_card_elevated'))
                  .fontColor($r('app.color.sl_text_primary'))
                  .onClick(() => {
                    this.cookieSite = p.id;
                    this.cookieInput = '';
                    this.activeSheet = 'cookie';
                    this.sheetOpen = true;
                  })
              }
              .width('100%')
            }
            .padding(16)
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .shadow({ radius: 10, color: '#0A000000', offsetY: 2 })
            .width('100%')
          }, (p: PlatformInfo) => `${p.id}_${this.snapshotFor(p.id).state}`)
        }
        .padding({ left: 16, right: 16, top: 4, bottom: 24 })
      }
      .align(Alignment.Top)
      .layoutWeight(1)
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
    .bindSheet($$this.sheetOpen, this.ActiveSheetBuilder(), {
      height: SheetSize.MEDIUM,
      backgroundColor: $r('app.color.sl_card_bg'),
      onDisappear: () => {
        this.stopQrLogin();
        this.activeSheet = '';
      },
    })
  }
}
