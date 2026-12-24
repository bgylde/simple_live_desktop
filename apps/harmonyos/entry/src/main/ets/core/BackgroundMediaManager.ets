import { avSession } from '@kit.AVSessionKit';
import { backgroundTaskManager } from '@kit.BackgroundTasksKit';
import { wantAgent, common } from '@kit.AbilityKit';
import { PiPWindow } from '@kit.ArkUI';
import { deviceInfo } from '@kit.BasicServicesKit';
import { RoomInfo } from './AppModels';

export class BackgroundMediaManager {
  private static instance: BackgroundMediaManager | null = null;
  private session: avSession.AVSession | null = null;
  private pipController: PiPWindow.PiPController | null = null;
  private bgRunning: boolean = false;
  private pending: Promise<void> = Promise.resolve();
  private roomVersion: number = 0;

  public static shared(): BackgroundMediaManager {
    if (BackgroundMediaManager.instance === null) {
      BackgroundMediaManager.instance = new BackgroundMediaManager();
    }
    return BackgroundMediaManager.instance;
  }

  // 系统媒体会话和长时任务属于整个应用。先完成旧房间的释放，再启动新房间。
  private enqueue<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.pending.then(operation);
    this.pending = result.then(() => {}, () => {});
    return result;
  }

  public activateRoom(room: RoomInfo, onPlay: () => void, onPause: () => void): Promise<void> {
    const version = ++this.roomVersion;
    return this.enqueue(() => this.createSession(version, room, onPlay, onPause));
  }

  private async createSession(version: number, room: RoomInfo, onPlay: () => void, onPause: () => void): Promise<void> {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined || version !== this.roomVersion) {
      return;
    }
    // 旧版 2in1 缺少暂停回调和销毁接口，不创建无法完整释放的会话。
    if (deviceInfo.deviceType === '2in1' && deviceInfo.sdkApiVersion < 23) {
      return;
    }
    try {
      if (this.session === null) {
        if (canIUse('SystemCapability.Multimedia.AVSession.Core')) {
          this.session = await avSession.createAVSession(ctx, 'SimpleLivePlayer', 'video');
          this.session.on('play', () => {
            if (version === this.roomVersion) {
              onPlay();
            }
          });
          this.session.on('pause', () => {
            if (version === this.roomVersion) {
              onPause();
            }
          });
        } else {
          return;
        }
      }
      await this.session.setAVMetadata({
        assetId: `${room.site}_${room.id}`,
        title: room.title.length > 0 ? room.title : room.anchor,
        artist: room.anchor,
      });
      await this.session.activate();
      await this.session.setAVPlaybackState({
        state: avSession.PlaybackState.PLAYBACK_STATE_PLAY,
      });
    } catch {
      // 设备或模拟器可能不支持 AVSession
    }
  }

  public updatePlayingState(playing: boolean): Promise<void> {
    return this.enqueue(() => this.setPlayingState(playing));
  }

  private async setPlayingState(playing: boolean): Promise<void> {
    if (this.session === null) {
      return;
    }
    try {
      await this.session.setAVPlaybackState({
        state: playing
          ? avSession.PlaybackState.PLAYBACK_STATE_PLAY
          : avSession.PlaybackState.PLAYBACK_STATE_PAUSE,
      });
    } catch {
      // ignore
    }
  }

  public setBackgroundAudio(enabled: boolean): Promise<boolean> {
    return this.enqueue(() => this.changeBackgroundAudio(enabled));
  }

  private async changeBackgroundAudio(enabled: boolean): Promise<boolean> {
    if (this.bgRunning === enabled) {
      return this.bgRunning;
    }
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return this.bgRunning;
    }
    try {
      if (!enabled) {
        await backgroundTaskManager.stopBackgroundRunning(ctx);
        this.bgRunning = false;
        return false;
      }
      const info: wantAgent.WantAgentInfo = {
        wants: [
          {
            bundleName: ctx.abilityInfo.bundleName,
            abilityName: ctx.abilityInfo.name,
          },
        ],
        actionType: wantAgent.OperationType.START_ABILITY,
        requestCode: 0,
        wantAgentFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG],
      };
      const agent = await wantAgent.getWantAgent(info);
      await backgroundTaskManager.startBackgroundRunning(
        ctx,
        backgroundTaskManager.BackgroundMode.AUDIO_PLAYBACK,
        agent
      );
      this.bgRunning = true;
    } catch {
      // 保留上一次系统确认的状态。
    }
    return this.bgRunning;
  }

  public static supportsPiP(): boolean {
    if (deviceInfo.deviceType === '2in1' && deviceInfo.sdkApiVersion < 20) {
      return false;
    }
    if (canIUse('SystemCapability.Window.SessionManager')) {
      return PiPWindow.isPiPEnabled();
    }
    return false;
  }

  public startPiP(xComponentController: XComponentController, width: number, height: number): Promise<boolean> {
    return this.enqueue(() => this.openPiP(xComponentController, width, height));
  }

  private async openPiP(xComponentController: XComponentController, width: number, height: number): Promise<boolean> {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return false;
    }
    try {
      if (!BackgroundMediaManager.supportsPiP()) {
        return false;
      }
      const config: PiPWindow.PiPConfiguration = {
        context: ctx,
        componentController: xComponentController,
        templateType: PiPWindow.PiPTemplateType.VIDEO_LIVE,
        contentWidth: width > 0 ? width : 1280,
        contentHeight: height > 0 ? height : 720,
      };
      if (canIUse('SystemCapability.Window.SessionManager')) {
        const controller = await PiPWindow.create(config);
        await controller.startPiP();
        this.pipController = controller;
        return true;
      }
      return false;
    } catch {
      return false;
    }
  }

  private async stopPiP(): Promise<void> {
    if (this.pipController !== null) {
      try {
        if (canIUse('SystemCapability.Window.SessionManager')) {
          await this.pipController.stopPiP();
        }
      } catch {
        // ignore
      }
      this.pipController = null;
    }
  }

  public deactivate(): Promise<void> {
    this.roomVersion++;
    return this.enqueue(() => this.releaseSession());
  }

  private async releaseSession(): Promise<void> {
    await this.stopPiP();
    await this.changeBackgroundAudio(false);
    if (this.session !== null) {
      try {
        await this.session.deactivate();
      } catch {
        // 即使会话未激活，也要释放已创建的实例。
      }
      try {
        if (canIUse('SystemCapability.Multimedia.AVSession.Core')) {
          await this.session.destroy();
        }
      } catch {
        // ignore
      }
      this.session = null;
    }
  }
}
