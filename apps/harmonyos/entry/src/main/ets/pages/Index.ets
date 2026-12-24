import { RootShell } from '../features/RootShell';
import { invokeBackHandler } from '../core/AppModels';

@Entry
@Component
struct Index {
  onBackPress(): boolean {
    return invokeBackHandler();
  }

  build() {
    Column() {
      RootShell()
    }
    .width('100%')
    .height('100%')
  }
}
