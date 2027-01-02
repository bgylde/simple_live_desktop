import { showToast } from '../common/Feedback';
import { scanBarcode } from '@kit.ScanKit';
import { common } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import {
  LanApprovalInfo,
  LanPeerInfo,
  LanStatus,
  errorLabel,
  parseLanAddress,
  withAlpha,
} from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { IconCircleButton, QrCodeCanvas, SectionLabel, SubPageHeader } from '../common/CommonViews';

@Component
export struct LanSyncPage {
  public onBack: () => void = () => {};

  @State private status: LanStatus = {
    receiving: false,
    discovering: false,
    devices: 0,
    pending: 0,
    addresses: [],
  };
  @State private devices: LanPeerInfo[] = [];
  @State private qrSide: number = 0;
  @State private qrModules: number[] = [];
  @State private manualAddress: string = '';
  @State private askBeforeWrite: boolean = AppSettings.shared().lanAskBeforeWrite;
  @State private notice: string = '';
  @State private approval: LanApprovalInfo | null = null;
  @State private syncing: boolean = false;

  private receiver: number = 0;
  private receiverVersion: number = 0;
  private pollTimer: number = -1;
  private accountPullShown: boolean = false;

  aboutToAppear(): void {
    SyncCoordinator.shared().setLanVisibilityListener((visible: boolean) => {
      if (visible) {
        this.startReceiver();
      } else {
        this.stopReceiver();
      }
    });
  }

  aboutToDisappear(): void {
    SyncCoordinator.shared().setLanVisibilityListener(null);
    this.stopReceiver();
  }

  private async startReceiver(): Promise<void> {
    const version = ++this.receiverVersion;
    const lib = SyncCoordinator.shared().library();
    if (lib <= 0) {
      this.notice = '数据库尚未就绪';
      return;
    }
    try {
      const name = deviceInfo.marketName.length > 0 ? deviceInfo.marketName : 'HarmonyOS';
      const receiver = await NativeBridge.lanStartV2(lib, name, 'harmonyos', '1.3.0', this.askBeforeWrite);
      if (version !== this.receiverVersion) {
        NativeBridge.releaseHandle(receiver);
        return;
      }
      this.receiver = receiver;
      this.pollOnce();
    } catch (e) {
      if (version !== this.receiverVersion) {
        return;
      }
      const code = e instanceof BridgeError ? e.code : 'Network';
      this.notice = `启动局域网监听失败：${errorLabel(code)}`;
    }
  }

  private stopReceiver(): void {
    this.receiverVersion++;
    if (this.pollTimer >= 0) {
      clearTimeout(this.pollTimer);
      this.pollTimer = -1;
    }
    if (this.receiver > 0) {
      const r = this.receiver;
      this.receiver = 0;
      // Rust 句柄释放时同步停止监听。
      NativeBridge.releaseHandle(r);
    }
    for (let i = 0; i < this.devices.length; i++) {
      NativeBridge.releaseHandle(this.devices[i].handle);
    }
    this.devices = [];
    this.status = { receiving: false, discovering: false, devices: 0, pending: 0, addresses: [] };
    this.approval = null;
    this.qrSide = 0;
    this.qrModules = [];
  }

