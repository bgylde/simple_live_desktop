import { UIAbility, AbilityConstant, Want, ConfigurationConstant } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';
import { pasteboard } from '@kit.BasicServicesKit';
import { NativeBridge } from '../core/NativeBridge';
import { AppSettings } from '../core/AppSettings';
import { AdaptiveLayout } from '../core/AdaptiveLayout';
import { registerClipboardWriter } from '../core/AppModels';
import { SyncCoordinator } from '../core/SyncCoordinator';
import { AccountManager } from '../core/AccountManager';

export default class EntryAbility extends UIAbility {
  private initPromise: Promise<void> = Promise.resolve();

  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    AppStorage.setOrCreate('sl_ability_ctx', this.context);
    AppStorage.setOrCreate('sl_files_dir', this.context.filesDir);
    try {
      NativeBridge.init(this.context.filesDir);
      NativeBridge.setClipboardCallback((url: string) => {
        try {
          const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, url);
          pasteboard.getSystemPasteboard().setData(data);
        } catch {
          // ignore
        }
      });
      registerClipboardWriter((text: string) => {
        const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text);
        pasteboard.getSystemPasteboard().setData(data);
      });
    } catch {
      // handled gracefully in UI
    }
    this.initPromise = this.initServices();
  }

  private async initServices(): Promise<void> {
    try {
      await AppSettings.shared().init(this.context);
      AppSettings.shared().setThemeListener(() => this.applyColorMode());
      this.applyColorMode();
      await SyncCoordinator.shared().init(this.context.filesDir);
      AccountManager.shared().restoreAllInBackground();
      if (AppSettings.shared().davConfigured && AppSettings.shared().davAutoOnStart) {
        SyncCoordinator.shared().syncWebDavAuto('启动自动同步');
      }
    } catch {
      // ignore
    }
  }

  public applyColorMode(): void {
    const mode = AppSettings.shared().themeMode;
    try {
      if (mode === 1) {
        this.context.getApplicationContext().setColorMode(ConfigurationConstant.ColorMode.COLOR_MODE_LIGHT);
      } else if (mode === 2) {
        this.context.getApplicationContext().setColorMode(ConfigurationConstant.ColorMode.COLOR_MODE_DARK);
      } else {
        this.context.getApplicationContext().setColorMode(ConfigurationConstant.ColorMode.COLOR_MODE_NOT_SET);
      }
    } catch {
      // ignore
    }
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.getMainWindow().then((win: window.Window) => {
      AdaptiveLayout.shared().attachWindow(win);
      AppStorage.setOrCreate('sl_window', win);
      AppStorage.setOrCreate('sl_ability_ctx', this.context);
    }).catch(() => {});

    this.initPromise.finally(() => {
      windowStage.loadContent('pages/Index', () => {
        // loaded
      });
    });
  }

  onForeground(): void {
    SyncCoordinator.shared().setForeground(true);
    AccountManager.shared().verifyAllInBackground();
  }

  onBackground(): void {
    SyncCoordinator.shared().setForeground(false);
  }
}
