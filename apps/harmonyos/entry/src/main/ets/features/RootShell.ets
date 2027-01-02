import {
  CategoryInfo,
  RoomInfo,
  getHomePageLabel,
  invokeRoomBackHandler,
  registerBackHandler,
  withAlpha,
} from '../core/AppModels';
import { AppSettings } from '../core/AppSettings';
import { DirectoryPage } from './directory/DirectoryPage';
import { CategoryRoomsPage } from './directory/CategoryRoomsPage';
import { SearchPage } from './directory/SearchPage';
import { FollowPage } from './follow/FollowPage';
import { HistoryPage } from './history/HistoryPage';
import { LiveRoomPage } from './room/LiveRoomPage';
import { MinePage } from './mine/MinePage';
import { AccountsPage } from './mine/AccountsPage';
import { PlatformWebLoginPage } from './mine/PlatformWebLoginPage';
import { LinkToolsPage } from './mine/LinkToolsPage';
import { SyncHomePage } from './sync/SyncHomePage';
import { LanSyncPage } from './sync/LanSyncPage';
import { WebDavPage } from './sync/WebDavPage';
import { SettingsDetailPage } from './settings/SettingsDetailPage';

@Component
export struct RootShell {
  @StorageProp('sl_is_sidebar') isSidebar: boolean = false;
  @StorageProp('sl_safe_top') safeTop: number = 0;
  @StorageProp('sl_safe_bottom') safeBottom: number = 0;

  @State private homeOrder: string[] = AppSettings.shared().homeOrder.slice();
  @State private accentColor: string = AppSettings.shared().accentColor;
  @State private activeTab: string = AppSettings.shared().homeOrder[0] ?? 'recommend';
  @State private subPage: string = '';

  @State private activeRoom: RoomInfo | null = null;
  @State private activeCategorySite: string = 'bilibili';
  @State private activeCategory: CategoryInfo | null = null;
  @State private webLoginSite: string = 'bilibili';
  @State private webLoginQrMode: boolean = false;
  @State private showDisclaimer: boolean = !AppSettings.shared().disclaimerRead;

  private settingsListener: () => void = () => {
    this.homeOrder = AppSettings.shared().homeOrder.slice();
    this.accentColor = AppSettings.shared().accentColor;
    this.showDisclaimer = !AppSettings.shared().disclaimerRead;
  };

  private handleBackPress(): boolean {
    if (this.subPage.length === 0) {
      return false;
    }
    if (this.subPage === 'room') {
      if (invokeRoomBackHandler()) {
        return true;
      }
      this.subPage = '';
      this.activeRoom = null;
      return true;
    }
    if (this.subPage === 'lanSync' || this.subPage === 'webDav') {
      this.subPage = 'sync';
      return true;
    }
    if (this.subPage === 'webLogin') {
      this.subPage = 'accounts';
      return true;
    }
    this.subPage = '';
    return true;
  }

  aboutToAppear(): void {
    AppSettings.shared().addListener(this.settingsListener);
    registerBackHandler(() => this.handleBackPress());
  }

  aboutToDisappear(): void {
    AppSettings.shared().removeListener(this.settingsListener);
    registerBackHandler(null);
  }

  private openRoom(room: RoomInfo): void {
    this.activeRoom = room;
    this.subPage = 'room';
  }

  private openCategory(site: string, cat: CategoryInfo): void {
    this.activeCategorySite = site;
    this.activeCategory = cat;
    this.subPage = 'categoryRooms';
  }

  private openMineRoute(route: string): void {
    this.subPage = route;
  }

  private tabSymbol(tabId: string, selected: boolean): Resource {
    switch (tabId) {
      case 'recommend':
        return selected ? $r('sys.symbol.house_fill') : $r('sys.symbol.house');
      case 'follow':
        return selected ? $r('sys.symbol.heart_fill') : $r('sys.symbol.heart');
      case 'category':
        return selected ? $r('sys.symbol.dot_grid_2x2') : $r('sys.symbol.square_grid_2x2');
      default:
        return selected ? $r('sys.symbol.person_fill') : $r('sys.symbol.person');
    }
  }

  @Builder
  MainTabContent() {
    if (this.activeTab === 'recommend') {
      DirectoryPage({
        mode: 'recommend',
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
        onOpenCategory: (s: string, c: CategoryInfo) => this.openCategory(s, c),
        onOpenSearch: () => {
          this.subPage = 'search';
        },
      })
    } else if (this.activeTab === 'category') {
      DirectoryPage({
        mode: 'categories',
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
        onOpenCategory: (s: string, c: CategoryInfo) => this.openCategory(s, c),
        onOpenSearch: () => {
          this.subPage = 'search';
        },
      })
    } else if (this.activeTab === 'follow') {
      FollowPage({
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
      })
    } else {
      MinePage({
        onNavigate: (route: string) => this.openMineRoute(route),
      })
    }
  }

