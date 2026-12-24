import { showToast } from '../common/Feedback';
import { errorLabel } from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { SectionLabel, SubPageHeader } from '../common/CommonViews';

@Component
export struct WebDavPage {
  public onBack: () => void = () => {};

  @State private url: string = AppSettings.shared().davUrl;
  @State private username: string = AppSettings.shared().davUsername;
  @State private passwordInput: string = '';
  @State private hasSavedPassword: boolean = AppSettings.shared().davHasPassword;
  @State private autoStart: boolean = AppSettings.shared().davAutoOnStart;
  @State private autoChange: boolean = AppSettings.shared().davAutoOnChange;
  @State private statusText: string = AppSettings.shared().davLastSyncSummary;
  @State private busy: boolean = false;

  aboutToAppear(): void {
    try {
      this.hasSavedPassword = NativeBridge.davHasPassword();
    } catch {
      // ignore
    }
  }

  private async saveAndTest(): Promise<void> {
    if (this.busy) {
      return;
    }
    this.busy = true;
    this.statusText = '正在测试连接…';
    const req = NativeBridge.reqNew();
    try {
      const info = await NativeBridge.davTestConnection(req, this.url, this.username, this.passwordInput);
      if (this.passwordInput.length > 0) {
        await NativeBridge.davSetPassword(this.passwordInput);
        this.passwordInput = '';
        this.hasSavedPassword = true;
      }
      AppSettings.shared().saveDavConfig(info.normalizedUrl, this.username, this.hasSavedPassword);
      this.url = info.normalizedUrl;
      this.statusText = info.isPlainHttp ? '连接成功（局域网明文 HTTP）' : '连接成功（HTTPS）';
      showToast(this.getUIContext(), 'WebDAV 配置已验证并保存');
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Network';
      this.statusText = `连接失败：${errorLabel(code)}`;
    } finally {
      NativeBridge.releaseHandle(req);
      this.busy = false;
    }
  }

  private async runSync(mode: string): Promise<void> {
    if (this.busy || !AppSettings.shared().davConfigured) {
      return;
    }
    this.busy = true;
    this.statusText = '正在同步…';
    const req = NativeBridge.reqNew();
    try {
      const res = await NativeBridge.davSync(
        req,
        SyncCoordinator.shared().library(),
        this.url,
        this.username,
        mode,
        false,
        null
      );
      if (res.kind === 'synced' && res.report !== undefined) {
        AppSettings.shared().recordDavSync(res.report.summary);
        SyncCoordinator.shared().notifyLibraryChanged();
        this.statusText = res.report.summary;
        showToast(this.getUIContext(), '同步完成');
      } else if (res.kind === 'needsLegacyExtraConfirm') {
        this.statusText = res.note ?? '远端包含旧版额外文件，请确认后再覆盖';
      }
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Network';
      this.statusText = `同步失败：${errorLabel(code)}`;
    } finally {
      NativeBridge.releaseHandle(req);
      this.busy = false;
    }
  }

  private async clearConfig(): Promise<void> {
    try {
      await NativeBridge.davClearPassword();
    } catch {
      // ignore
    }
    AppSettings.shared().clearDavConfig();
    this.url = '';
    this.username = '';
    this.passwordInput = '';
    this.hasSavedPassword = false;
    this.autoStart = false;
    this.autoChange = false;
    this.statusText = '已清除 WebDAV 配置';
  }