  private async pollOnce(): Promise<void> {
    if (this.receiver <= 0) {
      return;
    }
    const r = this.receiver;
    try {
      const st = await NativeBridge.lanStatus(r);
      if (this.receiver !== r) {
        return;
      }
      this.status = st;
      if (st.addresses.length > 0 && this.qrSide === 0) {
        const qr = await NativeBridge.encodeQr(st.addresses.join(';'));
        if (this.receiver !== r) {
          return;
        }
        this.qrSide = qr.side;
        this.qrModules = qr.modules;
      }
      const nextDevices = await NativeBridge.lanDevices(r);
      if (this.receiver !== r) {
        nextDevices.forEach((peer: LanPeerInfo) => NativeBridge.releaseHandle(peer.handle));
        return;
      }
      for (let i = 0; i < this.devices.length; i++) {
        NativeBridge.releaseHandle(this.devices[i].handle);
      }
      this.devices = nextDevices;

      const synced = await NativeBridge.lanPollSyncedEvents(r);
      if (this.receiver !== r) {
        return;
      }
      if (synced.length > 0) {
        const last = synced[synced.length - 1];
        this.notice = `已与 ${last.deviceName} 同步：${last.report.summary}`;
        SyncCoordinator.shared().recordSyncedReport(last.report);
        SyncCoordinator.shared().notifyLibraryChanged();
      }

      const app = await NativeBridge.lanPeekApproval(r);
      if (this.receiver !== r) {
        return;
      }
      this.approval = app;

      const pull = await NativeBridge.lanPeekAccountPull(r);
      if (this.receiver !== r) {
        return;
      }
      if (pull !== null && !this.accountPullShown) {
        this.accountPullShown = true;
        const dev = String(pull['deviceName'] ?? '局域网设备');
        const ip = String(pull['sourceIp'] ?? '');
        const site = String(pull['site'] ?? '');
        this.getUIContext().showAlertDialog({
          title: '账号同步请求',
          cancel: () => {
            this.accountPullShown = false;
            NativeBridge.lanRespondAccountPull(r, false).catch(() => {});
          },
          message: `${dev}（${ip}）请求同步你的 ${site} 账号，是否允许？`,
          primaryButton: {
            value: '拒绝',
            action: () => {
              this.accountPullShown = false;
              NativeBridge.lanRespondAccountPull(r, false).catch(() => {});
            },
          },
          secondaryButton: {
            value: '允许回传',
            action: async () => {
              this.accountPullShown = false;
              try {
                const sent = await NativeBridge.lanRespondAccountPull(r, true);
                showToast(this.getUIContext(), sent ? '已允许并回传账号' : '本机未登录该平台账号');
              } catch {
                showToast(this.getUIContext(), '回传账号失败');
              }
            },
          },
        });
      } else if (pull === null) {
        this.accountPullShown = false;
      }

      const incoming = await NativeBridge.lanReceiveNextV3(r, SyncCoordinator.shared().library());
      if (incoming !== null) {
        if (this.receiver !== r) {
          NativeBridge.releaseHandle(incoming.account ?? 0);
          NativeBridge.releaseHandle(incoming.config ?? 0);
          NativeBridge.releaseHandle(incoming.summary?.plan ?? 0);
          return;
        }
        if (incoming.kind === 'webDavConfig' && incoming.config !== undefined) {
          this.promptAcceptWebDav(incoming.config, incoming.url ?? '', incoming.username ?? '');
        } else if (incoming.kind === 'account' && incoming.account !== undefined) {
          this.promptAcceptAccount(incoming.account, incoming.site ?? '');
        } else if (incoming.kind === 'list' && incoming.summary !== undefined) {
          const sum = incoming.summary;
          if (!sum.requestedOverlay && sum.canMerge && !this.askBeforeWrite) {
            try {
              await NativeBridge.libMerge(SyncCoordinator.shared().library(), sum.plan);
            } finally {
              NativeBridge.releaseHandle(sum.plan);
            }
            SyncCoordinator.shared().notifyLibraryChanged();
            showToast(this.getUIContext(), `已自动合并来自 ${sum.sourceIp ?? '局域网'} 的列表`);
          } else {
            this.promptIncomingList(sum.plan, sum.sourceIp ?? '', sum.requestedOverlay);
          }
        }
      }
    } catch {
      // ignore transient polling error
    } finally {
      if (this.receiver === r) {
        this.pollTimer = setTimeout(() => this.pollOnce(), 1500);
      }
    }
  }

  private promptIncomingList(plan: number, sourceIp: string, overlay: boolean): void {
    this.getUIContext().showAlertDialog({
      title: overlay ? '确认覆盖列表' : '确认接收列表',
      cancel: () => NativeBridge.releaseHandle(plan),
      message: `收到来自 ${sourceIp} 的数据${overlay ? '（请求覆盖本机列表）' : ''}，是否写入本机？`,
      primaryButton: {
        value: '忽略',
        action: () => NativeBridge.releaseHandle(plan),
      },
      secondaryButton: {
        value: overlay ? '确认覆盖' : '合并写入',
        action: async () => {
          try {
            if (overlay) {
              const rep = await NativeBridge.libPrepareReplacement(plan);
              try {
                await NativeBridge.libReplace(SyncCoordinator.shared().library(), rep);
              } finally {
                NativeBridge.releaseHandle(rep);
              }
            } else {
              await NativeBridge.libMerge(SyncCoordinator.shared().library(), plan);
            }
            SyncCoordinator.shared().notifyLibraryChanged();
            showToast(this.getUIContext(), '写入成功');
          } catch {
            showToast(this.getUIContext(), '写入失败');
          } finally {
            NativeBridge.releaseHandle(plan);
          }
        },
      },
    });
  }