  @Builder
  SubPageContent() {
    if (this.subPage === 'room' && this.activeRoom !== null) {
      ForEach([this.activeRoom], (current: RoomInfo) => {
        LiveRoomPage({
          room: current,
          onBack: () => {
            this.subPage = '';
            this.activeRoom = null;
          },
          onSwitchRoom: (next: RoomInfo) => {
            this.activeRoom = next;
          },
        })
      }, (r: RoomInfo) => `${r.site}_${r.id}`)
    } else if (this.subPage === 'categoryRooms' && this.activeCategory !== null) {
      CategoryRoomsPage({
        site: this.activeCategorySite,
        category: this.activeCategory,
        onBack: () => {
          this.subPage = '';
        },
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
      })
    } else if (this.subPage === 'search') {
      SearchPage({
        onBack: () => {
          this.subPage = '';
        },
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
      })
    } else if (this.subPage === 'history') {
      HistoryPage({
        onBack: () => {
          this.subPage = '';
        },
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
      })
    } else if (this.subPage === 'accounts') {
      AccountsPage({
        onBack: () => {
          this.subPage = '';
        },
        onOpenWebLogin: (site: string, qr: boolean) => {
          this.webLoginSite = site;
          this.webLoginQrMode = qr;
          this.subPage = 'webLogin';
        },
      })
    } else if (this.subPage === 'webLogin') {
      PlatformWebLoginPage({
        site: this.webLoginSite,
        qrMode: this.webLoginQrMode,
        onDone: () => {
          this.subPage = 'accounts';
        },
      })
    } else if (this.subPage === 'links') {
      LinkToolsPage({
        onBack: () => {
          this.subPage = '';
        },
        onOpenRoom: (r: RoomInfo) => this.openRoom(r),
      })
    } else if (this.subPage === 'sync') {
      SyncHomePage({
        onBack: () => {
          this.subPage = '';
        },
        onOpenLanSync: () => {
          this.subPage = 'lanSync';
        },
        onOpenWebDav: () => {
          this.subPage = 'webDav';
        },
      })
    } else if (this.subPage === 'lanSync') {
      LanSyncPage({
        onBack: () => {
          this.subPage = 'sync';
        },
      })
    } else if (this.subPage === 'webDav') {
      WebDavPage({
        onBack: () => {
          this.subPage = 'sync';
        },
      })
    } else if (this.subPage.startsWith('settings:')) {
      SettingsDetailPage({
        section: this.subPage.substring('settings:'.length),
        onBack: () => {
          this.subPage = '';
        },
      })
    }
  }

  @Builder
  DisclaimerDialog() {
    Column({ space: 16 }) {
      Image($r('app.media.app_logo'))
        .width(56)
        .height(56)
        .borderRadius(16)
        .shadow({ radius: 14, color: '#22000000', offsetY: 4 })

      Column({ space: 4 }) {
        Text('欢迎使用 Simple Live')
          .fontSize(20)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))
        Text('使用声明')
          .fontSize(12)
          .fontColor($r('app.color.sl_text_secondary'))
      }

      Column() {
        Text('Simple Live 为第三方开源直播聚合工具，不提供任何直播内容存储与分发。所有直播内容与版权均归原平台及主播所有，请勿用于商业用途。')
          .fontSize(13.5)
          .lineHeight(21)
          .fontColor($r('app.color.sl_text_secondary'))
      }
      .width('100%')
      .padding(14)
      .borderRadius(14)
      .backgroundColor($r('app.color.sl_card_elevated'))

