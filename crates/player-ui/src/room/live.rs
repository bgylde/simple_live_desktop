//! GPUI 只推进轻量的状态机和呈现。每次尝试独占输入、解码器、音频输出和帧通道。
//! 旧代接收端先失效，后台线程与 GPU 归还资源后才能打开最新代。
use super::{
    Backend, Playback, Room, WindowDevice, Workers,
    local::Counts,
    sound::{Input, Sound},
    worker::Totals,
};
use crate::{
    cli::{LiveOptions, Options},
    decoder::{Video, can_fallback},
};
use anyhow::{Result, anyhow, bail, ensure};
use gpui::{Context, Window};
use player_core::{Command, DecoderMode, ErrorKind, Session, Signal, Source, Stage, State};
use player_ffmpeg::{
    HardwareFrame, MediaError,
    live::{self, Metrics, QueueStats},
};
use player_net::LiveStream;
use serde_json::{Value, json};
use std::{
    hash::{BuildHasher, RandomState},
    sync::{
        Arc,
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

/// 只有成功恢复直播时才交接同房互动；失败、暂停和网络重连都不继承上一代。
pub(super) fn toggle_pause(session: &mut Session) -> Result<Option<u64>> {
    if session.state() == State::Paused {
        let previous = session.generation();
        session.send(Command::Resume)?;
        Ok(Some(previous))
    } else {
        session.send(Command::Pause)?;
        Ok(None)
    }
}

struct Attempt {
    generation: u64,
    totals: Arc<Totals>,
    metrics: Metrics,
    result: Receiver<Result<(), MediaError>>,
    opened: Instant,
    last_video: Instant,
}

// 只保留渲染时可能还在消费的租约。解码通道和声音已释放。
struct Retiring {
    cpu_ms: Option<u128>,
    gpu_ms: Option<u128>,
    generation: u64,
    at: Instant,
    totals: Arc<Totals>,
    hardware: u64,
    software: u64,
    metrics: Metrics,
    _displayed: Option<HardwareFrame>,
    _pending: Option<Video>,
}

/// 只记录本次打开流时的菜单序号，不记录站点、房间、签名地址或请求头。
#[cfg(feature = "client")]
#[derive(Clone, Copy)]
struct StationTrack {
    generation: u64,
    quality: usize,
    route: usize,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Report {
    #[cfg(feature = "client")]
    track: Option<StationTrack>,
    pub event: Option<&'static str>,
    switches: u32,
    reconnects: u32,
    primary: bool,
    received: u64,
    packet: QueueStats,
    error: Option<MediaError>,
    retry_ms: Option<u128>,
    first_frame_ms: Option<u128>,
    retire_ms: Option<u128>,
    cpu_ms: Option<u128>,
    gpu_ms: Option<u128>,
    paused: bool,
    retired: u64,
    fallback: Option<MediaError>,
    hardware_leases: usize,
}

impl Report {
    pub fn write(self, v: &mut Value) {
        if let Some(event) = self.event {
            let first = event == "first_presented";
            *v = json!({
                "schema":1,"kind":"live_event","event":event,"run_id":v["run_id"],
                "elapsed_ms":v["elapsed_ms"],"generation":v["generation"],
                "first_frame_ms":first.then_some(self.first_frame_ms).flatten(),
                "retire_ms":(event=="retired").then_some(self.retire_ms).flatten(),
                "workers_joined_ms":(event=="retired").then_some(self.cpu_ms).flatten(),
                "gpu_retired_ms":(event=="retired").then_some(self.gpu_ms).flatten(),
                "retry_ms":(event=="fault").then_some(self.retry_ms).flatten(),
                "error_kind":self.error.filter(|_|event=="fault").map(|e|e.kind),
                "native_code":self.error.filter(|_|event=="fault").and_then(|e|e.native_code),
                "redirect_reason":self.error.filter(|_|event=="fault").and_then(|e|e.redirect_reason()),
                "stage":self.error.filter(|_|event=="fault").map(|e|e.stage),
                "hardware_leases":self.hardware_leases,
                "first_presented_pts_us":first.then_some(&v["first_presented_pts_us"]),
                "audio_first_us":first.then_some(&v["audio_first_us"]),
                "audio_submitted":first.then_some(&v["audio_submitted"]),
                "audio_state":first.then_some(&v["audio_state"]),
            });
        } else if let Some(e) = self.error
            && v["end_reason"]
                .as_str()
                .is_none_or(|reason| reason.ends_with("_error"))
        {
            v["error_kind"] = e.kind.into();
            v["native_code"] = e.native_code.into();
            v["redirect_reason"] = e.redirect_reason().into();
        }
        if self.paused && self.event.is_none() && !v["audio_state"].is_null() {
            v["audio_state"] = "paused".into();
        }
        if let Some(e) = self.fallback {
            v["fallback_reason"] = e.kind.into();
            v["fallback_native_code"] = e.native_code.into();
            v["fallback_count"] = 1.into();
        }
        v["live_container"] = self.packet.container.into();
        v["live_diagnostic"] = json!(self.packet.diagnostic);
        v["switches"] = self.switches.into();
        v["reconnects"] = self.reconnects.into();
        // source_slot 仅表示演示程序的主副源。桌面端一条线路也可能多次重开。
        v["source_slot"] = u8::from(!self.primary).into();
        #[cfg(feature = "client")]
        if let Some(track) = self.track
            && v["generation"].as_u64() == Some(track.generation)
        {
            v["station_quality_index"] = track.quality.into();
            v["station_route_index"] = track.route.into();
        }
        v["retired_generations"] = self.retired.into();
        v["packet_peak_bytes"] = self.packet.peak_bytes.into();
        v["packet_peak_span_us"] = self.packet.peak_span_us.into();
        v["packet_peak_count"] = self.packet.peak_packets.into();
        v["packet_bytes"] = self.packet.bytes.into();
        v["queue_ms"] = (self.packet.span_us as f64 / 1000.).into();
        v["received_bytes"] = self.received.into();
    }

    fn observe(&mut self, q: QueueStats) {
        self.packet = QueueStats {
            peak_bytes: self.packet.peak_bytes.max(q.peak_bytes),
            peak_packets: self.packet.peak_packets.max(q.peak_packets),
            peak_span_us: self.packet.peak_span_us.max(q.peak_span_us),
            ..q
        };
        self.received += q.received_bytes;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Primary,
    Refresh,
    Alternate,
    Second,
}

pub(super) struct Live {
    plan: Box<LiveOptions>,
    // 站点用户下次手动换源时才消费的选择。运行中策略只读 completed.requested。
    pending_decoder: Option<DecoderMode>,
    route: Route,
    refreshed: bool,
    alternates_used: usize,
    workers: Workers,
    current: Option<Attempt>,
    retiring: Option<Retiring>,
    completed: Counts,
    pub last_audio: Option<(player_audio::Snapshot, super::sound::SyncStats)>,
    output: Arc<player_audio::OutputPreference>,
    report: Report,
    next_switch: Option<Instant>,
    no_audio: bool,
    rebuild: bool,
    manual_retry: bool,
    retry_open: bool,
}

impl Live {
    #[cfg(feature = "client")]
    pub(super) fn set_alternate(&mut self, next: Option<LiveStream>) {
        self.plan.alternate = next;
    }

    pub(super) fn can_switch(&self) -> bool {
        self.plan.switch.is_some()
    }

    pub(super) fn requested(&self) -> DecoderMode {
        // 面板与关房偏好使用选择值。实际解码与统计沿用当前播放代。
        self.pending_decoder.unwrap_or(self.completed.requested)
    }

    pub(super) fn decoder_pending(&self) -> bool {
        self.pending_decoder.is_some()
    }

    fn select_decoder(&mut self, mode: DecoderMode) {
        self.pending_decoder = (mode != self.completed.requested).then_some(mode);
    }

    fn begin_switch(
        &self,
        session: &mut Session,
        station_source: bool,
    ) -> Result<Option<DecoderMode>> {
        // 只接受站点手动刷新、切清晰度或线路。自动续签走 refresh_live，
        // 断流、音频重开和恢复播放均不消费偏好，现有硬解回退也继续有效。
        let change = self.pending_decoder.filter(|_| station_source);
        if let Some(mode) = change {
            session.send(Command::Stop)?;
            session.send(Command::Open(Source::Live, mode))?;
        } else if session.state() == State::Failed {
            session.send(Command::Open(Source::Live, self.completed.requested))?;
        } else {
            session.send(Command::Switch(Source::Live))?;
        }
        Ok(change)
    }

    fn finish_switch(&mut self, change: Option<DecoderMode>) {
        // retire_live 会折入旧代最后的 Counts，只能在其后提交新策略。
        if let Some(mode) = change {
            self.completed.requested = mode;
            self.pending_decoder = None;
            self.report.fallback = None;
        }
    }

    pub(super) fn error_code(&self) -> Option<String> {
        self.report.error.map(|e| match e.native_code {
            Some(code) => format!("{} ({code})", e.redirect_reason().unwrap_or(e.kind)),
            None => e.kind.to_owned(),
        })
    }

    pub(super) fn reconnects(&self) -> u32 {
        self.report.reconnects
    }

    pub fn new(
        plan: Box<LiveOptions>,
        opts: &Options,
        workers: Workers,
        session: &mut Session,
    ) -> Result<Self> {
        session.enable_jitter(RandomState::new().hash_one(0u8));
        session.send(Command::Open(Source::Live, opts.decoder))?;
        Ok(Self {
            pending_decoder: None,
            next_switch: plan
                .automatic
                .map(|(ms, _)| Instant::now() + Duration::from_millis(ms.into())),
            plan,
            workers,
            route: Route::Primary,
            refreshed: false,
            alternates_used: 0,
            current: None,
            retiring: None,
            last_audio: None,
            output: Arc::default(),
            completed: Counts {
                requested: opts.decoder,
                simulation: opts.simulation,
                ..Default::default()
            },
            report: Report {
                primary: true,
                ..Default::default()
            },
            no_audio: opts.no_audio,
            rebuild: false,
            manual_retry: opts.seconds.is_none() && opts.metrics.is_none(),
            retry_open: false,
        })
    }

    #[cfg(feature = "client")]
    pub(super) fn current_source(&self, generation: u64) -> Option<&LiveStream> {
        self.current
            .as_ref()
            .filter(|a| a.generation == generation)
            .map(|_| self.source())
    }

    pub(super) fn tracks(&self, generation: u64) -> Option<live::TrackInfo> {
        self.current
            .as_ref()
            .filter(|a| a.generation == generation)?
            .metrics
            .tracks()
    }

    pub(super) fn is_hls(&self) -> bool {
        self.source().is_hls()
    }

    fn source(&self) -> &LiveStream {
        match self.route {
            Route::Primary => &self.plan.primary,
            Route::Refresh => self.plan.refresh.as_ref().unwrap(),
            Route::Alternate => self.plan.alternate.as_ref().unwrap(),
            Route::Second => self.plan.switch.as_ref().unwrap(),
        }
    }

    pub fn snapshot(&self) -> Report {
        let mut r = self.report;
        if let Some(a) = &self.current {
            r.observe(a.metrics.snapshot());
            r.hardware_leases = a.totals.hardware_leases();
        } else if let Some(a) = &self.retiring {
            r.observe(a.metrics.snapshot());
            r.hardware_leases = a.totals.hardware_leases();
        } else {
            r.hardware_leases = 0;
        }
        r
    }

    pub fn counts(&self, now: Option<Counts>) -> Counts {
        let old = self.completed;
        let Some(mut c) = now else {
            return old;
        };
        c.hardware += old.hardware;
        c.software += old.software;
        c.decoded = c.hardware + c.software;
        c.late += old.late;
        c.future_holds += old.future_holds;
        c.hidden += old.hidden;
        c.occluded += old.occluded;
        c.presented += old.presented;
        c.peak_leases = c.peak_leases.max(old.peak_leases);
        c.discarded += old.discarded;
        c.uploads = c.uploads.max(old.uploads);
        if c.gpu.video_processes == 0 {
            c.gpu = old.gpu;
        }
        c
    }

    pub fn message(&self, state: State) -> Option<&'static str> {
        match state {
            State::Failed => Some(match self.report.error.map(|e| e.kind) {
                Some("forbidden" | "expired") => "直播授权不可用 · 按 N 重试或换源",
                Some("tls") => "安全连接验证失败 · 按 N 重试或换源",
                Some("unsupported_codec") => "不支持当前音视频格式 · 请切换清晰度或线路",
                Some("unsupported") => "当前设备不支持硬解 · 请切换解码器",
                _ => "直播连接失败 · 按 N 重试或换源",
            }),
            State::Reconnecting => Some("连接中断 · 正在重连"),
            State::Opening => Some("正在连接直播"),
            State::Buffering => Some("直播缓冲中"),
            State::Paused => Some("直播已暂停 · 按空格重新连接"),
            _ => None,
        }
    }
}

pub(super) fn network_error(kind: &'static str) -> MediaError {
    MediaError {
        stage: "network",
        kind,
        native_code: None,
        description: "直播输入中断",
    }
}

fn classify(e: MediaError) -> Signal {
    let stage = match e.stage {
        "hardware" | "decode" => Stage::Decode,
        "open" | "probe" => Stage::Open,
        _ => Stage::Read,
    };
    let kind = match e.kind {
        "timeout" => ErrorKind::IoTimeout,
        "network" | "queue_stalled" => ErrorKind::Network,
        "eof" => ErrorKind::UnexpectedEof,
        "forbidden" | "expired" => ErrorKind::Forbidden,
        "not_found" => ErrorKind::NotFound,
        "tls" => ErrorKind::Tls,
        "device_lost" => ErrorKind::DeviceLost,
        "unsupported_codec" | "unsupported" => ErrorKind::UnsupportedCodec,
        _ if stage == Stage::Decode => ErrorKind::Decode,
        _ => ErrorKind::InvalidInput,
    };
    Signal::Fault {
        stage,
        kind,
        native_code: e.native_code,
    }
}

impl Room {
    // 站点同原版，选择后等手动换源。独立直播测试没有站点刷新入口，仍允许立即切换。
    pub(super) fn set_decoder(
        &mut self,
        mode: DecoderMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let station = self.station_labels().is_some();
        let live = self
            .live
            .as_mut()
            .ok_or_else(|| anyhow!("请在本地文件启动时选择解码模式"))?;
        if station {
            live.select_decoder(mode);
            cx.notify();
            return Ok(());
        }
        if live.requested() == mode && live.report.fallback.is_none() {
            return Ok(());
        }
        // 直播暂停期间没有连接。保留新选择，Resume 时才创建解码器。
        if !self.paused() {
            self.session.send(Command::Stop)?;
            self.session.send(Command::Open(Source::Live, mode))?;
            self.retire_live()?;
        }
        let l = self.live.as_mut().unwrap();
        l.completed.requested = mode;
        l.report.fallback = None;
        l.report.error = None;
        l.report.retry_ms = None;
        l.retry_open = false;
        self.live_event(self.session.generation(), "decoder_change");
        self.events();
        cx.notify();
        Ok(())
    }

    pub(super) fn room_presented(&self) -> u64 {
        let current = self.local.as_ref().map_or(0, Playback::presented);
        self.live
            .as_ref()
            .map_or(current, |l| l.completed.presented + current)
    }

    fn live_event(&self, generation: u64, name: &'static str) {
        let live = self.live.as_ref().unwrap();
        let mut report = live.snapshot();
        report.event = Some(name);
        self.record(None, Some(report), generation);
        #[cfg(feature = "client")]
        let serial = self.station.as_ref().map_or(0, |s| s.serial);
        #[cfg(not(feature = "client"))]
        let serial = 0;
        println!(
            "live_event={name} generation={generation} elapsed_ms={} reconnects={} switches={} session={serial} presented={}",
            self.first.elapsed().as_millis(),
            report.reconnects,
            report.switches,
            self.room_presented()
        );
    }

    fn open_live(&mut self) -> Result<()> {
        let l = self.live.as_mut().unwrap();
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| anyhow!("没有渲染器"))?;
        if l.rebuild {
            renderer.recover()?;
            self.adapter = Some(renderer.adapter().to_owned());
            l.rebuild = false;
        }
        let generation = self.session.generation();
        let requested = l.completed.requested;
        let (mode, simulation) = if l.report.fallback.is_some() {
            (DecoderMode::Software, None)
        } else {
            (requested, l.completed.simulation)
        };
        let factory = WindowDevice {
            renderer,
            simulation,
        };
        let backend = Backend::select(mode, &factory);
        let opened = Instant::now();
        let stop = Arc::<std::sync::atomic::AtomicBool>::default();
        let (input, video, audio, metrics) = live::channel(l.source().clone(), stop.clone());
        let mut playback = Playback::live(
            video,
            stop,
            requested,
            simulation,
            backend,
            l.workers.clone(),
        )?;
        if !l.no_audio {
            playback.sound = Some(Sound::start_with_output(
                Input::Live(audio),
                &l.workers,
                self.session.volume(),
                self.session.muted(),
                l.output.clone(),
            )?);
        } else {
            drop(audio);
        }
        let result = l.workers.demux(input)?;
        let totals = playback.totals.clone();
        self.local = Some(playback);
        l.current = Some(Attempt {
            generation,
            totals,
            metrics,
            result,
            opened,
            last_video: opened,
        });
        if std::mem::take(&mut l.retry_open) {
            l.report.reconnects += 1;
        }
        l.report.error = None;
        l.report.retry_ms = None;
        #[cfg(feature = "client")]
        {
            l.report.track = self.station.as_ref().map(|p| StationTrack {
                generation,
                quality: p.quality,
                route: p.route,
            });
        }
        l.report.first_frame_ms = None;
        l.report.retire_ms = None;
        self.last_tick = None;
        self.last_layout = None;
        self.events();
        self.live_event(generation, "open");
        Ok(())
    }

    fn retire_live(&mut self) -> Result<()> {
        let l = self.live.as_mut().unwrap();
        let Some(a) = l.current.take() else {
            return Ok(());
        };
        self.comments.clear_visible();
        let old = self
            .local
            .take()
            .ok_or_else(|| anyhow!("直播代号缺少播放通道"))?;
        l.last_audio = old.sound.as_ref().map(Sound::snapshot);
        let snapshot = old.snapshot();
        l.completed = l.counts(Some(snapshot));
        let (totals, displayed, pending) = old.retire();
        l.retiring = Some(Retiring {
            cpu_ms: None,
            gpu_ms: None,
            generation: a.generation,
            at: Instant::now(),
            metrics: a.metrics,
            hardware: snapshot.hardware,
            software: snapshot.software,
            totals,
            _displayed: displayed,
            _pending: pending,
        });
        l.workers.retire()
    }

    fn finish_retirement(&mut self) -> Result<bool> {
        let l = self.live.as_mut().unwrap();
        let Some(retiring) = &mut l.retiring else {
            return Ok(true);
        };
        // GPU 提交与工作线程退出并行推进。任何一端未完成均不得重开。
        if retiring.cpu_ms.is_none() && l.workers.cleaned()? {
            retiring.cpu_ms = Some(retiring.at.elapsed().as_millis());
        }
        if !l.rebuild
            && retiring.gpu_ms.is_none()
            && self.renderer.as_mut().unwrap().retire_video()?
        {
            retiring.gpu_ms = Some(retiring.at.elapsed().as_millis());
        }
        if retiring.cpu_ms.is_none() || (!l.rebuild && retiring.gpu_ms.is_none()) {
            ensure!(
                retiring.at.elapsed() < Duration::from_secs(2),
                "直播回收超时 generation={} workers_ms={:?} gpu_ms={:?}",
                retiring.generation,
                retiring.cpu_ms,
                retiring.gpu_ms
            );
            return Ok(false);
        }
        let retiring = l.retiring.take().unwrap();
        let id = retiring.generation;
        // 阻塞在帧发送端的最后一帧也属于旧代。以 join 后的计数核对去向。
        let c = &mut l.completed;
        c.hardware += retiring
            .totals
            .hardware
            .load(Relaxed)
            .saturating_sub(retiring.hardware);
        c.software += retiring
            .totals
            .software
            .load(Relaxed)
            .saturating_sub(retiring.software);
        c.decoded = c.hardware + c.software;
        c.discarded = c.decoded.saturating_sub(c.consumed());
        // 可能在暂停或切换后才收到该代首个回调。以线程已回收后的峰值为准。
        c.peak_leases = c.peak_leases.max(retiring.totals.peak_leases.load(Relaxed));
        l.report.observe(retiring.metrics.snapshot());
        l.report.retired += 1;
        l.report.cpu_ms = retiring.cpu_ms;
        l.report.gpu_ms = retiring.gpu_ms;
        l.report.retire_ms = Some(retiring.at.elapsed().as_millis());
        let totals = retiring.totals.clone();
        drop(retiring);
        ensure!(totals.hardware_leases() == 0, "前一代硬解帧仍在使用");
        self.live_event(id, "retired");
        Ok(true)
    }

    fn live_fault(
        &mut self,
        e: MediaError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let id = self.session.generation();
        if !self.session.report(id, classify(e))? {
            return Ok(());
        }
        let l = self.live.as_mut().unwrap();
        l.report.error = Some(e);
        l.report.retry_ms = self.session.retry_delay().map(|d| d.as_millis());
        self.live_event(id, "fault");
        self.retire_live()?;
        self.events();
        cx.notify();
        if self.session.state() == State::Reconnecting {
            self.live.as_mut().unwrap().retry_open = true;
            return Ok(());
        }
        let l = self.live.as_mut().unwrap();
        let refresh = matches!(e.kind, "expired" | "forbidden");
        // 站点模式先耗尽当前档位已有的备选线路。被拒的 Location 绝不跟随，
        // 只允许原站适配器重新解析一次。与过期刷新共用标记与全局重开预算。
        #[cfg(feature = "client")]
        let refresh = refresh
            || self.station.as_ref().is_some_and(|p| {
                refresh_after_redirect(
                    &p.station.room.site,
                    e,
                    p.station.sources.len(),
                    l.alternates_used,
                )
            });
        let refresh = refresh && !l.refreshed && self.session.can_reopen_live();
        if refresh {
            l.refreshed = true;
            self.live_event(id, "refresh");
        }
        #[cfg(feature = "client")]
        if refresh && self.station.is_some() {
            self.fetch_tracks(false, true, cx);
            return Ok(());
        }
        let l = self.live.as_mut().unwrap();
        let available = usize::from(l.plan.alternate.is_some()) + 1;
        #[cfg(feature = "client")]
        let available = self
            .station
            .as_ref()
            .map_or(available, |p| p.station.sources.len());
        let event = if can_fallback(l.completed.requested, l.report.fallback.is_some(), &e) {
            l.report.fallback = Some(e);
            l.rebuild = e.kind == "device_lost";
            Some("fallback")
        } else if refresh && l.route == Route::Primary && l.plan.refresh.is_some() {
            l.route = Route::Refresh;
            Some("refreshed")
        } else if l.route != Route::Second
            && self.session.can_reopen_live()
            && l.alternates_used < available.saturating_sub(1)
            && matches!(
                e.kind,
                "not_found"
                    | "unsupported_codec"
                    | "forbidden"
                    | "expired"
                    | "timeout"
                    | "network"
                    | "eof"
                    | "queue_stalled"
                    | "invalid_data"
                    | "invalid_input"
                    | "no_video"
            )
        {
            l.route = Route::Alternate;
            #[cfg(feature = "client")]
            if let Some(p) = self.station.as_mut() {
                p.route = (p.route + 1) % p.station.sources.len();
                l.plan.alternate = Some(p.station.sources[p.route].stream.clone());
                let route = p.route + 1;
                self.panel.update(cx, |panel, cx| {
                    panel.notice = format!("线路异常，改用线路 {route}");
                    cx.notify();
                });
            }
            l.alternates_used += 1;
            Some("alternate")
        } else {
            None
        };
        if let Some(event) = event
            && self.session.reopen_live().is_ok()
        {
            l.retry_open = true;
            self.live_event(self.session.generation(), event);
        } else if !l.manual_retry {
            self.reason = if matches!(e.stage, "hardware" | "decode") {
                "decode_error"
            } else {
                "input_error"
            };
            self.failure.replace(Some(e.into()));
            self.dismiss(window, cx);
        }
        Ok(())
    }

    /// 自动刷新属于原播放意图。沿用已消耗的重开次数，不计为手动换源。
    #[cfg(feature = "client")]
    pub(super) fn refresh_live(&mut self, next: LiveStream) -> Result<()> {
        let l = self
            .live
            .as_mut()
            .ok_or_else(|| anyhow!("当前未播放直播"))?;
        ensure!(l.refreshed && l.current.is_none(), "刷新请求已失效");
        self.session.reopen_live()?;
        l.plan.primary = next;
        // 重新获取的线路集合可能已变。旧列表的备线计数不应跳过新列表的前几项。
        // 保留 refreshed 及会话的六次重开预算，即使原站重复下发同样的地址也不会循环刷新。
        l.alternates_used = 0;
        l.route = Route::Primary;
        l.report.primary = true;
        l.retry_open = true;
        l.report.error = None;
        l.report.retry_ms = None;
        self.live_event(self.session.generation(), "refreshed");
        self.events();
        Ok(())
    }

    pub(super) fn switch_output(&mut self, next: bool) -> Result<()> {
        let Some(sound) = self.sound() else {
            return Ok(());
        };
        // 输出选择跨代保留。先写入请求，确保新管理线程首次选择时即可消费。
        let output = sound.control.snapshot();
        sound.control.switch(next);
        println!("action=Output next={next}");
        let Some(live) = self.live.as_mut() else {
            return Ok(());
        };
        let codec = live
            .tracks(self.session.generation())
            .and_then(|info| info.audio_codec);
        // 没有可用端点时管理线程仍可接收手动请求。只有不可恢复的端点错误才需重开流。
        if !output.waiting_endpoint && request_audio_reopen(&mut self.session, output.state, codec)?
        {
            // 终态消费者已释放，压缩音频队列不能复用。沿用当前清晰度和线路，
            // 等旧代网络与 GPU 退出再新建，单独记录重开，不能冒充手动切线。
            live.retry_open = true;
            self.retire_live()?;
            self.live_event(self.session.generation(), "audio_retry");
            self.events();
        }
        Ok(())
    }

    pub(super) fn switch_live(&mut self) -> Result<()> {
        self.replace_source(None)
    }

    pub(super) fn replace_source(&mut self, source: Option<LiveStream>) -> Result<()> {
        let l = self
            .live
            .as_mut()
            .ok_or_else(|| anyhow!("当前未播放直播"))?;
        let retry = self.session.state() == State::Failed;
        if source.is_none() && l.plan.switch.is_none() && !retry {
            bail!("未配置切换目标");
        }
        let change = l.begin_switch(&mut self.session, source.is_some())?;
        if let Some(next) = source {
            l.plan.primary = next;
            l.report.primary = true;
        } else if l.plan.switch.is_some() {
            l.report.primary = !l.report.primary;
        }
        l.route = if l.report.primary {
            Route::Primary
        } else {
            Route::Second
        };
        l.refreshed = false;
        l.alternates_used = 0;
        l.retry_open = false;
        l.report.switches += 1;
        l.report.paused = false;
        l.report.error = None;
        l.report.retry_ms = None;
        self.retire_live()?;
        self.live.as_mut().unwrap().finish_switch(change);
        self.live_event(self.session.generation(), "switch");
        self.events();
        Ok(())
    }

    pub(super) fn pause_live(&mut self, _cx: &mut Context<Self>) -> Result<()> {
        #[cfg(feature = "client")]
        if self.paused() && self.station.is_some() {
            // 恢复会重置媒体时钟和队列。先将暂停期间已收到但还未显示的行纳入同房快照。
            self.sync_chat(false, _cx);
        }
        let previous = toggle_pause(&mut self.session)?;
        self.live.as_mut().unwrap().report.paused = previous.is_none();
        self.retire_live()?;
        #[cfg(feature = "client")]
        if let Some(generation) = previous {
            self.handoff_station_chat(generation, _cx);
        }
        self.live_event(
            self.session.generation(),
            if previous.is_some() {
                "resume"
            } else {
                "pause"
            },
        );
        Ok(())
    }

    pub(super) fn live_video_progress(&mut self, first: bool) {
        if let Some(l) = &mut self.live
            && let Some(a) = &mut l.current
        {
            a.last_video = Instant::now();
            if first {
                l.report.first_frame_ms = Some(a.opened.elapsed().as_millis());
                self.live_event(self.session.generation(), "first_presented");
            }
        }
    }

    fn drive_live(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if self.failure.borrow().is_some() || self.renderer.is_none() {
            return Ok(());
        }
        #[cfg(feature = "client")]
        if self.station.is_some() {
            self.poll_station(window, cx);
        }
        let l = self.live.as_mut().unwrap();
        if let Some((ms, count)) = l.plan.automatic
            && l.report.switches < count
            && let Some(due) = l.next_switch
            && Instant::now() >= due
        {
            // 按固定时间轴安排切换，避免定时器误差逐次累积，长卡顿后不追赶。
            let step = Duration::from_millis(ms.into());
            let next = due + step;
            l.next_switch = Some(if next > Instant::now() {
                next
            } else {
                Instant::now() + step
            });
            self.switch_live()?;
            cx.notify();
        }
        if !self.finish_retirement()? {
            return Ok(());
        }
        // 连接、探测和读的截止时间由输入层负责。会话只在退避状态推进重试。
        if self.session.state() == State::Reconnecting {
            self.session.tick()?;
        }
        let l = self.live.as_ref().unwrap();
        if self.session.state() == State::Opening && l.current.is_none() {
            self.open_live()?;
            cx.notify();
            return Ok(());
        }
        if let Some(a) = &l.current {
            ensure!(a.generation == self.session.generation(), "直播代号已变更");
            match a.result.try_recv() {
                Ok(Err(e)) => return self.live_fault(e, window, cx),
                Ok(Ok(())) => {} // 视频解码错误导致输入先行停止，取视频通道中的原始错误。
                Err(TryRecvError::Disconnected | TryRecvError::Empty) => {}
            }
            if self.session.state() == State::Playing
                && a.last_video.elapsed() > Duration::from_millis(250)
                && self.sound().is_some_and(|s| s.can_underflow())
                && window.is_visible()
                && !self.occluded()
            {
                self.session.report(a.generation, Signal::Underflow)?;
                self.events();
                cx.notify();
            }
        }
        Ok(())
    }

    pub(super) fn monitor_live(window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let tick = cx.update(|window, cx| {
                    this.update(cx, |room, cx| {
                        if let Err(e) = room.drive_live(window, cx) {
                            room.failure.replace(Some(e));
                            room.reason = "input_error";
                            room.dismiss(window, cx);
                        }
                    })
                });
                if !matches!(tick, Ok(Ok(()))) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
            }
        })
        .detach();
    }
    pub(super) fn handle_live_error(
        &mut self,
        err: MediaError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = self.live_fault(err, window, cx) {
            self.failure.replace(Some(e));
            self.reason = "input_error";
            self.dismiss(window, cx);
        }
    }
}

