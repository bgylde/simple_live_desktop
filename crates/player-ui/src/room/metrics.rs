use std::{
    io::Write,
    path::Path,
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};

use super::local::Counts;
use crate::{cli::Simulation, decoder::mode_name};
use anyhow::Result;
use serde_json::json;

/// 当前窗口所有交换链路径的累计值。与仅统计硬件解码的 hw_* 采样增量分开。
#[derive(Default, Clone, Copy)]
pub(super) struct Presentation {
    occluded: u64,
    busy: u64,
    probes: u64,
    recoveries: u64,
    deferred: u64,
    injections: u64,
    visibility: player_renderer::VisibilityStats,
    draw_max_us: Option<u64>,
    present_max_us: Option<u64>,
}

impl From<&player_renderer::Renderer> for Presentation {
    fn from(renderer: &player_renderer::Renderer) -> Self {
        let gpu = renderer.gpu_stats();
        Self {
            occluded: gpu.present_occluded,
            busy: gpu.present_still_drawing,
            probes: gpu.visibility_probes,
            recoveries: gpu.visibility_recoveries,
            deferred: gpu.visibility_deferred,
            injections: gpu.occlusion_injections,
            visibility: renderer.visibility_stats(),
            draw_max_us: gpu.all_draw_max_us,
            present_max_us: gpu.all_present_max_us,
        }
    }
}

