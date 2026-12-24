import { UIContext } from '@kit.ArkUI';

export function showToast(context: UIContext, message: string): void {
  try {
    context.getPromptAction().showToast({ message });
  } catch {
    // 异步操作结束时窗口可能已关闭，提示失败不应改变操作结果。
  }
}
