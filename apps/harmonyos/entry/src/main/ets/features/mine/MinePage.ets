import { AccountManager } from '../../core/AccountManager';
import { ALL_PLATFORMS, withAlpha } from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { IconBadge, SectionLabel } from '../common/CommonViews';
import { SettingsDetailPage } from '../settings/SettingsDetailPage';

interface MineItem {
  id: string;
  label: string;
  desc: string;
  symbol: Resource;
}

// 进入二级页面时主 tab 内容会被卸载，"我的"页随之销毁重建。
// 这里用模块级变量暂存菜单的滚动偏移（仅内存，不写入需要落盘的用户配置），
// 重建后由 Scroll.initialOffset 在首次布局阶段还原。
let mineMenuOffset: number = 0;

@Component
export struct MinePage {
  public onNavigate: (route: string) => void = () => {};

  @StorageProp('sl_is_dual_pane') isDualPane: boolean = false;
  @State private selectedSection: string = 'appearance';
  @State private accentColor: string = AppSettings.shared().accentColor;
  @State private followCount: number = 0;
  @State private historyCount: number = 0;
  @State private loggedInCount: number = 0;

  private readonly serviceItems: MineItem[] = [
    { id: 'history', label: '观看记录', desc: '浏览历史直播间', symbol: $r('sys.symbol.clock_fill') },
    { id: 'accounts', label: '账号管理', desc: 'B站、斗鱼、虎牙、抖音', symbol: $r('sys.symbol.person_crop_circle_fill') },
    { id: 'sync', label: '同步与备份', desc: '局域网 V2、WebDAV、ZIP', symbol: $r('sys.symbol.icloud_fill') },
    { id: 'links', label: '链接解析', desc: '粘贴分享链接直达房间', symbol: $r('sys.symbol.link') },
  ];

  private readonly prefItems: MineItem[] = [
    { id: 'appearance', label: '外观与排序', desc: '主题、强调色与顺序', symbol: $r('sys.symbol.paintpalette_fill') },
    { id: 'follow', label: '关注设置', desc: '自动刷新与并发线程', symbol: $r('sys.symbol.heart_fill') },
    { id: 'playback', label: '播放设置', desc: '画质、比例、缓冲、解码', symbol: $r('sys.symbol.play_circle_fill') },
    { id: 'danmaku', label: '弹幕设置', desc: '字号、速度、区域、透明度', symbol: $r('sys.symbol.ellipsis_message_fill') },
    { id: 'keywords', label: '弹幕屏蔽词', desc: '关键词过滤列表', symbol: $r('sys.symbol.nosign') },
    { id: 'timer', label: '定时关闭', desc: '自动停止播放', symbol: $r('sys.symbol.timer_circle_fill') },
  ];

  private readonly infoItems: MineItem[] = [
    { id: 'other', label: '其他设置', desc: '配置导入导出与诊断', symbol: $r('sys.symbol.gearshape_fill') },
    { id: 'about', label: '关于与许可', desc: '版本、更新与开源声明', symbol: $r('sys.symbol.info_circle_fill') },
  ];

  private menuScroller: Scroller = new Scroller();
  private settingsListener: () => void = () => {
    this.accentColor = AppSettings.shared().accentColor;
  };
  private syncListener: () => void = () => {
    this.refreshStats();
  };
  private accountListener: () => void = () => {
    this.refreshAccountStats();
  };

  aboutToAppear(): void {
    AppSettings.shared().addListener(this.settingsListener);
    SyncCoordinator.shared().addListener(this.syncListener);
    AccountManager.shared().addListener(this.accountListener);
    this.refreshStats();
    this.refreshAccountStats();
  }

  aboutToDisappear(): void {
    AppSettings.shared().removeListener(this.settingsListener);
    SyncCoordinator.shared().removeListener(this.syncListener);
    AccountManager.shared().removeListener(this.accountListener);
  }

  private async refreshStats(): Promise<void> {
    try {
      const favs = await SyncCoordinator.shared().loadFavorites();
      this.followCount = favs.length;
      const hist = await SyncCoordinator.shared().loadHistory(1);
      this.historyCount = hist.records.length;
    } catch {
      // ignore
    }
  }

  private refreshAccountStats(): void {
    let n = 0;
    for (let i = 0; i < ALL_PLATFORMS.length; i++) {
      const snap = AccountManager.shared().getSnapshot(ALL_PLATFORMS[i].id);
      if (snap.state === 'authenticated') {
        n++;
      }
    }
    this.loggedInCount = n;
  }

  private handleTap(id: string): void {
    if (id === 'history' || id === 'accounts' || id === 'sync' || id === 'links') {
      this.onNavigate(id);
      return;
    }
    if (this.isDualPane) {
      this.selectedSection = id;
    } else {
      this.onNavigate(`settings:${id}`);
    }
  }

