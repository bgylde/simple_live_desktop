import { webview } from '@kit.ArkWeb';
import { showToast } from '../common/Feedback';
import { AccountManager } from '../../core/AccountManager';
import { AppSettings } from '../../core/AppSettings';
import { NativeBridge } from '../../core/NativeBridge';
import { WebLoginConfig, getPlatformInfo } from '../../core/AppModels';
import { IconCircleButton } from '../common/CommonViews';

@Component
export struct PlatformWebLoginPage {
  @Prop site: string = 'bilibili';
  @Prop qrMode: boolean = false;
  public onDone: (loggedIn: boolean) => void = () => {};

  private webController: webview.WebviewController = new webview.WebviewController();
  @State private config: WebLoginConfig | null = null;
  @State private statusText: string = '隐私模式加载官方登录页…';
  @State private submitting: boolean = false;

  aboutToAppear(): void {
    try {
      this.config = NativeBridge.accountWebConfig(this.site);
    } catch {
      this.statusText = '无法加载登录配置';
    }
  }

  private hostAllowed(url: string): boolean {
    if (this.config === null) {
      return false;
    }
    try {
      const m = url.match(/^https:\/\/([^/:?#]+)/i);
      if (m === null) {
        return false;
      }
      const host = m[1].toLowerCase();
      for (let i = 0; i < this.config.allowedHosts.length; i++) {
        const allowed = this.config.allowedHosts[i].toLowerCase();
        if (host === allowed || host.endsWith('.' + allowed)) {
          return true;
        }
      }
      return false;
    } catch {
      return false;
    }
  }

  private async extractAndLogin(): Promise<void> {
    if (this.config === null || this.submitting) {
      return;
    }
    this.submitting = true;
    this.statusText = '正在验证登录态…';
    try {
      const pairs: string[] = [];
      for (let i = 0; i < this.config.cookieUrls.length; i++) {
        try {
          const raw = await webview.WebCookieManager.fetchCookie(this.config.cookieUrls[i], true);
          if (raw.length > 0) {
            pairs.push(raw);
          }
        } catch {
          // continue
        }
      }
      const merged = pairs.join('; ');
      if (!NativeBridge.accountValidateCookies(this.site, merged)) {
        this.statusText = '尚未检测到完整登录凭据，请在网页完成登录后重试';
        this.submitting = false;
        return;
      }
      const snap = await AccountManager.shared().loginCookie(this.site, merged);
      try {
        webview.WebCookieManager.clearAllCookiesSync(true);
      } catch {
        // ignore
      }
      showToast(this.getUIContext(), `已登录：${snap.displayName ?? getPlatformInfo(this.site)?.name ?? this.site}`);
      this.onDone(true);
    } catch {
      this.statusText = '验证失败，请确认登录成功后重试';
      this.submitting = false;
    }
  }

  build() {
    Column() {
      Row({ space: 10 }) {
        IconCircleButton({
          symbol: $r('sys.symbol.chevron_left'),
          iconSize: 20,
          btnSize: 36,
          onTap: () => {
            try {
              webview.WebCookieManager.clearAllCookiesSync(true);
            } catch {
              // ignore
            }
            this.onDone(false);
          },
        })

        Text(`${getPlatformInfo(this.site)?.name ?? this.site}${this.qrMode ? '扫码登录' : '网页登录'}`)
          .fontSize(16.5)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))
          .layoutWeight(1)
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })

        Button(this.submitting ? '核验中…' : '完成登录')
          .height(34)
          .padding({ left: 14, right: 14 })
          .fontSize(12.5)
          .fontWeight(FontWeight.Medium)
          .borderRadius(17)
          .backgroundColor(AppSettings.shared().accentColor)
          .fontColor('#FFFFFF')
          .onClick(() => this.extractAndLogin())
      }
      .width('100%')
      .padding({ left: 14, right: 14, top: 10, bottom: 8 })
      .backgroundColor($r('app.color.sl_card_bg'))

      Row({ space: 6 }) {
        SymbolGlyph($r('sys.symbol.lock_shield_fill'))
          .fontSize(13)
          .fontColor(['#10B981'])
        Text(this.statusText)
          .fontSize(11.5)
          .fontColor($r('app.color.sl_text_secondary'))
          .layoutWeight(1)
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .width('100%')
      .padding({ left: 14, right: 14, top: 6, bottom: 6 })
      .backgroundColor($r('app.color.sl_success_bg'))

      if (this.config !== null) {
        Web({
          src: this.qrMode ? this.config.qrLoginUrl : this.config.loginUrl,
          controller: this.webController,
          incognitoMode: true,
        })
          .onControllerAttached(() => {
            const ua = this.config?.userAgent;
            if (ua) {
              this.webController.setCustomUserAgent(ua);
            }
          })
          .zoomAccess(true)
          .javaScriptAccess(true)
          .domStorageAccess(true)
          .layoutWeight(1)
          .width('100%')
          .onLoadIntercept((event) => {
            const url = event.data.getRequestUrl();
            if (url.startsWith('https://') && !this.hostAllowed(url)) {
              return true;
            }
            return false;
          })
          .onPageEnd(() => {
            this.statusText = '登录完成后请点击右上角「完成登录」（退出即清理会话）';
          })
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
  }
}
