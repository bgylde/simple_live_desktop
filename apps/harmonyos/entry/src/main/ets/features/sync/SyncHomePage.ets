import { picker, fileIo } from '@kit.CoreFileKit';
import { promptAction } from '@kit.ArkUI';
import { common } from '@kit.AbilityKit';
import { ImportSummary, collectionLabel, errorLabel, withAlpha } from '../../core/AppModels';
import { AppSettings } from '../../core/AppSettings';
import { BridgeError, NativeBridge } from '../../core/NativeBridge';
import { SyncCoordinator } from '../../core/SyncCoordinator';
import { IconBadge, SubPageHeader } from '../common/CommonViews';

@Component
export struct SyncHomePage {
  public onBack: () => void = () => {};
  public onOpenLanSync: () => void = () => {};
  public onOpenWebDav: () => void = () => {};

  @State private statusNote: string = '';
  @State private undoSummary: string | null = null;
  @State private activeSheet: string = '';
  @State private sheetOpen: boolean = false;
  @State private pendingSummary: ImportSummary | null = null;
  @State private zipHandle: number = 0;
  @State private zipLists: string[] = [];

  aboutToAppear(): void {
    this.refreshUndo();
  }

  aboutToDisappear(): void {
    this.releasePending();
    this.releaseZip();
  }

  private async refreshUndo(): Promise<void> {
    this.undoSummary = await SyncCoordinator.shared().lastUndoSummary();
  }

  private releasePending(): void {
    if (this.pendingSummary !== null && this.pendingSummary.plan > 0) {
      NativeBridge.releaseHandle(this.pendingSummary.plan);
    }
    this.pendingSummary = null;
  }

  private releaseZip(): void {
    if (this.zipHandle > 0) {
      NativeBridge.releaseHandle(this.zipHandle);
      this.zipHandle = 0;
    }
    this.zipLists = [];
  }

  private async undoLast(): Promise<void> {
    const n = await SyncCoordinator.shared().undo();
    promptAction.showToast({ message: n > 0 ? `已撤销 ${n} 项变更` : '暂无可撤销操作' });
    this.refreshUndo();
  }

  private async exportZipBackup(): Promise<void> {
    const ctx = AppStorage.get<common.UIAbilityContext>('sl_ability_ctx');
    if (ctx === undefined) {
      return;
    }
    let backupHandle = 0;
    try {
      const savePicker = new picker.DocumentViewPicker(ctx);
      const uris = await savePicker.save({
        newFileNames: [`simple_live_backup_${Date.now()}.zip`],
      });
      if (uris.length === 0) {
        return;
      }
      backupHandle = await NativeBridge.libListBackup(SyncCoordinator.shared().library());
      const file = fileIo.openSync(uris[0], fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.CREATE | fileIo.OpenMode.TRUNC);
      while (true) {
        const chunk = await NativeBridge.backupReadChunk(backupHandle);
        if (chunk.byteLength === 0) {
          break;
        }
        fileIo.writeSync(file.fd, chunk);
      }
      fileIo.closeSync(file);
      promptAction.showToast({ message: '备份 ZIP 已导出' });
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Storage';
      promptAction.showToast({ message: `导出失败：${errorLabel(code)}` });
    } finally {
      if (backupHandle > 0) {
        NativeBridge.releaseHandle(backupHandle);
      }
    }
  }

