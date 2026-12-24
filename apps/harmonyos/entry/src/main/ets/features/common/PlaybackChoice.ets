import { AppSettings } from '../../core/AppSettings';

@Component
export struct PlaybackChoice {
  title: string = '';
  values: string[] = [];
  labels: string[] = [];
  @Prop selected: string = '';
  onSelect: (value: string) => void = () => {};

  build() {
    Column({ space: 8 }) {
      Text(this.title).fontSize(14).fontColor($r('app.color.sl_text_primary')).width('100%')
      Row({ space: 4 }) {
        ForEach(this.values, (value: string, index: number) => {
          Text(this.labels[index])
            .layoutWeight(1)
            .height(36)
            .textAlign(TextAlign.Center)
            .maxLines(1)
            .fontSize(13)
            .minFontSize(10)
            .maxFontSize(13)
            .borderRadius(10)
            .backgroundColor(this.selected === value ? AppSettings.shared().accentColor : Color.Transparent)
            .fontColor(this.selected === value ? '#FFFFFF' : $r('app.color.sl_text_primary'))
            .onClick(() => this.onSelect(value))
        }, (value: string) => value)
      }
      .width('100%')
      .backgroundColor($r('app.color.sl_card_elevated'))
      .padding(3)
      .borderRadius(12)
    }
    .width('100%')
  }
}