  @Builder
  MenuGroup(items: MineItem[]) {
    Column() {
      ForEach(items, (item: MineItem, idx: number) => {
        Column() {
          Row({ space: 12 }) {
            IconBadge({
              symbol: item.symbol,
              iconSize: 17,
              boxSize: 34,
              radius: 10,
              tint: $r('app.color.sl_text_primary'),
              bgColor: $r('app.color.sl_pill_bg'),
            })
            Column({ space: 2 }) {
              Text(item.label)
                .fontSize(15)
                .fontWeight(FontWeight.Medium)
                .fontColor($r('app.color.sl_text_primary'))
              Text(item.desc)
                .fontSize(11.5)
                .fontColor($r('app.color.sl_text_secondary'))
            }
            .layoutWeight(1)
            .alignItems(HorizontalAlign.Start)

            SymbolGlyph($r('sys.symbol.chevron_right'))
              .fontSize(16)
              .fontColor([$r('app.color.sl_text_tertiary')])
          }
          .padding({ left: 14, right: 14, top: 12, bottom: 12 })
          .width('100%')
          .backgroundColor(
            this.isDualPane && this.selectedSection === item.id
              ? withAlpha(this.accentColor, '18')
              : Color.Transparent
          )
          .onClick(() => this.handleTap(item.id))

          if (idx < items.length - 1) {
            Divider()
              .strokeWidth(0.5)
              .color($r('app.color.sl_divider'))
              .margin({ left: 60, right: 14 })
          }
        }
      }, (item: MineItem) => item.id)
    }
    .width('100%')
    .borderRadius(16)
    .backgroundColor($r('app.color.sl_card_bg'))
    .border({ width: 0.5, color: $r('app.color.sl_card_border') })
    .shadow({ radius: 10, color: '#0A000000', offsetY: 2 })
    .clip(true)
  }

  @Builder
  MenuList() {
    Scroll(this.menuScroller) {
      Column({ space: 12 }) {
        Text('我的')
          .fontSize(24)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))
          .width('100%')
          .padding({ top: 12, bottom: 2 })

        // 顶部品牌概览与实时统计卡片
        Column({ space: 14 }) {
          Row({ space: 12 }) {
            Image($r('app.media.app_logo'))
              .width(50)
              .height(50)
              .borderRadius(14)
              .shadow({ radius: 10, color: '#1F000000', offsetY: 3 })

            Column({ space: 4 }) {
              Text('Simple Live')
                .fontSize(19)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
              Row({ space: 6 }) {
                Text('HarmonyOS 1.3.0')
                  .fontSize(11)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(this.accentColor)
                  .padding({ left: 8, right: 8, top: 2, bottom: 2 })
                  .borderRadius(8)
                  .backgroundColor(withAlpha(this.accentColor, '1E'))
                Text('开源直播聚合')
                  .fontSize(11)
                  .fontColor($r('app.color.sl_text_secondary'))
              }
            }
            .layoutWeight(1)
            .alignItems(HorizontalAlign.Start)
          }
          .width('100%')

          Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

          Row() {
            Column({ space: 2 }) {
              Text(`${this.followCount}`)
                .fontSize(18)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
              Text('关注主播')
                .fontSize(11)
                .fontColor($r('app.color.sl_text_secondary'))
            }
            .layoutWeight(1)
            .onClick(() => this.handleTap('follow'))

            Divider().vertical(true).height(26).strokeWidth(0.5).color($r('app.color.sl_divider'))

            Column({ space: 2 }) {
              Text(`${this.historyCount}`)
                .fontSize(18)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
              Text('最近观看')
                .fontSize(11)
                .fontColor($r('app.color.sl_text_secondary'))
            }
            .layoutWeight(1)
            .onClick(() => this.handleTap('history'))

            Divider().vertical(true).height(26).strokeWidth(0.5).color($r('app.color.sl_divider'))

            Column({ space: 2 }) {
              Text(`${this.loggedInCount}/4`)
                .fontSize(18)
                .fontWeight(FontWeight.Bold)
                .fontColor($r('app.color.sl_text_primary'))
              Text('已登录平台')
                .fontSize(11)
                .fontColor($r('app.color.sl_text_secondary'))
            }
            .layoutWeight(1)
            .onClick(() => this.handleTap('accounts'))
          }
          .width('100%')
        }
        .width('100%')
        .padding(16)
        .borderRadius(18)
        .backgroundColor($r('app.color.sl_card_bg'))
        .border({ width: 0.5, color: $r('app.color.sl_card_border') })
        .shadow({ radius: 12, color: '#0D000000', offsetY: 3 })

        SectionLabel({ label: '内容与服务' })
        this.MenuGroup(this.serviceItems)

        SectionLabel({ label: '个性化与播放' })
        this.MenuGroup(this.prefItems)

        SectionLabel({ label: '应用信息' })
        this.MenuGroup(this.infoItems)
      }
      .padding({ left: 16, right: 16, bottom: 24 })
    }
    .align(Alignment.Top)
    .width('100%')
    .height('100%')
    // 首次布局时直接定位到上次滚动位置（无动画、无跳动），避免返回后回到顶部
    .initialOffset({ xOffset: 0, yOffset: mineMenuOffset })
    .onDidScroll((_xOffset: number, _yOffset: number, scrollState: ScrollState) => {
      // 只记录用户拖动/滚动条/滚轮（Scroll）与惯性/越界回弹（Fling）阶段的偏移：
      // Idle 会出现在控制器非动画定位（如首帧 initialOffset 还原）与停止回调中，
      // 若此时回写会把刚恢复的偏移覆盖成布局阶段的值，故直接忽略；
      // 顶部越界回弹期间偏移可能为负，钳制到 0，避免下次还原定位异常
      if (scrollState === ScrollState.Scroll || scrollState === ScrollState.Fling) {
        mineMenuOffset = Math.max(0, this.menuScroller.currentOffset().yOffset);
      }
    })
  }

  build() {
    if (this.isDualPane) {
      Row() {
        Column() {
          this.MenuList()
        }
        .width(320)
        .height('100%')
        Divider().vertical(true).strokeWidth(0.5).color($r('app.color.sl_divider'))
        Column() {
          SettingsDetailPage({
            section: this.selectedSection,
            onBack: () => {},
          })
        }
        .layoutWeight(1)
        .height('100%')
      }
      .width('100%')
      .height('100%')
      .backgroundColor($r('app.color.sl_page_bg'))
    } else {
      Column() {
        this.MenuList()
      }
      .width('100%')
      .height('100%')
      .backgroundColor($r('app.color.sl_page_bg'))
    }
  }
}
