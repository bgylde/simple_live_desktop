//! 最小化与交换链遮挡共用媒体推进。窗口失焦本身不表示被遮挡。
use super::*;
use crate::decoder::{device_lost_code, hardware_error};

fn probe_error(error: anyhow::Error) -> anyhow::Error {
    // 设备丢失会重建交换链。其他探测故障若只切软解，旧交换链仍处于遮挡，
    // 而探测任务已经退出，帧调度无法再启动。保留原生错误交给渲染失败路径。
    if error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|e| device_lost_code(e.code().0))
    {
        hardware_error(error, "visibility_probe").into()
    } else {
        error
    }
}

impl Room {
    pub(super) fn occluded(&self) -> bool {
        self.renderer.as_ref().is_some_and(Renderer::occluded)
    }

    pub(super) fn inject_occlusion(&mut self) {
        if let Some((frames, ms)) = self.occlude_after
            && self.submitted >= frames
            && let Some(renderer) = self.renderer.as_mut()
            && renderer.inject_occlusion_once(Duration::from_millis(ms.into()))
        {
            self.occlude_after = None;
            println!(
                "occlusion_injected submits={} ms={} elapsed_ms={}",
                self.submitted,
                ms,
                self.first.elapsed().as_millis()
            );
        }
    }

    // 视频直提和合成路径在实际 Present 后都走这里，暂停画面也可能没有下次刷新。
    pub(super) fn watch_after_present(&mut self, window: &Window, cx: &Context<Self>) {
        if self.occlude_after.is_some() {
            self.inject_occlusion();
        }
        if self.occluded() && !self.closing && self.hidden_task.is_none() {
            self.pacing.reset();
            self.update_power();
            self.hidden_task = Some(Self::monitor_hidden(window, cx));
        }
    }

    fn poll_visibility(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<u64>> {
        if self.closing || self.renderer.is_none() {
            return Ok(None);
        }
        if window.is_visible() {
            let renderer = self.renderer.as_mut().unwrap();
            // 遮挡中仅由这个任务按渲染器限定的频率调用 TEST。探测成功后仍要等真实 Present。
            if renderer.probe_visibility().map_err(probe_error)? {
                if let Some(local) = &mut self.local {
                    local.resume_wakes();
                }
                self.last_pattern_tick = None;
                self.last_layout = None;
                self.update_power();
                cx.notify();
                return Ok(None);
            }
        }
        // 维持音频主时钟，逐次释放到期帧。解码器和直播队列不能因为遮挡而堵塞。
        if self.paused() || self.local.is_none() {
            return Ok(Some(90));
        }
        self.advance_hidden(window, cx)?;
        Ok(Some(8))
    }

    pub(super) fn monitor_hidden(window: &Window, cx: &Context<Self>) -> gpui::Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let tick = cx.update(|window, cx| {
                    this.update(cx, |room, cx| {
                        let result = room.poll_visibility(window, cx);
                        if !matches!(result, Ok(Some(_))) {
                            room.hidden_task = None;
                        }
                        match result {
                            Ok(tick) => tick,
                            Err(e) => {
                                room.fail(e, window, cx);
                                None
                            }
                        }
                    })
                });
                let Ok(Ok(Some(ms))) = tick else { break };
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
            }
        })
    }

    fn advance_hidden(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(local) = self.local.as_mut() else {
            return Ok(());
        };
        let position = self.session.position();
        let advanced = local.advance_hidden(position, window.is_visible())?;
        let starting =
            advanced && matches!(self.session.state(), State::Opening | State::Buffering);
        if starting {
            let generation = self.session.generation();
            if self.session.state() == State::Opening {
                let mode = local
                    .snapshot()
                    .actual()
                    .ok_or_else(|| anyhow!("缺少解码器信息"))?;
                self.session.report(generation, Signal::Tracks)?;
                self.session
                    .report(generation, Signal::DecoderChanged(mode))?;
            }
            self.session.report(generation, Signal::HiddenFrame)?;
        }
        if let Some(partial) = local.finished(position)? {
            self.finish_media(partial)?;
            self.dismiss(window, cx);
        } else if advanced {
            self.live_video_progress(false);
            if starting {
                self.events();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::probe_error;
    use windows::{Win32::Graphics::Dxgi::*, core::Error};

    #[test]
    fn visibility_probe_failure_never_leaves_a_software_retry_on_an_occluded_chain() {
        for code in [
            DXGI_ERROR_INVALID_CALL,
            DXGI_ERROR_DEVICE_REMOVED,
            DXGI_ERROR_DEVICE_RESET,
        ] {
            let native =
                anyhow::Error::new(Error::from_hresult(code)).context("DXGI Present(TEST)");
            let error = probe_error(native);
            if code == DXGI_ERROR_INVALID_CALL {
                assert!(error.downcast_ref::<player_ffmpeg::MediaError>().is_none());
                assert_eq!(error.downcast_ref::<Error>().unwrap().code(), code);
            } else {
                let media = error.downcast_ref::<player_ffmpeg::MediaError>().unwrap();
                assert_eq!(media.kind, "device_lost");
                assert_eq!(media.native_code, Some(code.0));
                assert!(crate::decoder::can_fallback(
                    player_core::DecoderMode::Auto,
                    false,
                    media
                ));
            }
        }
    }
}