fn request_audio_reopen(
    session: &mut Session,
    state: player_audio::State,
    codec: Option<&str>,
) -> Result<bool> {
    if state != player_audio::State::Unavailable
        || codec != Some("aac")
        || !matches!(session.state(), State::Playing | State::Buffering)
    {
        return Ok(false);
    }
    session.send(Command::Switch(Source::Live))?;
    Ok(true)
}

#[cfg(test)]
#[test]
fn only_an_explicit_request_after_terminal_output_loss_reopens_an_active_aac_stream() -> Result<()>
{
    use player_audio::State as Audio;
    let mut session = Session::default();
    session.send(Command::Open(Source::Live, DecoderMode::Auto))?;
    session.send(Command::SetVolume(0.35))?;
    session.send(Command::SetMuted(true))?;
    let first = session.generation();
    let token = session.cancellation().unwrap();
    let aac = Some("aac");
    assert!(!request_audio_reopen(
        &mut session,
        Audio::Unavailable,
        aac
    )?);
    session.report(first, Signal::Tracks)?;
    session.report(first, Signal::Presented)?;
    for state in [
        Audio::Starting,
        Audio::Rebuilding,
        Audio::Playing,
        Audio::NoTrack,
        Audio::Failed,
    ] {
        assert!(!request_audio_reopen(&mut session, state, aac)?);
    }
    for codec in [None, Some("mp3")] {
        assert!(!request_audio_reopen(
            &mut session,
            Audio::Unavailable,
            codec
        )?);
    }
    assert!(!token.is_cancelled());
    assert!(request_audio_reopen(&mut session, Audio::Unavailable, aac)?);
    assert!(token.is_cancelled());
    assert!(!session.report(first, Signal::Presented)?);
    assert_eq!(session.generation(), first + 1);
    assert!(session.muted());
    assert_eq!(session.volume(), 0.35);
    assert!(!request_audio_reopen(
        &mut session,
        Audio::Unavailable,
        aac
    )?);
    let second = session.generation();
    session.report(second, Signal::Tracks)?;
    assert_eq!(session.state(), State::Buffering);
    assert!(request_audio_reopen(&mut session, Audio::Unavailable, aac)?);
    let third = session.generation();
    session.report(third, Signal::Tracks)?;
    session.report(third, Signal::Presented)?;
    session.send(Command::Pause)?;
    assert!(!request_audio_reopen(
        &mut session,
        Audio::Unavailable,
        aac
    )?);
    assert_eq!(session.state(), State::Paused);
    Ok(())
}

