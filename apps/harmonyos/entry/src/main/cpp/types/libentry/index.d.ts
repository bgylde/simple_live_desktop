export const initNative: (filesDir: string) => boolean;
export const invokeAsync: (method: string, paramsJson: string) => Promise<string>;
export const invokeSync: (method: string, paramsJson: string) => string;
export const releaseHandle: (handle: number) => void;
export const readCardCoverAsync: (reqHandle: number, coverHandle: number) => Promise<ArrayBuffer>;
export const zipAppendAsync: (zipHandle: number, chunk: ArrayBuffer) => Promise<void>;
export const backupReadChunkAsync: (backupHandle: number) => Promise<ArrayBuffer>;
export const douyuSendBinary: (douyuHandle: number, connId: number, data: ArrayBuffer) => void;
export const setClipboardCallback: (cb: (url: string) => void) => void;
export const ticketCopyLink: (ticketHandle: number, sourceIndex: number) => boolean;
export const playerSetEventCallback: (cb?: (jsonPayload: string) => void) => void;
export const playerSetSurface: (surfaceId: string) => void;
export const playerDetachSurface: () => void;
export const playerSetBufferProfile: (
  targetMs: number,
  resumeMs: number,
  catchUpStartMs: number,
  catchUpStopMs: number,
  maxDropAheadMs: number
) => void;
export const playerSetVolume: (volume: number) => void;
export const playerSetMuted: (muted: boolean) => void;
export const playerSetPaused: (paused: boolean) => void;
export const playerSetPreferSoftware: (preferSoftware: boolean) => void;
export const playerOpenAsync: (ticketHandle: number, sourceIndex: number) => Promise<string>;
export const playerStop: () => void;
export const playerGetStats: () => string;