  build() {
    Column() {
      SubPageHeader({
        title: 'WebDAV 同步',
        subtitle: '支持 HTTPS 与内网局域网 HTTP',
        onBack: () => this.onBack(),
      })

      Scroll() {
        Column({ space: 12 }) {
          Row({ space: 10 }) {
            SymbolGlyph($r('sys.symbol.lock_shield_fill'))
              .fontSize(18)
              .fontColor([$r('app.color.sl_text_secondary')])
            Text('拒绝公网明文 HTTP 连接。密码通过 HUKS AES-256-GCM 硬件加密保存于本机。')
              .fontSize(12)
              .fontColor($r('app.color.sl_text_secondary'))
              .layoutWeight(1)
          }
          .padding(12)
          .borderRadius(14)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')

          SectionLabel({ label: '服务器配置' })
          Column({ space: 10 }) {
            TextInput({ text: this.url, placeholder: 'https://dav.example.com/simple_live/' })
              .height(44)
              .borderRadius(12)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .fontColor($r('app.color.sl_text_primary'))
              .placeholderColor($r('app.color.sl_text_tertiary'))
              .onChange((v: string) => {
                this.url = v;
              })

            TextInput({ text: this.username, placeholder: '用户名' })
              .height(44)
              .borderRadius(12)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .fontColor($r('app.color.sl_text_primary'))
              .placeholderColor($r('app.color.sl_text_tertiary'))
              .onChange((v: string) => {
                this.username = v;
              })

            TextInput({
              text: this.passwordInput,
              placeholder: this.hasSavedPassword ? '已保存加密密码（留空保持不变）' : '密码 / 应用专用口令',
            })
              .type(InputType.Password)
              .height(44)
              .borderRadius(12)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .fontColor($r('app.color.sl_text_primary'))
              .placeholderColor($r('app.color.sl_text_tertiary'))
              .onChange((v: string) => {
                this.passwordInput = v;
              })

            Button(this.busy ? '处理中…' : '测试连接并保存')
              .width('100%')
              .height(44)
              .borderRadius(22)
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .backgroundColor(AppSettings.shared().accentColor)
              .fontColor('#FFFFFF')
              .margin({ top: 2 })
              .onClick(() => this.saveAndTest())
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')

          SectionLabel({ label: '同步操作' })
          Column({ space: 10 }) {
            Button() {
              Row({ space: 6 }) {
                SymbolGlyph($r('sys.symbol.arrow_2_circlepath'))
                  .fontSize(16)
                  .fontColor(['#FFFFFF'])
                Text('一键双向同步').fontSize(14).fontWeight(FontWeight.Medium).fontColor('#FFFFFF')
              }
            }
            .width('100%')
            .height(44)
            .borderRadius(22)
            .backgroundColor(AppSettings.shared().accentColor)
            .onClick(() => this.runSync('bidirectional'))

            Row({ space: 10 }) {
              Button('推送覆盖远端')
                .layoutWeight(1)
                .height(40)
                .borderRadius(20)
                .fontSize(13)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .fontColor($r('app.color.sl_text_primary'))
                .onClick(() => {
                  this.getUIContext().showAlertDialog({
                    title: '确认推送覆盖',
                    message: '确定用本机列表覆盖远端 WebDAV 备份吗？',
                    primaryButton: { value: '取消', action: () => {} },
                    secondaryButton: { value: '覆盖', action: () => this.runSync('pushOverwrite') },
                  });
                })
              Button('拉取覆盖本机')
                .layoutWeight(1)
                .height(40)
                .borderRadius(20)
                .fontSize(13)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .fontColor($r('app.color.sl_text_primary'))
                .onClick(() => {
                  this.getUIContext().showAlertDialog({
                    title: '确认拉取覆盖',
                    message: '确定用远端备份覆盖本机关注、历史与屏蔽词吗？',
                    primaryButton: { value: '取消', action: () => {} },
                    secondaryButton: { value: '覆盖', action: () => this.runSync('pullOverwrite') },
                  });
                })
            }
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')

          SectionLabel({ label: '自动化' })
          Column() {
            Row() {
              Text('启动时自动同步')
                .fontSize(14.5)
                .fontColor($r('app.color.sl_text_primary'))
                .layoutWeight(1)
              Toggle({ type: ToggleType.Switch, isOn: this.autoStart })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((on: boolean) => {
                  this.autoStart = on;
                  AppSettings.shared().davAutoOnStart = on;
                  AppSettings.shared().saveAll();
                })
            }
            .width('100%')
            .padding({ left: 16, right: 14, top: 10, bottom: 10 })

            Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

            Row() {
              Text('本地变更后自动同步')
                .fontSize(14.5)
                .fontColor($r('app.color.sl_text_primary'))
                .layoutWeight(1)
              Toggle({ type: ToggleType.Switch, isOn: this.autoChange })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((on: boolean) => {
                  this.autoChange = on;
                  AppSettings.shared().davAutoOnChange = on;
                  AppSettings.shared().saveAll();
                })
            }
            .width('100%')
            .padding({ left: 16, right: 14, top: 10, bottom: 10 })
          }
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')

          if (this.statusText.length > 0) {
            Text(this.statusText)
              .fontSize(12.5)
              .fontColor($r('app.color.sl_text_secondary'))
              .padding({ left: 6, right: 6 })
              .width('100%')
          }

          Button('清除 WebDAV 配置')
            .width('100%')
            .height(44)
            .borderRadius(22)
            .fontSize(14)
            .fontWeight(FontWeight.Medium)
            .backgroundColor($r('app.color.sl_danger_bg'))
            .fontColor('#EF4444')
            .margin({ top: 4 })
            .onClick(() => this.clearConfig())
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
