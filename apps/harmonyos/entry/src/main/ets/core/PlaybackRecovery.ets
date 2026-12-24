export interface PlaybackIssue {
  stage: string;
  reason: string;
  detail: string;
}

export interface RecoveryAction {
  kind: 'retry' | 'switchSource' | 'lowerQuality' | 'refreshExpired' | 'fail';
  nextIndex?: number;
  delayMs?: number;
  message?: string;
}

export interface RecoveryStats {
  automaticRetries: number;
  sourceFallbacks: number;
  qualityFallbacks: number;
}

export class PlaybackRecoveryPlanner {
  public static readonly MAX_RETRIES_PER_SOURCE: number = 2;
  public static readonly MAX_TOTAL_RETRIES: number = 6;

  public sourceIndex: number = 0;
  public sourceCount: number = 1;
  public stats: RecoveryStats = {
    automaticRetries: 0,
    sourceFallbacks: 0,
    qualityFallbacks: 0,
  };

  private retriesOnCurrent: number = 0;
  private triedSources: Set<number> = new Set();
  private expiredRefreshed: boolean = false;

  public beginSession(sourceIndex: number, sourceCount: number, sameRoom: boolean): void {
    if (!sameRoom) {
      this.stats = { automaticRetries: 0, sourceFallbacks: 0, qualityFallbacks: 0 };
      this.expiredRefreshed = false;
      this.triedSources.clear();
    }
    this.sourceCount = Math.max(1, sourceCount);
    this.sourceIndex = Math.max(0, Math.min(sourceIndex, this.sourceCount - 1));
    this.retriesOnCurrent = 0;
    this.triedSources.add(this.sourceIndex);
  }

  public selectSource(idx: number): void {
    this.sourceIndex = idx;
    this.retriesOnCurrent = 0;
    this.triedSources.add(idx);
  }

  public markStable(): void {
    this.retriesOnCurrent = 0;
  }

  public plan(issue: PlaybackIssue, hasLowerQuality: boolean): RecoveryAction {
    if (issue.reason === 'cancelled') {
      return { kind: 'fail', message: '播放已取消' };
    }
    if (issue.reason === 'expired') {
      if (!this.expiredRefreshed) {
        this.expiredRefreshed = true;
        return { kind: 'refreshExpired', message: '正在刷新播放地址' };
      }
      return { kind: 'fail', message: '播放地址已过期' };
    }
    if (issue.reason === 'forbidden' || issue.reason === 'rate_limited' || issue.reason === 'not_found') {
      return { kind: 'fail', message: PlaybackRecoveryPlanner.userMessage(issue.reason) };
    }

    const skipRetries = issue.reason === 'unsupported' || issue.reason === 'decoding' || issue.reason === 'noAudio';
    if (
      !skipRetries &&
      this.retriesOnCurrent < PlaybackRecoveryPlanner.MAX_RETRIES_PER_SOURCE &&
      this.stats.automaticRetries < PlaybackRecoveryPlanner.MAX_TOTAL_RETRIES
    ) {
      this.retriesOnCurrent++;
      this.stats.automaticRetries++;
      const delay = this.retriesOnCurrent === 1 ? 400 : 900;
      return { kind: 'retry', delayMs: delay, message: '正在重连…' };
    }

    for (let step = 1; step < this.sourceCount; step++) {
      const candidate = (this.sourceIndex + step) % this.sourceCount;
      if (!this.triedSources.has(candidate)) {
        this.sourceIndex = candidate;
        this.retriesOnCurrent = 0;
        this.triedSources.add(candidate);
        this.stats.sourceFallbacks++;
        return {
          kind: 'switchSource',
          nextIndex: candidate,
          delayMs: skipRetries ? 100 : 350,
          message: '正在切换线路…',
        };
      }
    }

    if (hasLowerQuality && this.stats.qualityFallbacks < 3) {
      this.stats.qualityFallbacks++;
      this.triedSources.clear();
      this.retriesOnCurrent = 0;
      return { kind: 'lowerQuality', message: '正在尝试较低画质…' };
    }

    return { kind: 'fail', message: PlaybackRecoveryPlanner.userMessage(issue.reason) };
  }

  public static userMessage(reason: string): string {
    switch (reason) {
      case 'expired':
        return '播放地址已过期';
      case 'forbidden':
        return '站点拒绝访问该线路';
      case 'rate_limited':
        return '请求过于频繁，请稍后再试';
      case 'not_found':
        return '直播间不存在或已下播';
      case 'unsupported':
        return '当前线路编码或格式不受支持';
      case 'malformed':
        return '直播流数据格式异常';
      case 'timeout':
        return '连接或缓冲超时';
      case 'decoding':
        return '视频解码异常';
      default:
        return '网络连接中断';
    }
  }
}
