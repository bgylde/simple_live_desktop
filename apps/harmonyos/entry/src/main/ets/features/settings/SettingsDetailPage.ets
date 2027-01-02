import { PlaybackChoice } from '../common/PlaybackChoice';
import { showToast } from '../common/Feedback';
import { picker, fileIo } from '@kit.CoreFileKit';
import { common } from '@kit.AbilityKit';
import { util } from '@kit.ArkTS';
import {
  BufferProfileConfig,
  COLOR_SWATCHES,
  ColorSwatch,
  BUFFER_PROFILES,
  VIDEO_SCALES,
  STARTING_QUALITIES,
  videoScaleLabel,
  qualityLevelLabel,
  themeModeLabel,
  getPlatformInfo,
  getHomePageLabel,
  platformMediaRes,
  withAlpha,
} from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { NativeBridge } from '../../core/NativeBridge';
import { ProfileExchange } from '../../core/ProfileExchange';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { EmptyStateView, IconCircleButton, SectionLabel, SubPageHeader } from '../common/CommonViews';

@Component
export struct SettingsDetailPage {
  @Prop @Watch('onSectionChanged') section: string = 'appearance';
  public onBack: () => void = () => {};

  @State private themeMode: number = AppSettings.shared().themeMode;
  @State private accentHex: number = AppSettings.shared().accentHex;
  @State private homeOrder: string[] = AppSettings.shared().homeOrder.slice();
  @State private siteOrder: string[] = AppSettings.shared().siteOrder.slice();

  @State private autoFollow: boolean = AppSettings.shared().autoUpdateFollowEnable;
  @State private followDuration: number = AppSettings.shared().autoUpdateFollowDuration;
  @State private followThreads: number = AppSettings.shared().updateFollowThreadCount;

  @State private bufferProfile: string = AppSettings.shared().bufferProfile;
  @State private videoScale: string = AppSettings.shared().videoScale;
  @State private defaultQuality: string = AppSettings.shared().defaultQuality;
  @State private cellularQuality: string = AppSettings.shared().cellularQuality;
  @State private autoFullscreen: boolean = AppSettings.shared().autoFullscreen;
  @State private defaultWatchMode: string = AppSettings.shared().defaultWatchMode;
  @State private autoSwitchOnOffline: boolean = AppSettings.shared().autoSwitchOnOffline;
  @State private autoSwitchInterval: string = `${AppSettings.shared().autoSwitchIntervalMinutes}`;
  @State private fullscreenDirection: string = AppSettings.shared().fullscreenDirection;
  @State private portraitMessages: string = AppSettings.shared().portraitMessages;
  @State private portraitScale: string = AppSettings.shared().portraitScale;
  @State private doubleTapPause: boolean = AppSettings.shared().doubleTapPause;
  @State private showSc: boolean = AppSettings.shared().showPlayerSc;
  @State private preferSw: boolean = AppSettings.shared().preferSoftwareDecode;

  @State private dmEnabled: boolean = AppSettings.shared().danmakuEnabled;
  @State private dmSize: number = AppSettings.shared().danmaku.size;
  @State private dmArea: number = AppSettings.shared().danmaku.area;
  @State private dmOpacity: number = AppSettings.shared().danmaku.opacity;
  @State private dmSpeed: number = AppSettings.shared().danmaku.speed;
  @State private dmColor: boolean = AppSettings.shared().danmaku.color;
  @State private dmBlockEmotes: boolean = AppSettings.shared().danmaku.blockEmotes;

  @State private words: string[] = [];
  @State private newWord: string = '';

  @State private autoTimer: boolean = AppSettings.shared().autoTimer;
  @State private timerMin: number = AppSettings.shared().timerMinutes;
  @State private diagnosticsOn: boolean = AppSettings.shared().diagnosticsEnabled;
  @State private autoUpdateCheck: boolean = AppSettings.shared().autoCheckUpdate;
  @State private updateNote: string = '';
  @State private licenseText: string = '';

  aboutToAppear(): void {
    this.onSectionChanged();
  }

  private onSectionChanged(): void {
    if (this.section === 'keywords') {
      this.loadKeywords();
    } else if (this.section === 'about') {
      this.loadLicenseSummary();
    }
  }