#[derive(Default)]
pub(super) struct Display {
    #[cfg(feature = "client")]
    interaction: Option<super::client::Interaction>,
    late: super::perf::lateness::Batch,
    layout: Option<super::Layout>,
    ui_layout: Option<super::Layout>,
    can_capture: bool,
    mode: &'static str,
    enabled: bool,
    menu: bool,
    effect_open: bool,
    paused: bool,
    keyword_editing: bool,
    chat_numbers: (u16, usize, &'static str),
    power: super::power::Counters,
    activity: super::perf::Activity,
    dxgi: (Option<u32>, Option<u32>),
    presentation: Option<Presentation>,
    brightness: u8,
}

impl Display {
    pub fn new(room: &super::Room) -> Self {
        use super::Mode::*;
        Self {
            #[cfg(feature = "client")]
            interaction: room.station.as_ref().map(|s| s.interaction),
            late: room.perf.take_lateness(),
            layout: room.last_layout,
            ui_layout: room.ui_layout,
            can_capture: room.can_capture(),
            power: room.awake.counters(),
            activity: room.activity,
            mode: match room.mode {
                Normal => "normal",
                Mini => "mini",
                Fill => "fill",
                Fullscreen => "fullscreen",
            },
            enabled: room.enabled,
            menu: room.menu,
            effect_open: room.menu && room.ui.effect_open,
            paused: room.paused(),
            keyword_editing: room.keyword_editing,
            chat_numbers: room.chat_numbers,
            presentation: room
                .renderer
                .as_ref()
                .map(Presentation::from)
                .or(room.failed_presentation),
            brightness: room.shade.brightness(),
            dxgi: room
                .renderer
                .as_ref()
                .map(|r| r.present_counts())
                .unwrap_or_default(),
        }
    }
}

pub struct Sample {
    pub live: Option<super::live::Report>,
    pub generation: u64,
    pub elapsed: Duration,
    pub submits: u64,
    pub inactive_submits: u64,
    pub local: Option<Counts>,
    pub sound: Option<(player_audio::Snapshot, super::sound::SyncStats)>,
    pub volume: f32,
    pub muted: bool,
    pub adapter: Option<String>,
    pub visible: usize,
    pub(super) comments: super::danmaku::Stats,
    pub(super) perf: super::perf::Times,
    pub(super) screenshot_reads: [u64; 2],
    pub(super) display: Display,
    pub reason: Option<&'static str>,
}

impl Sample {
    fn json(&self, run: &str, previous: u64, last: Counts) -> serde_json::Value {
        let summary = self.reason.is_some();
        // Present 成功只说明 DXGI 接收了提交，不代表屏幕实际显示或解码帧数。
        let mut value = json!({
            "schema": 1, "run_id": run, "generation": self.generation,
            "kind": if summary { "summary" } else { "sample" },
            "inactive_submits_total": self.inactive_submits,
            "elapsed_ms": self.elapsed.as_millis(), "renderer": "D3D11 DXGI HWND + GPUI DComp",
            "adapter": self.adapter,
            "pattern_submits": if summary { self.submits } else { self.submits - previous },
            "danmaku_visible": self.visible, "end_reason": self.reason,
            "error_kind": self.reason.filter(|r| r.ends_with("_error")),
            "decoder": null, "pixel_format": null, "decoded": null, "presented_unique": null,
            "cpu_pct": null, "private_ws_mib": null, "private_bytes_mib": null,
            "gpu_dedicated_mib": null, "gpu_shared_mib": null, "dropped_late": null,
            "discarded_on_switch": null, "audio_underruns": null, "av_delta_ms": null,
            "queue_ms": null, "readbacks": null, "gpu_copies": null, "reconnects": null,
            "fallback_reason": null
        });
        if let Some(c) = self.local {
            let delta = |count: u64, old| {
                if summary {
                    count
                } else {
                    count.saturating_sub(old)
                }
            };
            let decoder = json!({
                "decoder_requested": mode_name(c.requested),
                "decoder": c.actual().map(mode_name),
                "simulation": c.simulation.map(|s| match s {Simulation::Unsupported => "unsupported", Simulation::DeviceLost => "device-lost"}),
                "surface_format": c.surface,
                "pool_size": c.pool_size, "peak_frame_leases": c.peak_leases,
                "video_processes": delta(c.gpu.video_processes, last.gpu.video_processes),
                "gpu_copies": delta(c.gpu.gpu_copies, last.gpu.gpu_copies),
                "shared_frames": delta(c.gpu.shared_frames, last.gpu.shared_frames),
                "readbacks": delta(c.gpu.readbacks, last.gpu.readbacks),
                "gpu_peak_in_flight": c.gpu.peak_in_flight,
                "gpu_wait_us": delta(c.gpu.wait_us, last.gpu.wait_us),
                "pool_exhaustions": delta(c.gpu.pool_exhaustions, last.gpu.pool_exhaustions),
                "fallback_reason": c.fallback,
                "fallback_native_code": c.fallback_native_code, "device_rebuilt": c.rebuilt,
                "fallback_count": u64::from(c.fallback.is_some()),
                "error_kind": c.error_kind.or(self.reason.filter(|r|r.ends_with("_error"))),
                "native_code": c.native_code,
            });
            let frames = json!({
                "hardware_decoded": delta(c.hardware, last.hardware),
                "software_decoded": delta(c.software, last.software),
                "replayed": delta(c.replayed, last.replayed),
                "discarded_on_switch": delta(c.discarded, last.discarded),
                "discarded_hidden": delta(c.hidden, last.hidden),
                "discarded_occluded": delta(c.occluded, last.occluded),
                "pixel_format": c.format,
                "in_flight": c.decoded.saturating_sub(c.consumed() + c.discarded),
                "pattern_submits": null,
                "video_submits": delta(self.submits, previous),
                "decoded": delta(c.decoded, last.decoded),
                "presented_unique": delta(c.presented, last.presented),
                "software_uploads": delta(c.uploads, last.uploads),
                "dropped_late": delta(c.late, last.late),
                "future_holds": delta(c.future_holds, last.future_holds),
                "presented_size": c.visible_size,
                "presented_codec": c.presented_codec,
                "first_pts_us": c.first, "last_pts_us": c.last,
                "first_presented_pts_us": c.first_presented, "last_presented_pts_us": c.last_presented,
                "presented_tail_us": c.tail,
                "non_monotonic": c.backwards, "missing_pts": c.missing, "reanchors": c.reanchors,
                "drained": c.drained, "partial": c.partial
            });
            let pacing = json!({
                "waitable_active": c.gpu.waitable_active,
                "latency_deferrals": delta(c.gpu.latency_deferrals, last.gpu.latency_deferrals),
                "gate_fallbacks": delta(c.gpu.gate_fallbacks, last.gpu.gate_fallbacks),
                "pool_flushes": delta(c.gpu.pool_flushes, last.gpu.pool_flushes),
                "hw_present_rejected": delta(c.gpu.present_rejected, last.gpu.present_rejected),
                "hw_draw_max_us": c.gpu.draw_max_us, "hw_present_max_us": c.gpu.present_max_us,
            });
            for local in [decoder, frames, pacing] {
                if let (Some(target), serde_json::Value::Object(fields)) =
                    (value.as_object_mut(), local)
                {
                    target.extend(fields);
                }
            }
        }
        if let Some((a, sync)) = self.sound {
            let ms = |us: i64| us as f64 / 1000.;
            let audio = json!({
                "audio_state":a.state.name(),
                "audio_endpoint":a.endpoint.map(|tag| format!("{tag:016x}")),
                "audio_rate":a.format.map(|f|f.rate), "audio_channels":a.format.map(|f|f.channels),
                "audio_mask":a.format.map(|f|f.mask), "audio_capacity":a.capacity,
                "audio_frequency":a.frequency, "audio_position":a.position,
                "audio_pause_before_us":a.pause_before_us, "audio_pause_advance_us":a.pause_advance_us,
                "audio_pause_count": a.pause_count, "audio_pause_us": a.pause_us,
                "audio_pause_position": a.pause_position, "audio_pause_wake_us": a.pause_wake_us,
                "audio_pause_latency_us": a.pause_latency_us, "audio_resume_latency_us": a.resume_latency_us,
                "audio_reported_latency_us":a.latency_us,
                "audio_first_us":a.first_us,"audio_us":a.us,
                "audio_discontinuity_us":a.discontinuity_us,
                "audio_submitted":a.submitted, "audio_padding":a.padding, "audio_peak_padding":a.peak_padding,
                "audio_pcm_queued":a.queued,"audio_peak_queued":a.peak_queued,
                "audio_underruns":a.underruns, "audio_padded_frames":a.padded_frames,
                "audio_gap_frames_generated":a.gap_frames,
                "audio_muted":self.muted, "audio_volume":self.volume, "audio_gain":a.gain,
                "audio_input_peak":a.input_peak, "audio_output_peak":a.output_peak,
                "audio_switches":a.switches,
                "av_samples":sync.samples,
                "av_delta_ms": (sync.samples>0).then_some(ms(sync.last)),
                "av_abs_p50_ms":sync.p50.map(ms),"av_abs_p95_ms":sync.p95.map(ms),
                "av_abs_max_ms":(sync.samples>0).then_some(ms(sync.max)),
                "av_drift_ms":(sync.samples>0).then_some(ms(sync.drift)),
            });
            if let (Some(target), serde_json::Value::Object(fields)) =
                (value.as_object_mut(), audio)
            {
                target.extend(fields);
                target.insert("audio_waiting_endpoint".into(), a.waiting_endpoint.into());
                target.insert("audio_outages".into(), a.outages.into());
                target.insert("audio_recoveries".into(), a.recoveries.into());
            }
        }
        if let Some(live) = self.live {
            live.write(&mut value);
        }
        if !self.live.is_some_and(|l| l.event.is_some()) {
            self.overlay_fields(&mut value);
        }
        value
    }