  private promptAcceptAccount(accountHandle: number, site: string): void {
    this.getUIContext().showAlertDialog({
      title: '确认接收账号',
      cancel: () => NativeBridge.releaseHandle(accountHandle),
      message: `收到局域网推送的 ${site} 账号凭据，是否核验并加密保存到本机？`,
      primaryButton: {
        value: '拒绝',
        action: () => NativeBridge.releaseHandle(accountHandle),
      },
      secondaryButton: {
        value: '接收并保存',
        action: async () => {
          const req = NativeBridge.reqNew();
          try {
            const pending = await NativeBridge.lanVerifyAccount(req, accountHandle);
            try {
              await NativeBridge.lanAcceptAccount(pending.pending);
            } finally {
              NativeBridge.releaseHandle(pending.pending);
            }
            showToast(this.getUIContext(), `已保存账号：${pending.displayName}`);
          } catch {
            showToast(this.getUIContext(), '账号核验失败');
          } finally {
            NativeBridge.releaseHandle(accountHandle);
            NativeBridge.releaseHandle(req);
          }
        },
      },
    });
  }

  private promptAcceptWebDav(configHandle: number, url: string, username: string): void {
    this.getUIContext().showAlertDialog({
      title: '确认接收 WebDAV 配置',
      cancel: () => NativeBridge.releaseHandle(configHandle),
      message: `收到 WebDAV 地址：${url}\n用户名：${username}\n是否覆盖本机配置并加密保存密码？`,
      primaryButton: {
        value: '忽略',
        action: () => NativeBridge.releaseHandle(configHandle),
      },
      secondaryButton: {
        value: '保存配置',
        action: async () => {
          try {
            await NativeBridge.lanAcceptWebDavConfig(configHandle);
            AppSettings.shared().saveDavConfig(url, username, true);
            showToast(this.getUIContext(), 'WebDAV 配置已加密保存');
          } catch {
            showToast(this.getUIContext(), '保存 WebDAV 配置失败');
          } finally {
            NativeBridge.releaseHandle(configHandle);
          }
        },
      },
    });
  }

  private async scanPeerQr(): Promise<void> {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    if (canIUse('SystemCapability.Multimedia.Scan.ScanBarcode')) {
      try {
        const res = await scanBarcode.startScanForResult(ctx);
        const addr = parseLanAddress(res.originalValue);
        if (addr !== null) {
          this.manualAddress = addr;
          await this.syncWithAddress(addr);
        } else {
          showToast(this.getUIContext(), '二维码中未包含有效的局域网 IP');
        }
      } catch {
        showToast(this.getUIContext(), '当前设备暂不支持扫码，请手动输入 IP');
      }
    }
  }

  private async syncWithAddress(raw: string): Promise<void> {
    const addr = parseLanAddress(raw);
    if (addr === null) {
      showToast(this.getUIContext(), '请输入有效的局域网 IPv4 地址');
      return;
    }
    this.syncing = true;
    const req = NativeBridge.reqNew();
    try {
      const peer = await NativeBridge.lanPeer(req, addr);
      await this.syncWithPeer(peer, req);
      NativeBridge.releaseHandle(peer.handle);
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Network';
      showToast(this.getUIContext(), `连接失败：${errorLabel(code)}`);
    } finally {
      NativeBridge.releaseHandle(req);
      this.syncing = false;
    }
  }

  private async syncWithPeer(peer: LanPeerInfo, existingReq?: number): Promise<void> {
    const req = existingReq ?? NativeBridge.reqNew();
    try {
      const name = deviceInfo.marketName.length > 0 ? deviceInfo.marketName : 'HarmonyOS';
      const report = await NativeBridge.lanSyncV2(
        req,
        peer.handle,
        SyncCoordinator.shared().library(),
        { favorites: true, history: true, keywords: true },
        'bidirectional',
        name,
        'harmonyos',
        '1.3.0'
      );
      this.notice = `与 ${peer.info.name} 同步完成：${report.summary}`;
      SyncCoordinator.shared().recordSyncedReport(report);
      SyncCoordinator.shared().notifyLibraryChanged();
      showToast(this.getUIContext(), '双向同步完成');
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Network';
      showToast(this.getUIContext(), `同步失败：${errorLabel(code)}`);
    } finally {
      if (existingReq === undefined) {
        NativeBridge.releaseHandle(req);
      }
    }
  }