  private async importZipFile(): Promise<void> {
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
      this.releaseZip();
      const zip = NativeBridge.zipNew();
      const file = fileIo.openSync(uris[0], fileIo.OpenMode.READ_ONLY);
      const buf = new ArrayBuffer(64 * 1024);
      while (true) {
        const n = fileIo.readSync(file.fd, buf);
        if (n <= 0) {
          break;
        }
        await NativeBridge.zipAppend(zip, n === buf.byteLength ? buf.slice(0) : buf.slice(0, n));
      }
      fileIo.closeSync(file);
      const lists = await NativeBridge.zipFinish(zip);
      this.zipHandle = zip;
      this.zipLists = lists;
      this.activeSheet = 'zip';
      this.sheetOpen = true;
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Malformed';
      promptAction.showToast({ message: `读取 ZIP 失败：${errorLabel(code)}` });
    }
  }

  private async applyZipAll(overlay: boolean): Promise<void> {
    if (this.zipHandle <= 0) {
      return;
    }
    try {
      const report = await NativeBridge.zipApplyAll(this.zipHandle, SyncCoordinator.shared().library(), overlay);
      this.sheetOpen = false;
      this.activeSheet = '';
      this.releaseZip();
      SyncCoordinator.shared().notifyLibraryChanged();
      this.statusNote = report.summary;
      this.refreshUndo();
      promptAction.showToast({ message: overlay ? '已整包覆盖导入' : '已一键合并导入' });
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Malformed';
      promptAction.showToast({ message: errorLabel(code) });
    }
  }

  private async previewZipList(collection: string): Promise<void> {
    if (this.zipHandle <= 0) {
      return;
    }
    try {
      const summary = await NativeBridge.zipPreview(this.zipHandle, SyncCoordinator.shared().library(), collection);
      this.releasePending();
      this.pendingSummary = summary;
      this.activeSheet = 'preview';
      this.sheetOpen = true;
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Malformed';
      promptAction.showToast({ message: errorLabel(code) });
    }
  }

  private async confirmMerge(): Promise<void> {
    if (this.pendingSummary === null) {
      return;
    }
    try {
      const n = await NativeBridge.libMerge(SyncCoordinator.shared().library(), this.pendingSummary.plan);
      this.sheetOpen = false;
      this.activeSheet = '';
      this.releasePending();
      SyncCoordinator.shared().notifyLibraryChanged();
      this.refreshUndo();
      promptAction.showToast({ message: `已合并 ${n} 项变更` });
    } catch (e) {
      const code = e instanceof BridgeError ? e.code : 'Malformed';
      promptAction.showToast({ message: errorLabel(code) });
    }
  }

  @Builder
  ZipSheetBuilder() {
    Column({ space: 12 }) {
      Text('ZIP 备份导入')
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor($r('app.color.sl_text_primary'))
        .width('100%')
      Text(`检测到列表：${this.zipLists.map((c: string) => collectionLabel(c)).join('、')}`)
        .fontSize(13)
        .fontColor($r('app.color.sl_text_secondary'))
        .width('100%')
      Button('一键合并全部列表')
        .width('100%')
        .height(44)
        .borderRadius(22)
        .backgroundColor(AppSettings.shared().accentColor)
        .fontColor('#FFFFFF')
        .onClick(() => this.applyZipAll(false))
      Text('或逐项预览导入：')
        .fontSize(12)
        .fontColor($r('app.color.sl_text_secondary'))
        .width('100%')
      ForEach(this.zipLists, (c: string) => {
        Button(`预览 ${collectionLabel(c)}`)
          .width('100%')
          .height(42)
          .borderRadius(14)
          .backgroundColor($r('app.color.sl_card_elevated'))
          .fontColor($r('app.color.sl_text_primary'))
          .onClick(() => this.previewZipList(c))
      }, (c: string) => c)
    }
    .padding(20)
    .width('100%')
  }

  @Builder
  PreviewSheetBuilder() {
    Column({ space: 14 }) {
      if (this.pendingSummary !== null) {
        Text(`预览导入：${collectionLabel(this.pendingSummary.collection)}`)
          .fontSize(18)
          .fontWeight(FontWeight.Bold)
          .fontColor($r('app.color.sl_text_primary'))
          .width('100%')
        Text(`新增 ${this.pendingSummary.added} · 冲突更新 ${this.pendingSummary.mergeUpdates} · 跳过 ${this.pendingSummary.skipped} · 无变化 ${this.pendingSummary.unchanged}`)
          .fontSize(13)
          .fontColor($r('app.color.sl_text_secondary'))
          .padding(12)
          .borderRadius(12)
          .backgroundColor($r('app.color.sl_card_elevated'))
          .width('100%')
        Row({ space: 10 }) {
          Button('取消')
            .layoutWeight(1)
            .height(42)
            .borderRadius(21)
            .backgroundColor($r('app.color.sl_card_elevated'))
            .fontColor($r('app.color.sl_text_primary'))
            .onClick(() => {
              this.sheetOpen = false;
              this.activeSheet = '';
              this.releasePending();
            })
          Button('合并导入')
            .layoutWeight(1)
            .height(42)
            .borderRadius(21)
            .backgroundColor(AppSettings.shared().accentColor)
            .fontColor('#FFFFFF')
            .onClick(() => this.confirmMerge())
        }
        .width('100%')
      }
    }
    .padding(20)
    .width('100%')
  }

  @Builder
  ActiveSheetBuilder() {
    if (this.activeSheet === 'zip') {
      this.ZipSheetBuilder()
    } else if (this.activeSheet === 'preview') {
      this.PreviewSheetBuilder()
    }
  }

  build() {
    Column() {
      SubPageHeader({
        title: '同步与备份',
        subtitle: '多端无损合并关注、历史与屏蔽词',
        onBack: () => this.onBack(),
      })

      Scroll() {
        Column({ space: 12 }) {
          // 局域网同步卡片
          Column({ space: 10 }) {
            Row({ space: 12 }) {
              IconBadge({
                symbol: $r('sys.symbol.ohos_wifi'),
                iconSize: 20,
                boxSize: 42,
                radius: 12,
                tint: $r('app.color.sl_text_primary'),
                bgColor: $r('app.color.sl_pill_bg'),
              })
              Column({ space: 3 }) {
                Text('局域网同步')
                  .fontSize(16)
                  .fontWeight(FontWeight.Bold)
                  .fontColor($r('app.color.sl_text_primary'))
                Text('V2 双向无损合并 · 仅停留页面期间监听')
                  .fontSize(11.5)
                  .fontColor($r('app.color.sl_text_secondary'))
              }
              .layoutWeight(1)
              .alignItems(HorizontalAlign.Start)

              Button('进入')
                .height(34)
                .padding({ left: 16, right: 16 })
                .fontSize(13)
                .fontWeight(FontWeight.Medium)
                .borderRadius(17)
                .backgroundColor(AppSettings.shared().accentColor)
                .fontColor('#FFFFFF')
                .onClick(() => this.onOpenLanSync())
            }
            .width('100%')
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .shadow({ radius: 10, color: '#0A000000', offsetY: 2 })
          .width('100%')

          // WebDAV 同步卡片
          Column({ space: 10 }) {
            Row({ space: 12 }) {
              IconBadge({
                symbol: $r('sys.symbol.icloud_fill'),
                iconSize: 20,
                boxSize: 42,
                radius: 12,
                tint: $r('app.color.sl_text_primary'),
                bgColor: $r('app.color.sl_pill_bg'),
              })
              Column({ space: 3 }) {
                Text('WebDAV 云端同步')
                  .fontSize(16)
                  .fontWeight(FontWeight.Bold)
                  .fontColor($r('app.color.sl_text_primary'))
                Text(AppSettings.shared().davConfigured ? AppSettings.shared().davUrl : '未配置 WebDAV 服务')
                  .fontSize(11.5)
                  .fontColor(AppSettings.shared().davConfigured ? '#16A34A' : $r('app.color.sl_text_secondary'))
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
              }
              .layoutWeight(1)
              .alignItems(HorizontalAlign.Start)

              Button('配置')
                .height(34)
                .padding({ left: 16, right: 16 })
                .fontSize(13)
                .fontWeight(FontWeight.Medium)
                .borderRadius(17)
                .backgroundColor(withAlpha(AppSettings.shared().accentColor, '1E'))
                .fontColor(AppSettings.shared().accentColor)
                .onClick(() => this.onOpenWebDav())
            }
            .width('100%')
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .shadow({ radius: 10, color: '#0A000000', offsetY: 2 })
          .width('100%')

          // 本地 ZIP 备份卡片
          Column({ space: 14 }) {
            Row({ space: 12 }) {
              IconBadge({
                symbol: $r('sys.symbol.externaldrive_fill'),
                iconSize: 20,
                boxSize: 42,
                radius: 12,
                tint: $r('app.color.sl_text_primary'),
                bgColor: $r('app.color.sl_pill_bg'),
              })
              Column({ space: 3 }) {
                Text('本地 ZIP 备份')
                  .fontSize(16)
                  .fontWeight(FontWeight.Bold)
                  .fontColor($r('app.color.sl_text_primary'))
                Text('兼容桌面端、Android 与 iOS 备份格式')
                  .fontSize(11.5)
                  .fontColor($r('app.color.sl_text_secondary'))
              }
              .layoutWeight(1)
              .alignItems(HorizontalAlign.Start)
            }
            .width('100%')

            Row({ space: 10 }) {
              Button() {
                Row({ space: 6 }) {
                  SymbolGlyph($r('sys.symbol.square_and_arrow_down'))
                    .fontSize(15)
                    .fontColor(['#FFFFFF'])
                  Text('导出 ZIP').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor('#FFFFFF')
                }
              }
              .layoutWeight(1)
              .height(42)
              .borderRadius(21)
              .backgroundColor(AppSettings.shared().accentColor)
              .onClick(() => this.exportZipBackup())

              Button() {
                Row({ space: 6 }) {
                  SymbolGlyph($r('sys.symbol.folder_fill'))
                    .fontSize(15)
                    .fontColor([$r('app.color.sl_text_primary')])
                  Text('导入 ZIP').fontSize(13.5).fontWeight(FontWeight.Medium).fontColor($r('app.color.sl_text_primary'))
                }
              }
              .layoutWeight(1)
              .height(42)
              .borderRadius(21)
              .backgroundColor($r('app.color.sl_card_elevated'))
              .onClick(() => this.importZipFile())
            }
          }
          .padding(16)
          .borderRadius(16)
          .backgroundColor($r('app.color.sl_card_bg'))
          .border({ width: 0.5, color: $r('app.color.sl_card_border') })
          .shadow({ radius: 10, color: '#0A000000', offsetY: 2 })
          .width('100%')

          if (this.undoSummary !== null) {
            Row({ space: 10 }) {
              SymbolGlyph($r('sys.symbol.arrow_2_circlepath'))
                .fontSize(18)
                .fontColor([AppSettings.shared().accentColor])
              Text(`最近变更：${this.undoSummary}`)
                .fontSize(12.5)
                .fontColor($r('app.color.sl_text_primary'))
                .layoutWeight(1)
              Button('撤销')
                .fontSize(12)
                .height(30)
                .padding({ left: 12, right: 12 })
                .borderRadius(15)
                .backgroundColor(withAlpha(AppSettings.shared().accentColor, '20'))
                .fontColor(AppSettings.shared().accentColor)
                .onClick(() => this.undoLast())
            }
            .padding(14)
            .borderRadius(14)
            .backgroundColor($r('app.color.sl_card_bg'))
            .border({ width: 0.5, color: $r('app.color.sl_card_border') })
            .width('100%')
          }

          if (this.statusNote.length > 0) {
            Text(this.statusNote)
              .fontSize(12.5)
              .fontColor($r('app.color.sl_text_secondary'))
              .padding({ left: 4, right: 4 })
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
    .bindSheet($$this.sheetOpen, this.ActiveSheetBuilder(), {
      height: SheetSize.MEDIUM,
      backgroundColor: $r('app.color.sl_card_bg'),
      onDisappear: () => {
        this.releaseZip();
        this.releasePending();
        this.activeSheet = '';
      },
    })
  }
}