  private async loadKeywords(): Promise<void> {
    try {
      this.words = await SyncCoordinator.shared().keywords();
    } catch {
      // ignore
    }
  }

  private async addWord(): Promise<void> {
    const w = this.newWord.trim();
    if (w.length === 0 || this.words.indexOf(w) >= 0) {
      return;
    }
    const next = this.words.concat([w]);
    await SyncCoordinator.shared().saveKeywords(next);
    this.words = next;
    this.newWord = '';
  }

  private async removeWord(word: string): Promise<void> {
    const next = this.words.filter((w: string) => w !== word);
    await SyncCoordinator.shared().saveKeywords(next);
    this.words = next;
  }

  private moveItem(arr: string[], idx: number, dir: number): string[] {
    const target = idx + dir;
    if (target < 0 || target >= arr.length) {
      return arr;
    }
    const copy = arr.slice();
    const tmp = copy[idx];
    copy[idx] = copy[target];
    copy[target] = tmp;
    return copy;
  }

  private async exportProfile(): Promise<void> {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    try {
      const savePicker = new picker.DocumentViewPicker(ctx);
      const uris = await savePicker.save({ newFileNames: ['simple_live_config.json'] });
      if (uris.length === 0) {
        return;
      }
      const words = await SyncCoordinator.shared().keywords();
      const json = ProfileExchange.exportJson(AppSettings.shared(), words);
      const file = fileIo.openSync(uris[0], fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.CREATE | fileIo.OpenMode.TRUNC);
      fileIo.writeSync(file.fd, json);
      fileIo.closeSync(file);
      showToast(this.getUIContext(), '设置已导出');
    } catch {
      showToast(this.getUIContext(), '导出失败');
    }
  }

  private async importProfile(): Promise<void> {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    try {
      const openPicker = new picker.DocumentViewPicker(ctx);
      const uris = await openPicker.select({ maxSelectNumber: 1 });
      if (uris.length === 0) {
        return;
      }
      const text = fileIo.readTextSync(uris[0]);
      const doc = ProfileExchange.parse(text);
      ProfileExchange.apply(doc, AppSettings.shared());
      if (doc.words.length > 0) {
        const cur = await SyncCoordinator.shared().keywords();
        const merged = cur.slice();
        for (let i = 0; i < doc.words.length; i++) {
          if (merged.indexOf(doc.words[i]) < 0) {
            merged.push(doc.words[i]);
          }
        }
        await SyncCoordinator.shared().saveKeywords(merged);
      }
      showToast(this.getUIContext(), `已导入来自 ${doc.platform} 的配置`);
    } catch {
      showToast(this.getUIContext(), '配置格式无效或读取失败');
    }
  }

  private async checkUpdate(): Promise<void> {
    this.updateNote = '正在检查更新…';
    try {
      const res = await NativeBridge.checkHarmonyOsUpdate(10300, ['arm64-v8a', 'x86_64']);
      if (res.status === 'upToDate') {
        this.updateNote = '当前已是最新版本（1.3.0）';
      } else if (res.status === 'available') {
        this.updateNote = `发现新版本 ${res.version}：${res.notes ?? ''}`;
      } else if (res.status === 'manual') {
        this.updateNote = `无法自动核验，请前往发布页查看：${res.page ?? ''}`;
      } else {
        this.updateNote = '暂无法检查更新';
      }
    } catch {
      this.updateNote = '检查更新失败';
    }
  }

  private loadLicenseSummary(): void {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    try {
      const raw = ctx.resourceManager.getRawFileContentSync('simple-live-build.json');
      const decoder = util.TextDecoder.create('utf-8', { ignoreBOM: true });
      this.licenseText = decoder.decodeToString(raw);
    } catch {
      this.licenseText = 'GPL-3.0-only · Simple Live HarmonyOS 1.3.0';
    }
  }

  private titleFor(): string {
    switch (this.section) {
      case 'appearance':
        return '外观与排序';
      case 'follow':
        return '关注设置';
      case 'playback':
        return '播放设置';
      case 'danmaku':
        return '弹幕设置';
      case 'keywords':
        return '弹幕屏蔽词';
      case 'timer':
        return '定时关闭';
      case 'other':
        return '其他设置';
      case 'about':
        return '关于与许可';
      default:
        return '设置';
    }
  }