#[cfg(feature = "client")]
fn refresh_after_redirect(site: &str, error: MediaError, routes: usize, used: usize) -> bool {
    matches!(site, "douyin" | "bilibili")
        && routes > 0
        && used >= routes - 1
        && error.redirect_reason() == Some("redirect_domain")
}

#[cfg(test)]
#[test]
fn rejected_redirect_is_classified_without_logging_the_location() {
    let mut report = Report {
        error: Some(MediaError {
            stage: "network",
            kind: "invalid_input",
            description: "redirect_domain",
            native_code: Some(302),
        }),
        event: Some("fault"),
        ..Default::default()
    };
    let mut v = json!({});
    report.write(&mut v);
    assert_eq!(v["redirect_reason"], "redirect_domain");
    assert_eq!(v["error_kind"], "invalid_input");
    assert_eq!(v["native_code"], 302);
    report.event = None;
    let mut end = json!({"end_reason":"input_error"});
    report.write(&mut end);
    assert_eq!(end["redirect_reason"], "redirect_domain");
    report.error.as_mut().unwrap().description = "private";
    report.write(&mut end);
    assert!(end["redirect_reason"].is_null());
}

#[cfg(all(test, feature = "client"))]
mod tests {
    use super::*;

    #[test]
    fn station_decoder_waits_for_manual_switch_without_overriding_active_fallback() -> Result<()> {
        let mut session = Session::default();
        // 仅构造播放意图，不创建输入通道或打开连接。
        let plan = LiveOptions {
            primary: LiveStream::parse("http://127.0.0.1/synthetic.flv")?,
            switch: None,
            alternate: None,
            refresh: None,
            automatic: None,
        };
        let mut live = Live::new(
            Box::new(plan),
            &Options::default(),
            Workers::default(),
            &mut session,
        )?;
        let first = session.generation();
        let token = session.cancellation().unwrap();
        session.report(first, Signal::Tracks)?;
        session.report(first, Signal::Presented)?;
        session.send(Command::SetMuted(true))?;
        live.report.fallback = Some(MediaError {
            stage: "decode",
            kind: "unsupported",
            description: "fixture",
            native_code: None,
        });
        live.select_decoder(DecoderMode::Hardware);
        assert_eq!(live.requested(), DecoderMode::Hardware);
        assert_eq!(live.completed.requested, DecoderMode::Auto);
        assert!(live.decoder_pending() && live.report.fallback.is_some());
        live.select_decoder(DecoderMode::Auto);
        assert!(!live.decoder_pending() && live.report.fallback.is_some());
        live.select_decoder(DecoderMode::Hardware);
        live.select_decoder(DecoderMode::Software);
        assert_eq!(session.generation(), first);
        assert_eq!(session.state(), State::Playing);
        assert!(!token.is_cancelled());
        // 续播重新创建输入通道，但保留回退与用户选择。
        session.send(Command::Pause)?;
        session.send(Command::Resume)?;
        assert_eq!(session.decoder_mode(), DecoderMode::Auto);
        assert_eq!(live.requested(), DecoderMode::Software);
        assert!(live.report.fallback.is_some());
        let before_switch = session.generation();
        let mode = live.begin_switch(&mut session, true)?;
        assert_eq!(session.generation(), before_switch + 1);
        assert_eq!(session.decoder_mode(), DecoderMode::Software);
        assert!(session.muted());
        live.finish_switch(mode);
        assert!(!live.decoder_pending() && live.report.fallback.is_none());
        assert_eq!(live.completed.requested, DecoderMode::Software);
        assert_eq!(live.begin_switch(&mut session, true)?, None);
        Ok(())
    }