  private async pullAccountFromPeer(peer: LanPeerInfo, site: string): Promise<void> {
    const label = site === 'bilibili' ? 'B站' : site === 'douyin' ? '抖音' : site;
    const req = NativeBridge.reqNew();
    const name = deviceInfo.marketName.length > 0 ? deviceInfo.marketName : 'HarmonyOS';
    showToast(this.getUIContext(), `已向 ${peer.info.name} 请求同步 ${label} 账号，等待对方确认…`);
    try {
      const res = await NativeBridge.lanPullSiteAccount(req, peer.handle, site, name);
      const handle = Number(res['account'] ?? 0);
      if (handle > 0) {
        this.promptAcceptAccount(handle, String(res['site'] ?? site));
      } else {
        showToast(this.getUIContext(), `对端未返回可用的 ${label} 账号`);
      }
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Network';
      showToast(this.getUIContext(), `拉取 ${label} 账号失败：${errorLabel(code)}`);
    } finally {
      NativeBridge.releaseHandle(req);
    }
  }

  @Builder
  RefreshAction() {
    IconCircleButton({
      symbol: $r('sys.symbol.arrow_clockwise'),
      iconSize: 18,
      btnSize: 36,
      onTap: () => {
        if (this.receiver > 0) {
          NativeBridge.lanRefresh(this.receiver);
        }
      },
    })
  }