  private themeSymbol(mode: number): Resource {
    switch (mode) {
      case 1:
        return $r('sys.symbol.sun_max_fill');
      case 2:
        return $r('sys.symbol.moon_fill');
      default:
        return $r('sys.symbol.slider_horizontal_2');
    }
  }

  build() {
    Column() {
      SubPageHeader({
        title: this.titleFor(),
        onBack: () => this.onBack(),
      })

      Scroll() {
        Column({ space: 12 }) {
          if (this.section === 'appearance') {
            SectionLabel({ label: '主题模式' })
            Row({ space: 10 }) {
              ForEach([0, 1, 2], (m: number) => {
                Column({ space: 7 }) {
                  SymbolGlyph(this.themeSymbol(m))
                    .fontSize(22)
                    .fontColor([this.themeMode === m ? AppSettings.shared().accentColor : $r('app.color.sl_text_secondary')])
                  Text(themeModeLabel(m))
                    .fontSize(12.5)
                    .fontWeight(this.themeMode === m ? FontWeight.Bold : FontWeight.Medium)
                    .fontColor(this.themeMode === m ? AppSettings.shared().accentColor : $r('app.color.sl_text_primary'))
                }
                .layoutWeight(1)
                .padding({ top: 16, bottom: 14 })
                .borderRadius(14)
                .backgroundColor(
                  this.themeMode === m
                    ? withAlpha(AppSettings.shared().accentColor, '1C')
                    : $r('app.color.sl_card_bg')
                )
                .border({
                  width: this.themeMode === m ? 1.5 : 0.5,
                  color: this.themeMode === m ? AppSettings.shared().accentColor : $r('app.color.sl_card_border'),
                })
                .onClick(() => {
                  this.themeMode = m;
                  AppSettings.shared().themeMode = m;
                  AppSettings.shared().saveAll();
                })
              }, (m: number) => `${m}_${this.themeMode === m ? 1 : 0}_${this.accentHex}`)
            }
            .width('100%')

            SectionLabel({ label: '强调色' })
            Column() {
              Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.SpaceBetween }) {
                ForEach(COLOR_SWATCHES, (sw: ColorSwatch) => {
                  Column({ space: 5 }) {
                    Stack({ alignContent: Alignment.Center }) {
                      Row()
                        .width(36)
                        .height(36)
                        .borderRadius(18)
                        .backgroundColor(sw.cssColor)
                        .shadow({ radius: 6, color: withAlpha(sw.cssColor, '55'), offsetY: 2 })
                      if (this.accentHex === sw.hex) {
                        SymbolGlyph($r('sys.symbol.checkmark'))
                          .fontSize(16)
                          .fontColor(['#FFFFFF'])
                      }
                    }
                    Text(sw.label)
                      .fontSize(11)
                      .fontColor($r('app.color.sl_text_secondary'))
                  }
                  .width('22%')
                  .margin({ bottom: 10 })
                  .onClick(() => {
                    this.accentHex = sw.hex;
                    AppSettings.shared().accentHex = sw.hex;
                    AppSettings.shared().saveAll();
                  })
                }, (sw: ColorSwatch) => `${sw.hex}_${this.accentHex === sw.hex ? 1 : 0}`)
              }
              .width('100%')
            }
            .padding({ left: 12, right: 12, top: 14, bottom: 4 })
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')

            SectionLabel({ label: '首页标签顺序' })
            Column() {
              ForEach(this.homeOrder, (id: string, idx: number) => {
                Column() {
                  Row({ space: 8 }) {
                    Text(getHomePageLabel(id))
                      .fontSize(14.5)
                      .fontWeight(FontWeight.Medium)
                      .fontColor($r('app.color.sl_text_primary'))
                      .layoutWeight(1)
                    IconCircleButton({
                      symbol: $r('sys.symbol.arrow_up'),
                      iconSize: 15,
                      btnSize: 30,
                      onTap: () => {
                        this.homeOrder = this.moveItem(this.homeOrder, idx, -1);
                        AppSettings.shared().homeOrder = this.homeOrder;
                        AppSettings.shared().saveAll();
                      },
                    })
                    IconCircleButton({
                      symbol: $r('sys.symbol.arrow_down'),
                      iconSize: 15,
                      btnSize: 30,
                      onTap: () => {
                        this.homeOrder = this.moveItem(this.homeOrder, idx, 1);
                        AppSettings.shared().homeOrder = this.homeOrder;
                        AppSettings.shared().saveAll();
                      },
                    })
                  }
                  .width('100%')
                  .padding({ left: 16, right: 12, top: 10, bottom: 10 })

                  if (idx < this.homeOrder.length - 1) {
                    Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })
                  }
                }
              }, (id: string, idx: number) => `${id}_${idx}`)
            }
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')

            SectionLabel({ label: '平台顺序' })
            Column() {
              ForEach(this.siteOrder, (id: string, idx: number) => {
                Column() {
                  Row({ space: 10 }) {
                    Image(platformMediaRes(id)).width(22).height(22).borderRadius(6)
                    Text(getPlatformInfo(id)?.name ?? id)
                      .fontSize(14.5)
                      .fontWeight(FontWeight.Medium)
                      .fontColor($r('app.color.sl_text_primary'))
                      .layoutWeight(1)
                    IconCircleButton({
                      symbol: $r('sys.symbol.arrow_up'),
                      iconSize: 15,
                      btnSize: 30,
                      onTap: () => {
                        this.siteOrder = this.moveItem(this.siteOrder, idx, -1);
                        AppSettings.shared().siteOrder = this.siteOrder;
                        AppSettings.shared().saveAll();
                      },
                    })
                    IconCircleButton({
                      symbol: $r('sys.symbol.arrow_down'),
                      iconSize: 15,
                      btnSize: 30,
                      onTap: () => {
                        this.siteOrder = this.moveItem(this.siteOrder, idx, 1);
                        AppSettings.shared().siteOrder = this.siteOrder;
                        AppSettings.shared().saveAll();
                      },
                    })
                  }
                  .width('100%')
                  .padding({ left: 14, right: 12, top: 10, bottom: 10 })

                  if (idx < this.siteOrder.length - 1) {
                    Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 46 })
                  }
                }
              }, (id: string, idx: number) => `${id}_${idx}`)
            }
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          } else if (this.section === 'follow') {
            Column({ space: 12 }) {
              Row() {
                Text('打开关注页自动刷新').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.autoFollow })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.autoFollow = on;
                    AppSettings.shared().autoUpdateFollowEnable = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%')

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

              Row() {
                Text('自动刷新间隔').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Text(`${this.followDuration} 分钟`)
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(AppSettings.shared().accentColor)
                  .padding({ left: 8, right: 8, top: 2, bottom: 2 })
                  .borderRadius(8)
                  .backgroundColor(withAlpha(AppSettings.shared().accentColor, '1A'))
              }.width('100%')
              Slider({ value: this.followDuration, min: 1, max: 60, step: 1 })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((v: number) => {
                  this.followDuration = Math.round(v);
                  AppSettings.shared().autoUpdateFollowDuration = this.followDuration;
                  AppSettings.shared().saveAll();
                })

              Row() {
                Text('并发线程数（0=自动）').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Text(`${this.followThreads}`)
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(AppSettings.shared().accentColor)
                  .padding({ left: 8, right: 8, top: 2, bottom: 2 })
                  .borderRadius(8)
                  .backgroundColor(withAlpha(AppSettings.shared().accentColor, '1A'))
              }.width('100%')
              Slider({ value: this.followThreads, min: 0, max: 12, step: 1 })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((v: number) => {
                  this.followThreads = Math.round(v);
                  AppSettings.shared().updateFollowThreadCount = this.followThreads;
                  AppSettings.shared().saveAll();
                })
            }
            .padding(16)
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          } else if (this.section === 'playback') {
            Column({ space: 14 }) {
              Column({ space: 8 }) {
                Text('默认缓冲档位').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_secondary')).width('100%')
                Row({ space: 4 }) {
                  ForEach(BUFFER_PROFILES, (bp: BufferProfileConfig) => {
                    Text(bp.label)
                      .layoutWeight(1)
                      .textAlign(TextAlign.Center)
                      .height(34)
                      .fontSize(12.5)
                      .fontWeight(this.bufferProfile === bp.id ? FontWeight.Bold : FontWeight.Normal)
                      .borderRadius(10)
                      .backgroundColor(this.bufferProfile === bp.id ? AppSettings.shared().accentColor : Color.Transparent)
                      .fontColor(this.bufferProfile === bp.id ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                      .onClick(() => {
                        this.bufferProfile = bp.id;
                        AppSettings.shared().bufferProfile = bp.id;
                        AppSettings.shared().saveAll();
                      })
                  }, (bp: BufferProfileConfig) => `${bp.id}_${this.bufferProfile === bp.id ? 1 : 0}`)
                }
                .padding(3)
                .borderRadius(12)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .width('100%')
              }

              Column({ space: 8 }) {
                Text('默认画面比例').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_secondary')).width('100%')
                Row({ space: 4 }) {
                  ForEach(VIDEO_SCALES, (sc: string) => {
                    Text(videoScaleLabel(sc))
                      .layoutWeight(1)
                      .textAlign(TextAlign.Center)
                      .height(34)
                      .fontSize(12)
                      .fontWeight(this.videoScale === sc ? FontWeight.Bold : FontWeight.Normal)
                      .borderRadius(10)
                      .backgroundColor(this.videoScale === sc ? AppSettings.shared().accentColor : Color.Transparent)
                      .fontColor(this.videoScale === sc ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                      .onClick(() => {
                        this.videoScale = sc;
                        AppSettings.shared().videoScale = sc;
                        AppSettings.shared().saveAll();
                      })
                  }, (sc: string) => `${sc}_${this.videoScale === sc ? 1 : 0}`)
                }
                .padding(3)
                .borderRadius(12)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .width('100%')
              }

              Column({ space: 8 }) {
                Text('Wi-Fi 默认画质').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_secondary')).width('100%')
                Row({ space: 4 }) {
                  ForEach(STARTING_QUALITIES, (q: string) => {
                    Text(qualityLevelLabel(q))
                      .layoutWeight(1)
                      .textAlign(TextAlign.Center)
                      .height(34)
                      .fontSize(12.5)
                      .fontWeight(this.defaultQuality === q ? FontWeight.Bold : FontWeight.Normal)
                      .borderRadius(10)
                      .backgroundColor(this.defaultQuality === q ? AppSettings.shared().accentColor : Color.Transparent)
                      .fontColor(this.defaultQuality === q ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                      .onClick(() => {
                        this.defaultQuality = q;
                        AppSettings.shared().defaultQuality = q;
                        AppSettings.shared().saveAll();
                      })
                  }, (q: string) => `${q}_${this.defaultQuality === q ? 1 : 0}`)
                }
                .padding(3)
                .borderRadius(12)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .width('100%')
              }

              Column({ space: 8 }) {
                Text('蜂窝网络默认画质').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_secondary')).width('100%')
                Row({ space: 4 }) {
                  ForEach(STARTING_QUALITIES, (q: string) => {
                    Text(qualityLevelLabel(q))
                      .layoutWeight(1)
                      .textAlign(TextAlign.Center)
                      .height(34)
                      .fontSize(12.5)
                      .fontWeight(this.cellularQuality === q ? FontWeight.Bold : FontWeight.Normal)
                      .borderRadius(10)
                      .backgroundColor(this.cellularQuality === q ? AppSettings.shared().accentColor : Color.Transparent)
                      .fontColor(this.cellularQuality === q ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                      .onClick(() => {
                        this.cellularQuality = q;
                        AppSettings.shared().cellularQuality = q;
                        AppSettings.shared().saveAll();
                      })
                  }, (q: string) => `${q}_${this.cellularQuality === q ? 1 : 0}`)
                }
                .padding(3)
                .borderRadius(12)
                .backgroundColor($r('app.color.sl_card_elevated'))
                .width('100%')
              }
            }
            .padding(16)
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')

            Column() {
              Row() {
                Text('进房自动全屏').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.autoFullscreen })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.autoFullscreen = on;
                    AppSettings.shared().autoFullscreen = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

              Column({ space: 14 }) {
                PlaybackChoice({
                  title: '默认观看方式', values: ['standard', 'portrait'],
                  labels: ['标准分栏', '竖屏全屏'], selected: this.defaultWatchMode,
                  onSelect: (value: string) => {
                    this.defaultWatchMode = value;
                    AppSettings.shared().defaultWatchMode = value;
                    AppSettings.shared().saveAll();
                  },
                })
                PlaybackChoice({
                  title: '全屏方向', values: ['auto', 'portrait', 'landscape'],
                  labels: ['自动（跟随视频）', '始终竖屏', '始终横屏'], selected: this.fullscreenDirection,
                  onSelect: (value: string) => {
                    this.fullscreenDirection = value;
                    AppSettings.shared().fullscreenDirection = value;
                    AppSettings.shared().saveAll();
                  },
                })
                PlaybackChoice({
                  title: '定时自动换台', values: ['0', '5', '10', '15', '30', '60'],
                  labels: ['关闭', '5 分钟', '10 分钟', '15 分钟', '30 分钟', '60 分钟'],
                  selected: this.autoSwitchInterval,
                  onSelect: (value: string) => {
                    this.autoSwitchInterval = value;
                    AppSettings.shared().autoSwitchIntervalMinutes = Number(value);
                    AppSettings.shared().saveAll();
                  },
                })
                PlaybackChoice({
                  title: '竖屏全屏消息样式', values: ['chat', 'scroll', 'off'],
                  labels: ['聊天列表', '滚动弹幕', '关闭'], selected: this.portraitMessages,
                  onSelect: (value: string) => {
                    this.portraitMessages = value;
                    AppSettings.shared().portraitMessages = value;
                    AppSettings.shared().saveAll();
                  },
                })
                PlaybackChoice({
                  title: '竖屏全屏画面比例', values: ['fill', 'fit'],
                  labels: ['铺满', '适应'], selected: this.portraitScale,
                  onSelect: (value: string) => {
                    this.portraitScale = value;
                    AppSettings.shared().portraitScale = value;
                    AppSettings.shared().saveAll();
                  },
                })
              }.width('100%').padding(16)

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

              Row() {
                Text('双击暂停 / 播放').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.doubleTapPause })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.doubleTapPause = on;
                    AppSettings.shared().doubleTapPause = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

              Row() {
                Text('下播后自动换台').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.autoSwitchOnOffline })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.autoSwitchOnOffline = on;
                    AppSettings.shared().autoSwitchOnOffline = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

              Row() {
                Text('显示 SuperChat 置顶').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.showSc })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.showSc = on;
                    AppSettings.shared().showPlayerSc = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

              Row() {
                Text('优先使用软解').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.preferSw })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.preferSw = on;
                    AppSettings.shared().preferSoftwareDecode = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })
            }
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          } else if (this.section === 'danmaku') {
            Column({ space: 12 }) {
              Row() {
                Text('启用弹幕').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.dmEnabled })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.dmEnabled = on;
                    AppSettings.shared().danmakuEnabled = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%')

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

              Row() {
                Text('屏蔽表情包弹幕').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.dmBlockEmotes })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.dmBlockEmotes = on;
                    AppSettings.shared().danmaku.blockEmotes = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%')

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

              Row() {
                Text('字号').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Text(`${this.dmSize} vp`).fontSize(12).fontColor(AppSettings.shared().accentColor)
              }.width('100%')
              Slider({ value: this.dmSize, min: 10, max: 40, step: 1 })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((v: number) => {
                  this.dmSize = Math.round(v);
                  AppSettings.shared().danmaku.size = this.dmSize;
                  AppSettings.shared().saveAll();
                })

              Row() {
                Text('显示区域').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Text(`${this.dmArea}%`).fontSize(12).fontColor(AppSettings.shared().accentColor)
              }.width('100%')
              Slider({ value: this.dmArea, min: 10, max: 100, step: 5 })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((v: number) => {
                  this.dmArea = Math.round(v);
                  AppSettings.shared().danmaku.area = this.dmArea;
                  AppSettings.shared().saveAll();
                })

              Row() {
                Text('不透明度').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Text(`${this.dmOpacity}%`).fontSize(12).fontColor(AppSettings.shared().accentColor)
              }.width('100%')
              Slider({ value: this.dmOpacity, min: 10, max: 100, step: 5 })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((v: number) => {
                  this.dmOpacity = Math.round(v);
                  AppSettings.shared().danmaku.opacity = this.dmOpacity;
                  AppSettings.shared().saveAll();
                })

              Text('弹幕速度').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_secondary')).width('100%')
              Row({ space: 3 }) {
                ForEach([50, 75, 100, 125, 150, 200], (sp: number) => {
                  Text(`${sp}%`)
                    .layoutWeight(1)
                    .textAlign(TextAlign.Center)
                    .height(32)
                    .fontSize(11)
                    .fontWeight(this.dmSpeed === sp ? FontWeight.Bold : FontWeight.Normal)
                    .borderRadius(9)
                    .backgroundColor(this.dmSpeed === sp ? AppSettings.shared().accentColor : Color.Transparent)
                    .fontColor(this.dmSpeed === sp ? '#FFFFFF' : $r('app.color.sl_text_primary'))
                    .onClick(() => {
                      this.dmSpeed = sp;
                      AppSettings.shared().danmaku.speed = sp;
                      AppSettings.shared().saveAll();
                    })
                }, (sp: number) => `${sp}_${this.dmSpeed === sp ? 1 : 0}`)
              }
              .padding(3)
              .borderRadius(12)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .width('100%')

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

              Row() {
                Text('彩色弹幕').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.dmColor })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.dmColor = on;
                    AppSettings.shared().danmaku.color = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%')
            }
            .padding(16)
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          } else if (this.section === 'keywords') {
            Column({ space: 12 }) {
              Row({ space: 8 }) {
                TextInput({ text: this.newWord, placeholder: '输入要屏蔽的关键词' })
                  .layoutWeight(1)
                  .height(42)
                  .borderRadius(21)
                  .backgroundColor($r('app.color.sl_card_elevated'))
                  .fontColor($r('app.color.sl_text_primary'))
                  .onChange((v: string) => {
                    this.newWord = v;
                  })
                Button() {
                  Row({ space: 4 }) {
                    SymbolGlyph($r('sys.symbol.plus')).fontSize(15).fontColor(['#FFFFFF'])
                    Text('添加').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor('#FFFFFF')
                  }
                }
                .height(42)
                .padding({ left: 16, right: 16 })
                .borderRadius(21)
                .backgroundColor(AppSettings.shared().accentColor)
                .onClick(() => this.addWord())
              }

              if (this.words.length === 0) {
                EmptyStateView({
                  symbol: $r('sys.symbol.nosign'),
                  title: '暂无屏蔽词',
                  subtitle: '添加后将自动过滤包含该词的弹幕与互动消息',
                })
              } else {
                Flex({ wrap: FlexWrap.Wrap }) {
                  ForEach(this.words, (w: string) => {
                    Row({ space: 6 }) {
                      Text(w)
                        .fontSize(13)
                        .fontColor($r('app.color.sl_text_primary'))
                      SymbolGlyph($r('sys.symbol.xmark'))
                        .fontSize(11)
                        .fontColor([$r('app.color.sl_text_secondary')])
                        .onClick(() => this.removeWord(w))
                    }
                    .padding({ left: 12, right: 10, top: 7, bottom: 7 })
                    .margin({ right: 8, bottom: 8 })
                    .borderRadius(16)
                    .backgroundColor($r('app.color.sl_card_elevated'))
                    .border({ width: 0.5, color: $r('app.color.sl_card_border') })
                  }, (w: string) => w)
                }
                .width('100%')
              }
            }
            .padding(16)
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          } else if (this.section === 'timer') {
            Column({ space: 12 }) {
              Row() {
                Text('启用定时关闭').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.autoTimer })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.autoTimer = on;
                    AppSettings.shared().autoTimer = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%')

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

              Row() {
                Text('定时时长').fontSize(14).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Text(`${this.timerMin} 分钟`)
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(AppSettings.shared().accentColor)
                  .padding({ left: 8, right: 8, top: 2, bottom: 2 })
                  .borderRadius(8)
                  .backgroundColor(withAlpha(AppSettings.shared().accentColor, '1A'))
              }.width('100%')
              Slider({ value: this.timerMin, min: 5, max: 240, step: 5 })
                .selectedColor(AppSettings.shared().accentColor)
                .onChange((v: number) => {
                  this.timerMin = Math.round(v);
                  AppSettings.shared().timerMinutes = this.timerMin;
                  AppSettings.shared().saveAll();
                })
            }
            .padding(16)
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          } else if (this.section === 'other') {
            Column() {
              Row() {
                Text('显示播放诊断信息').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.diagnosticsOn })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.diagnosticsOn = on;
                    AppSettings.shared().diagnosticsEnabled = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })

              Divider().strokeWidth(0.5).color($r('app.color.sl_divider')).margin({ left: 16 })

              Row() {
                Text('自动检查更新').fontSize(14.5).fontColor($r('app.color.sl_text_primary')).layoutWeight(1)
                Toggle({ type: ToggleType.Switch, isOn: this.autoUpdateCheck })
                  .selectedColor(AppSettings.shared().accentColor)
                  .onChange((on: boolean) => {
                    this.autoUpdateCheck = on;
                    AppSettings.shared().autoCheckUpdate = on;
                    AppSettings.shared().saveAll();
                  })
              }.width('100%').padding({ left: 16, right: 14, top: 10, bottom: 10 })
            }
            .borderRadius(16)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')

            Row({ space: 10 }) {
              Button('导出设置 JSON')
                .layoutWeight(1)
                .height(42)
                .borderRadius(21)
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .backgroundColor(AppSettings.shared().accentColor)
                .fontColor('#FFFFFF')
                .onClick(() => this.exportProfile())
              Button('导入设置 JSON')
                .layoutWeight(1)
                .height(42)
                .borderRadius(21)
                .fontSize(13.5)
                .backgroundColor($r('app.color.sl_card_bg'))
                .fontColor($r('app.color.sl_text_primary'))
                .border({ width: 0.5, color: $r('app.color.sl_card_border') })
                .onClick(() => this.importProfile())
            }
            .width('100%')

            Button('恢复默认设置')
              .width('100%')
              .height(44)
              .borderRadius(22)
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .backgroundColor($r('app.color.sl_danger_bg'))
              .fontColor('#EF4444')
              .onClick(() => {
                AppSettings.shared().resetProfile();
                showToast(this.getUIContext(), '已恢复默认设置');
              })
          } else if (this.section === 'about') {
            Column({ space: 14 }) {
              Image($r('app.media.app_logo'))
                .width(72)
                .height(72)
                .borderRadius(20)
                .shadow({ radius: 14, color: '#22000000', offsetY: 5 })
              Text('Simple Live')
                .fontSize(22)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
              Row({ space: 8 }) {
                Text('1.3.0 (10300)')
                  .fontSize(11.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(AppSettings.shared().accentColor)
                  .padding({ left: 10, right: 10, top: 3, bottom: 3 })
                  .borderRadius(10)
                  .backgroundColor(withAlpha(AppSettings.shared().accentColor, '1E'))
                Text('HarmonyOS 原生版')
                  .fontSize(11.5)
                  .fontColor($r('app.color.sl_text_secondary'))
                  .padding({ left: 10, right: 10, top: 3, bottom: 3 })
                  .borderRadius(10)
                  .backgroundColor($r('app.color.sl_pill_bg'))
              }
              Button('检查更新')
                .height(40)
                .padding({ left: 28, right: 28 })
                .borderRadius(20)
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .backgroundColor(AppSettings.shared().accentColor)
                .fontColor('#FFFFFF')
                .onClick(() => this.checkUpdate())

              if (this.updateNote.length > 0) {
                Text(this.updateNote)
                  .fontSize(12.5)
                  .fontColor($r('app.color.sl_text_secondary'))
                  .textAlign(TextAlign.Center)
              }
            }
            .padding(22)
            .borderRadius(18)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .shadow({ radius: 12, color: '#0D000000', offsetY: 3 })
            .width('100%')

            if (this.licenseText.length > 0) {
              SectionLabel({ label: '构建与溯源信息' })
              Text(this.licenseText)
                .fontSize(11.5)
                .lineHeight(18)
                .fontColor($r('app.color.sl_text_secondary'))
                .padding(14)
                .borderRadius(14)
                .backgroundColor($r('app.color.sl_card_bg'))
                .border({ width: 0.5, color: $r('app.color.sl_card_border') })
                .width('100%')
            }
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