    #[test]
    fn exhausted_supported_cdn_domain_rejection_requests_fresh_tracks() {
        let mut error = MediaError {
            stage: "network",
            kind: "invalid_input",
            description: "redirect_domain",
            native_code: Some(302),
        };
        assert!(refresh_after_redirect("bilibili", error, 2, 1));
        assert!(!refresh_after_redirect("bilibili", error, 2, 0));
        assert!(!refresh_after_redirect("douyu", error, 1, 0));
        assert!(refresh_after_redirect("douyin", error, 1, 0));
        assert!(refresh_after_redirect("douyin", error, 2, 1));
        assert!(!refresh_after_redirect("douyin", error, 2, 0));
        assert!(!refresh_after_redirect("douyin", error, 0, 0));
        assert!(!refresh_after_redirect("huya", error, 1, 0));
        for reason in [
            "redirect_protocol",
            "redirect_path",
            "redirect_port",
            "redirect_limit",
            "other",
        ] {
            error.description = reason;
            assert!(!refresh_after_redirect("douyin", error, 1, 0));
            assert!(!refresh_after_redirect("bilibili", error, 1, 0));
        }
    }

    #[test]
    fn track_indices_follow_the_opened_generation_only() {
        let mut report = Report {
            track: Some(StationTrack {
                generation: 7,
                quality: 0,
                route: 2,
            }),
            event: Some("first_presented"),
            ..Default::default()
        };
        let mut open = json!({"generation": 7});
        report.write(&mut open);
        assert_eq!(open["station_quality_index"], 0);
        assert_eq!(open["station_route_index"], 2);

        report.event = Some("switch");
        let mut switching = json!({"generation": 8});
        report.write(&mut switching);
        assert!(switching.get("station_route_index").is_none());
        assert!(switching.get("station_quality_index").is_none());
    }
}