  build() {
    Column() {
      SubPageHeader({
        title: '局域网同步',
        subtitle: '离开或退后台自动关闭监听',
        onBack: () => this.onBack(),
        trailing: () => {
          this.RefreshAction();
        },
      })

      Scroll() {
        Column({ space: 14 }) {
          if (this.approval !== null) {
            Column({ space: 10 }) {
              Text(`来自 ${this.approval.deviceName} (${this.approval.sourceIp}) 的同步请求`)
                .fontSize(14)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
              Row({ space: 10 }) {
                Button('拒绝')
                  .layoutWeight(1)
                  .height(38)
                  .borderRadius(19)
                  .backgroundColor($r('app.color.sl_danger_bg'))
                  .fontColor('#EF4444')
                  .onClick(() => {
                    NativeBridge.lanRespondApproval(this.receiver, false);
                    this.approval = null;
                  })
                Button('允许同步')
                  .layoutWeight(1)
                  .height(38)
                  .borderRadius(19)
                  .backgroundColor(AppSettings.shared().accentColor)
                  .fontColor('#FFFFFF')
                  .onClick(() => {
                    NativeBridge.lanRespondApproval(this.receiver, true);
                    this.approval = null;
                  })
              }
            }
            .padding(14)
            .borderRadius(16)
            .backgroundColor(withAlpha(AppSettings.shared().accentColor, '1A'))
            .border({ width: 0.5, color: withAlpha(AppSettings.shared().accentColor, '44') })
            .width('100%')
          }

          // 本机二维码卡片
          Column({ space: 12 }) {
            Row({ space: 6 }) {
              Row()
                .width(8)
                .height(8)
                .borderRadius(4)
                .backgroundColor(this.status.receiving ? '#22C55E' : '#F59E0B')
              Text(this.status.receiving ? '正在监听局域网同步请求' : '等待启动监听…')
                .fontSize(14.5)
                .fontWeight(FontWeight.Medium)
                .fontColor($r('app.color.sl_text_primary'))
            }

            if (this.status.addresses.length > 0) {
              Text(`本机地址：${this.status.addresses.join(' / ')}`)
                .fontSize(12)
                .fontColor(AppSettings.shared().accentColor)
                .padding({ left: 10, right: 10, top: 4, bottom: 4 })
                .borderRadius(10)
                .backgroundColor(withAlpha(AppSettings.shared().accentColor, '18'))
            }

            if (this.qrSide > 0) {
              QrCodeCanvas({ side: this.qrSide, modules: this.qrModules, cardSize: 176 })
                .margin({ top: 2, bottom: 2 })
            }

            Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

            Row() {
              Column({ space: 2 }) {
                Text('写入前先询问')
                  .fontSize(14)
                  .fontColor($r('app.color.sl_text_primary'))
                Text('关闭时 V2 双向合并自动生效并支持撤销')
                  .fontSize(11)
                  .fontColor($r('app.color.sl_text_secondary'))
              }
              .layoutWeight(1)
              .alignItems(HorizontalAlign.Start)

              Toggle({ type: ToggleType.Switch, isOn: this.askBeforeWrite })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((on: boolean) => {
                  this.askBeforeWrite = on;
                  AppSettings.shared().lanAskBeforeWrite = on;
                  AppSettings.shared().saveAll();
                  if (this.receiver > 0) {
                    NativeBridge.lanSetAskBeforeWrite(this.receiver, on);
                  }
                })
            }
            .width('100%')
          }
          .padding(18)
          .borderRadius(18)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .shadow({ radius: 12, color: '#0D000000', offsetY: 3 })
          .width('100%')
          .alignItems(HorizontalAlign.Center)

          // 手动输入连接卡片
          Column({ space: 10 }) {
            Text('连接指定设备')
              .fontSize(13)
              .fontWeight(FontWeight.Medium)
              .fontColor($r('app.color.sl_text_secondary'))
              .width('100%')
            Row({ space: 8 }) {
              TextInput({ text: this.manualAddress, placeholder: '输入对端局域网 IP' })
                .layoutWeight(1)
                .height(42)
                .borderRadius(21)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .fontColor($r('app.color.sl_text_primary'))
                .onChange((v: string) => {
                  this.manualAddress = v;
                })
              if (canIUse('SystemCapability.Multimedia.Scan.ScanBarcode')) {
                IconCircleButton({
                  symbol: $r('sys.symbol.qrcode'),
                  iconSize: 19,
                  btnSize: 42,
                  bgColor: $r('app.color.sl_card_elevated'),
                  onTap: () => this.scanPeerQr(),
                })
              }
              Button(this.syncing ? '同步中' : '同步')
                .height(42)
                .padding({ left: 18, right: 18 })
                .borderRadius(21)
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .backgroundColor(AppSettings.shared().accentColor)
                .fontColor('#FFFFFF')
                .onClick(() => this.syncWithAddress(this.manualAddress))
            }
            .width('100%')
          }
          .padding(14)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .width('100%')

          SectionLabel({ label: `已发现设备 (${this.devices.length})` })

          if (this.devices.length === 0) {
            Text('暂未发现同局域网下的其他 Simple Live 设备')
              .fontSize(12.5)
              .fontColor($r('app.color.sl_text_tertiary'))
              .padding({ left: 6, top: 4, bottom: 4 })
              .width('100%')
          } else {
            ForEach(this.devices, (peer: LanPeerInfo) => {
              Column({ space: 10 }) {
                Row({ space: 10 }) {
                  Column({ space: 2 }) {
                    Text(peer.info.name)
                      .fontSize(14.5)
                      .fontWeight(FontWeight.Medium)
                      .fontColor($r('app.color.sl_text_primary'))
                    Text(`${peer.info.address} · ${peer.info.platform} ${peer.info.version}`)
                      .fontSize(11.5)
                      .fontColor($r('app.color.sl_text_secondary'))
                  }
                  .layoutWeight(1)
                  .alignItems(HorizontalAlign.Start)

                  Button('一键同步')
                    .fontSize(12)
                    .height(32)
                    .padding({ left: 14, right: 14 })
                    .borderRadius(16)
                    .backgroundColor(AppSettings.shared().accentColor)
                    .fontColor('#FFFFFF')
                    .onClick(() => {
                      // ForEach 按设备复用行，旧闭包里的句柄可能已在上次轮询后释放。
                      const current = this.devices.find((p: LanPeerInfo) =>
                        p.info.id === peer.info.id && p.info.address === peer.info.address);
                      if (current !== undefined) {
                        this.syncWithPeer(current);
                      }
                    })
                }
                .width('100%')

                Row({ space: 8 }) {
                  Button('拉取B站账号')
                    .fontSize(11.5)
                    .height(28)
                    .padding({ left: 12, right: 12 })
                    .borderRadius(14)
                    .backgroundColor($r('app.color.sl_card_elevated'))
                    .fontColor($r('app.color.sl_text_primary'))
                    .onClick(() => {
                      const current = this.devices.find((p: LanPeerInfo) =>
                        p.info.id === peer.info.id && p.info.address === peer.info.address);
                      if (current !== undefined) {
                        this.pullAccountFromPeer(current, 'bilibili');
                      }
                    })
                  Button('拉取抖音账号')
                    .fontSize(11.5)
                    .height(28)
                    .padding({ left: 12, right: 12 })
                    .borderRadius(14)
                    .backgroundColor($r('app.color.sl_card_elevated'))
                    .fontColor($r('app.color.sl_text_primary'))
                    .onClick(() => {
                      const current = this.devices.find((p: LanPeerInfo) =>
                        p.info.id === peer.info.id && p.info.address === peer.info.address);
                      if (current !== undefined) {
                        this.pullAccountFromPeer(current, 'douyin');
                      }
                    })
                }
                .width('100%')
              }
              .padding(14)
              .borderRadius(14)
              .backgroundColor($r('app.color.sl_card_bg'))
              .border({ width: 0.5, color: $r('app.color.sl_card_border') })
              .width('100%')
            }, (peer: LanPeerInfo) => `${peer.info.id}_${peer.info.address}`)
          }

          if (this.notice.length > 0) {
            Text(this.notice)
              .fontSize(12.5)
              .fontColor($r('app.color.sl_text_secondary'))
              .width('100%')
          }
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
