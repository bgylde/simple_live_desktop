import { webSocket } from '@kit.NetworkKit';
import { NativeBridge } from './NativeBridge';

export class DouyuWsBridge {
  private douyuHandle: number = 0;
  private endpoint: string = '';
  private running: boolean = false;
  private sockets: Map<number, webSocket.WebSocket> = new Map();

  public start(douyuHandle: number): void {
    if (douyuHandle <= 0 || this.running) {
      return;
    }
    this.douyuHandle = douyuHandle;
    this.running = true;
    this.runLoop(douyuHandle);
  }

  public stop(): void {
    this.running = false;
    this.sockets.forEach((ws: webSocket.WebSocket) => {
      try {
        ws.close();
      } catch {
        // ignore
      }
    });
    this.sockets.clear();
    if (this.douyuHandle > 0) {
      NativeBridge.releaseHandle(this.douyuHandle);
      this.douyuHandle = 0;
    }
  }

  private async runLoop(handle: number): Promise<void> {
    try {
      const info = await NativeBridge.douyuInfo(handle);
      if (this.douyuHandle !== handle) {
        return;
      }
      this.endpoint = (info['endpoint'] as string) ?? 'wss://danmuproxy.douyu.com:8506/';
    } catch {
      return;
    }
    while (this.running && this.douyuHandle === handle) {
      let action: Record<string, Object> | null = null;
      try {
        action = await NativeBridge.douyuNextAction(handle);
      } catch {
        break;
      }
      if (!this.running || this.douyuHandle !== handle || action === null) {
        break;
      }
      const kind = action['kind'] as string;
      const id = action['id'] as number;
      if (kind === 'open') {
        this.openSocket(id);
      } else if (kind === 'send') {
        const ws = this.sockets.get(id);
        const bytesArr = action['bytes'] as number[];
        if (ws !== undefined && bytesArr !== undefined) {
          const buf = new ArrayBuffer(bytesArr.length);
          const view = new Uint8Array(buf);
          for (let i = 0; i < bytesArr.length; i++) {
            view[i] = bytesArr[i];
          }
          try {
            ws.send(buf);
          } catch {
            // ignore
          }
        }
      } else if (kind === 'close') {
        const ws = this.sockets.get(id);
        if (ws !== undefined) {
          this.sockets.delete(id);
          try {
            ws.close();
          } catch {
            // ignore
          }
        }
      }
    }
  }

  private openSocket(id: number): void {
    const ws = webSocket.createWebSocket();
    this.sockets.set(id, ws);
    const handle = this.douyuHandle;
    ws.on('open', () => {
      if (this.running && this.douyuHandle === handle) {
        NativeBridge.douyuOpened(handle, id);
      }
    });
    ws.on('message', (_err, value) => {
      if (!this.running || this.douyuHandle !== handle) {
        return;
      }
      if (value instanceof ArrayBuffer) {
        NativeBridge.douyuBinary(handle, id, value);
      }
    });
    ws.on('close', (_err, value) => {
      if (this.running && this.douyuHandle === handle && this.sockets.get(id) === ws) {
        this.sockets.delete(id);
        const code = value !== undefined && value.code !== undefined ? value.code : 1000;
        NativeBridge.douyuClosed(handle, id, code);
      }
    });
    ws.on('error', () => {
      if (this.running && this.douyuHandle === handle) {
        NativeBridge.douyuFailed(handle, id, 503, false);
      }
    });
    ws.connect(this.endpoint).catch(() => {
      if (this.running && this.douyuHandle === handle) {
        NativeBridge.douyuFailed(handle, id, 503, false);
      }
    });
  }
}