      Button('我已知晓并继续')
        .width('100%')
        .height(46)
        .fontSize(15)
        .fontWeight(FontWeight.Medium)
        .borderRadius(23)
        .backgroundColor(this.accentColor)
        .fontColor('#FFFFFF')
        .onClick(() => {
          AppSettings.shared().disclaimerRead = true;
          AppSettings.shared().saveAll();
          this.showDisclaimer = false;
        })
    }
    .padding({ left: 22, right: 22, top: 24, bottom: 26 })
    .width('100%')
  }

  build() {
    Stack() {
      if (this.subPage.length > 0) {
        Column() {
          this.SubPageContent()
        }
        .width('100%')
        .height('100%')
        .padding({ top: this.subPage === 'room' ? 0 : this.safeTop, bottom: this.subPage === 'room' ? 0 : this.safeBottom })
      } else if (this.isSidebar) {
        // 折叠屏展开态 / 平板 / 2in1 PC：精致左侧导航栏
        Row() {
          Column({ space: 6 }) {
            Row({ space: 10 }) {
              Image($r('app.media.app_logo'))
                .width(34)
                .height(34)
                .borderRadius(10)
              Column({ space: 1 }) {
                Text('Simple Live')
                  .fontSize(15)
                  .fontWeight(FontWeight.Bold)
                  .fontColor($r('app.color.sl_text_primary'))
                Text('多平台直播聚合')
                  .fontSize(10.5)
                  .fontColor($r('app.color.sl_text_tertiary'))
              }
              .alignItems(HorizontalAlign.Start)
            }
            .width('100%')
            .padding({ top: 18, bottom: 16, left: 8, right: 8 })

            ForEach(this.homeOrder, (id: string) => {
              Row({ space: 10 }) {
                SymbolGlyph(this.tabSymbol(id, this.activeTab === id))
                  .fontSize(19)
                  .fontColor([this.activeTab === id ? this.accentColor : $r('app.color.sl_text_secondary')])
                Text(getHomePageLabel(id))
                  .fontSize(14)
                  .fontWeight(this.activeTab === id ? FontWeight.Bold : FontWeight.Medium)
                  .fontColor(this.activeTab === id ? this.accentColor : $r('app.color.sl_text_secondary'))
              }
              .width('100%')
              .height(42)
              .padding({ left: 12, right: 12 })
              .borderRadius(12)
              .backgroundColor(this.activeTab === id ? withAlpha(this.accentColor, '20') : Color.Transparent)
              .onClick(() => {
                this.activeTab = id;
              })
            }, (id: string) => `${id}_${this.activeTab === id ? 1 : 0}_${this.accentColor}`)
          }
          .width(192)
          .height('100%')
          .padding({ left: 12, right: 12, top: this.safeTop, bottom: this.safeBottom })
          .backgroundColor($r('app.color.sl_card_bg'))

          Divider().vertical(true).strokeWidth(0.5).color($r('app.color.sl_divider'))

          Column() {
            this.MainTabContent()
          }
          .layoutWeight(1)
          .height('100%')
          .padding({ top: this.safeTop, bottom: this.safeBottom })
        }
        .width('100%')
        .height('100%')
      } else {
        // 手机竖屏态：精致原生底部导航栏
        Column() {
          Column() {
            this.MainTabContent()
          }
          .layoutWeight(1)
          .width('100%')
          .padding({ top: this.safeTop })

          Divider().strokeWidth(0.5).color($r('app.color.sl_divider'))

          Row() {
            ForEach(this.homeOrder, (id: string) => {
              Column({ space: 3 }) {
                Row() {
                  SymbolGlyph(this.tabSymbol(id, this.activeTab === id))
                    .fontSize(20)
                    .fontColor([this.activeTab === id ? this.accentColor : $r('app.color.sl_text_secondary')])
                }
                .width(50)
                .height(28)
                .borderRadius(14)
                .justifyContent(FlexAlign.Center)
                .alignItems(VerticalAlign.Center)
                .backgroundColor(this.activeTab === id ? withAlpha(this.accentColor, '22') : Color.Transparent)

                Text(getHomePageLabel(id))
                  .fontSize(10.5)
                  .fontWeight(this.activeTab === id ? FontWeight.Bold : FontWeight.Normal)
                  .fontColor(this.activeTab === id ? this.accentColor : $r('app.color.sl_text_secondary'))
              }
              .layoutWeight(1)
              .height(58)
              .backgroundColor(Color.Transparent)
              .justifyContent(FlexAlign.Center)
              .alignItems(HorizontalAlign.Center)
              .onClick(() => {
                this.activeTab = id;
              })
            }, (id: string) => `${id}_${this.activeTab === id ? 1 : 0}_${this.accentColor}`)
          }
          .width('100%')
          .padding({ top: 3, bottom: this.safeBottom })
          .backgroundColor($r('app.color.sl_tab_bar_bg'))
        }
        .width('100%')
        .height('100%')
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.sl_page_bg'))
    .bindSheet($$this.showDisclaimer, this.DisclaimerDialog(), {
      height: SheetSize.FIT_CONTENT,
      dragBar: false,
      showClose: false,
      enableOutsideInteractive: false,
      backgroundColor: $r('app.color.sl_card_bg'),
    })
  }
}