    fn overlay_fields(&self, v: &mut serde_json::Value) {
        let d = self.comments;
        let p = self.perf;
        let w = &self.display;
        #[cfg(feature = "client")]
        if let Some(interaction) = w.interaction {
            v["chat"] = interaction.json();
        }
        let present = w.presentation;
        let probe = present.as_ref().map(|s| &s.visibility);
        let visibility = json!({
            "visibility_probe_occluded_total": probe.map(|s| s.occluded),
            "visibility_probe_busy_total": probe.map(|s| s.busy),
            "visibility_probe_held_total": probe.map(|s| s.held),
            "visibility_probe_other_total": probe.map(|s| s.other),
            "visibility_probe_errors_total": probe.map(|s| s.errors),
            "visibility_probe_last_hresult": probe.and_then(|s| s.last_hresult),
            "visibility_probe_last_result": probe.and_then(|s| s.last_result),
            "visibility_probe_last_us": probe.and_then(|s| s.last_probe_us),
            "visibility_probe_max_us": probe.and_then(|s| s.max_probe_us),
            "visibility_occlusion_last_us": probe.and_then(|s| s.last_occlusion_us),
            "visibility_recovery_presents_total": probe.map(|s| s.recovery_presents),
            "visibility_recovery_pending": probe.map(|s| s.recovery_pending),
            "visibility_recovery_present_last_us": probe.and_then(|s| s.last_recovery_present_us),
        });
        let diagnostics = json!({
            "video_brightness_pct": w.brightness,
            "present_occluded_total": present.map(|s| s.occluded),
            "present_still_drawing_total": present.map(|s| s.busy),
            "visibility_probes_total": present.map(|s| s.probes),
            "visibility_recoveries_total": present.map(|s| s.recoveries),
            "visibility_deferred_total": present.map(|s| s.deferred),
            "occlusion_injections_total": present.map(|s| s.injections),
            "draw_max_us": present.and_then(|s| s.draw_max_us),
            "present_max_us": present.and_then(|s| s.present_max_us),
            "danmaku_queue_overflow":d.counts.overflow,
            "danmaku_no_track":d.counts.no_track,
            "danmaku_too_wide":d.counts.too_wide,
            "danmaku_invalid":d.counts.invalid,
            "danmaku_culled_glyphs":d.culled_glyphs,
            "danmaku_wide_scroll_drawn":d.wide_scroll_drawn,
            "chat_evicted":d.counts.chat_evicted,
        });
        let layers = json!({
            "danmaku_layer_lines":d.layers.lines, "danmaku_layer_fallback":d.layers.fallback,
            "danmaku_layer_hits":d.layers.hits, "danmaku_layer_misses":d.layers.misses,
            "danmaku_layer_bytes":d.layers.bytes, "danmaku_layer_peak_bytes":d.layers.peak,
            "danmaku_mask_bytes":d.layers.mask_bytes, "danmaku_layer_errors":d.layers.errors,
        });
        let prefs = d.applied;
        let effects = json!({
            "danmaku_effect":prefs.effect.key(),"danmaku_effect_menu":w.effect_open,
            "danmaku_top_dip":prefs.top,"danmaku_area_pct":prefs.area,"danmaku_scale_pct":prefs.scale,
            "danmaku_duration_s":prefs.duration,"danmaku_opacity_pct":prefs.opacity,
            "danmaku_bold":prefs.bold,"danmaku_colored":prefs.colored,
            "danmaku_edge_glyphs":d.edge_glyphs,
            "danmaku_outline_frames":d.effect_frames[simple_live_danmaku::Effect::Outline as usize],
            "danmaku_shadow_frames":d.effect_frames[simple_live_danmaku::Effect::Shadow as usize],
            "danmaku_projection_frames":d.effect_frames[simple_live_danmaku::Effect::Projection as usize],
            "danmaku_borderless_frames":d.effect_frames[simple_live_danmaku::Effect::None as usize],
        });
        let ms = |us: u64| (d.frames > 0).then_some(us as f64 / 1000.);
        let overlay = json!({
            "danmaku_target":d.target, "danmaku_seed":d.seed, "danmaku_enabled":w.enabled,
            "danmaku_generation":d.generation,"danmaku_wrong_generation":d.wrong_generation,
            "danmaku_frames":d.frames, "danmaku_target_frames":d.target_frames,
            "danmaku_peak_visible":d.peak_visible,"danmaku_drawn":d.drawn,"danmaku_dropped":d.counts.limited(),
            "keyword_count":d.keywords, "danmaku_blocked":d.counts.blocked,"danmaku_expired":d.counts.expired,"danmaku_stale":d.counts.stale,
            "danmaku_queued":d.queued,"danmaku_active":d.active,"danmaku_paint_errors":d.paint_errors,
            "danmaku_cache_entries":d.cache_entries,"danmaku_cache_peak_entries":d.cache_peak_entries,
            "danmaku_cache_bytes":d.cache_bytes,"danmaku_cache_peak_bytes":d.cache_peak_bytes,
            "danmaku_cache_hits":d.cache_hits,"danmaku_cache_misses":d.cache_misses,
            "danmaku_missing_glyphs":d.missing_glyphs,
            "danmaku_layout_max_ms":ms(d.layout_max_us),"danmaku_paint_max_ms":ms(d.paint_max_us),
            "danmaku_peak_frame":d.peak_frame,"danmaku_peak_layout_ms":ms(d.peak_layout_us),
            "danmaku_peak_paint_ms":ms(d.max_us.saturating_sub(d.peak_layout_us)),
            "danmaku_peak_cache_misses":d.peak_misses,"danmaku_peak_drawn":d.peak_drawn,
            "danmaku_p50_ms":ms(d.p50_us),"danmaku_p95_ms":ms(d.p95_us),"danmaku_max_ms":ms(d.max_us),
        });
        let window = json!({
            "compose_frames":p.frames,"compose_p50_ms":p.p50,"compose_p95_ms":p.p95,
            "compose_p99_ms":p.p99,"compose_steady_p99_ms":p.steady_p99,
            "compose_max_ms":p.max,"compose_over_budget":p.over_budget,
            "compose_video_max_ms":p.video_max_ms,"compose_ui_max_ms":p.ui_max_ms,
            "compose_video_spikes":p.video_spikes,"compose_ui_spikes":p.ui_spikes,
            "video_only_frames":p.video_only_frames,"video_only_p95_ms":p.video_only_p95_ms,
            "video_only_p99_ms":p.video_only_p99_ms,
            "video_only_max_ms":p.video_only_max_ms,"video_only_over_budget":p.video_only_over_budget,
            "dxgi_last_present_count":w.dxgi.0,"dxgi_frame_present_count":w.dxgi.1,
            "compose_steady_frames":p.steady_frames,"compose_steady_p95_ms":p.steady_p95,
            "window_mode":w.mode,"paused":w.paused,"menu_open":w.menu,
            "chat_font_size":w.chat_numbers.0, "chat_cleanup_limit":w.chat_numbers.1, "chat_number_focus":w.chat_numbers.2,
            "keyword_editing":w.keyword_editing,"player_volume":self.volume,"player_muted":self.muted,
            "ui_layout_dip":w.ui_layout.map(|l| [l.width,l.height,l.video_w,l.video_h,l.side]),
            "can_capture":w.can_capture,
            "layout_dip":w.layout.map(|l| [l.width,l.height,l.video_w,l.video_h,l.side]),
            "titlebar_dip": w.layout.map(|l|l.top),
            "lateness_events": w.late.json(), "lateness_overflow":w.late.overflow,
            "window_scale":w.layout.map(|l|l.scale),
            "screenshot_video_reads":self.screenshot_reads[0],
            "screenshot_overlay_reads":self.screenshot_reads[1],
        });
        let a = p.attribution;
        let peak = a.peak_comments;
        let compose_ms = |span: Duration| (a.peak_frame > 0).then_some(span.as_secs_f64() * 1000.);
        let direct_ms =
            |span: Duration| (a.direct_peak_frame > 0).then_some(span.as_secs_f64() * 1000.);
        let composed = a.peak_video.state_parts_ms();
        let direct = a.direct_peak.state_parts_ms();
        let first = w.activity.first_submit;
        let stages = json!({
            "compose_peak_video_ms":compose_ms(a.peak_video.total),
            "compose_peak_video_prepare_ms":compose_ms(a.peak_video.prepare),
            "compose_peak_video_api_ms":compose_ms(a.peak_video.api),
            "compose_peak_video_state_ms":compose_ms(a.peak_video.state()),
            "compose_peak_video_local_state_ms":composed.map(|v| v[0]),
            "compose_peak_video_session_state_ms":composed.map(|v| v[1]),
            "compose_peak_video_other_ms":compose_ms(a.peak_video.other()),
            "compose_peak_video_path":a.peak_video.path,
            "video_only_peak_frame":a.direct_peak_frame,
            "video_only_peak_total_ms":direct_ms(a.direct_peak.total),
            "video_only_peak_prepare_ms":direct_ms(a.direct_peak.prepare),
            "video_only_peak_api_ms":direct_ms(a.direct_peak.api),
            "video_only_peak_state_ms":direct_ms(a.direct_peak.state()),
            "video_only_peak_local_state_ms":direct.map(|v| v[0]),
            "video_only_peak_session_state_ms":direct.map(|v| v[1]),
            "video_only_peak_other_ms":direct_ms(a.direct_peak.other()),
            "video_only_peak_path":a.direct_peak.path,
            "first_setup_ms":first.map(|p| p.setup.as_secs_f64()*1000.),
            "first_assist_ms":first.map(|p| p.assist.as_secs_f64()*1000.),
            "first_events_ms":first.map(|p| p.events().as_secs_f64()*1000.),
            "first_power_ms":first.map(|p| p.power_ns as f64 / 1e6),
            "first_output_ms":first.map(|p| p.output_ns as f64 / 1e6),
            "video_wake_gate_checks": w.activity.wake_gate_checks,
            "video_wake_gate_submitted": w.activity.wake_gate_submitted,
            "video_backlog_checks": w.activity.backlog_checks,
            "video_backlog_submitted": w.activity.backlog_submitted,
        });
        let activity = json!({
            "display_request_max_ms": w.power.max_call.as_secs_f64()*1000.,
            "local_present_max_ms":w.activity.local_max.duration().as_secs_f64()*1000.,
            "present_state_max_ms":w.activity.state_max.duration().as_secs_f64()*1000.,
            "display_request_release_pending":w.power.release_pending,
            "display_request_active":w.power.active, "display_request_acquires":w.power.acquired,
            "display_request_releases":w.power.released, "display_request_errors":w.power.errors,
            "hovered_renders":w.activity.hovered_renders,"video_only_submitted":w.activity.direct_submitted,
            "video_idle_overlay_submitted":w.activity.idle_overlay_submitted,
            "video_timer_wakes":w.activity.timer_wakes,"video_timer_deferred":w.activity.timer_deferred,
            "video_timer_gate_retries":w.activity.timer_gate_retries,
            "video_timer_gate_submitted":w.activity.timer_gate_submitted,
            "video_timer_submitted":w.activity.timer_submitted,
            "video_timer_recovery":w.activity.timer_recovery,
            "video_timer_unavailable":w.activity.timer_unavailable,
            "video_timer_wake_max_us":w.activity.timer_wake_max.duration().as_micros(),
            "video_timer_dispatch_max_us":w.activity.timer_dispatch_max.duration().as_micros(),
            "paid_snapshot":w.activity.paid_snapshot,
            "pointer_exits":w.activity.exits,"pointer_moves":w.activity.moves, "pointer_redraw_requests":w.activity.redraws,
            "mute_changes":w.activity.mute_changes,"mute_last_source":w.activity.mute_source,
            "compose_video_due":a.video,"compose_overlay_due":a.overlay,"compose_other":a.other,
            "compose_pointer":a.pointer,"compose_action":a.action,
            "compose_peak_frame":a.peak_frame,
            "compose_peak_cause":(a.peak_frame > 0).then_some(a.peak_cause.label()),
            "compose_peak_ui_ms":compose_ms(a.peak_ui),
            "compose_peak_danmaku_ms":peak.map(|t|t.us as f64/1000.),
            "compose_peak_layout_ms":peak.map(|t|t.layout_us as f64/1000.),
            "compose_peak_cache_misses":peak.map(|t|t.misses),
            "compose_peak_drawn":peak.map(|t|t.drawn),
        });
        for group in [
            diagnostics,
            visibility,
            overlay,
            effects,
            layers,
            window,
            stages,
            activity,
        ] {
            if let (Some(out), serde_json::Value::Object(fields)) = (v.as_object_mut(), group) {
                out.extend(fields);
            }
        }
    }
}

// UI 仅尝试入队。文件 I/O 与等待写线程退出均在窗口回调外完成。
pub fn start(path: &Path) -> Result<(SyncSender<Sample>, JoinHandle<Result<()>>)> {
    let mut out = crate::output(path)?;
    let (tx, rx) = mpsc::sync_channel::<Sample>(32);
    let writer = thread::Builder::new()
        .name("metrics".into())
        .spawn(move || {
            let run = format!("demo-{}", std::process::id());
            let mut previous = 0;
            let mut last = Counts::default();
            for sample in rx {
                writeln!(out, "{}", sample.json(&run, previous, last))?;
                out.flush()?;
                if sample.live.is_some_and(|live| live.event.is_some()) {
                    continue;
                }
                previous = sample.submits;
                last = sample.local.unwrap_or_default();
                if sample.reason.is_some() {
                    break;
                }
            }
            Ok(())
        })?;
    Ok((tx, writer))
}

#[cfg(test)]
mod tests;
