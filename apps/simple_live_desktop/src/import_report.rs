//! 最近一次成功导入的本地统计。明细不接收原记录、快照路径或数据库错误文本。
use super::{Database, Home, Palette};
use gpui::{
    Bounds, Context, Div, FocusHandle, FontWeight, KeyDownEvent, ScrollStrategy, Subscription,
    TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, size, uniform_list,
};
use simple_live_fluent::{
    backdrop::{Backdrop, Material},
    button,
};
use std::ops::Range;

const ROW_HEIGHT: f32 = 34.;
const INITIAL: usize = 64;
const MAX_ROWS: usize = 500;

#[derive(Clone, Copy)]
struct Batch {
    id: i64,
    favorites: usize,
    history: usize,
    skipped: usize,
    issues: usize,
}

// 以可见区为中心保留约三屏。到达预留区前不重复查库，快速跳转只关心最新位置。
fn prefetch(total: usize, cached: Range<usize>, visible: &Range<usize>) -> Option<Range<usize>> {
    if visible.is_empty() {
        return None;
    }
    let count = (visible.len() * 3).clamp(INITIAL, MAX_ROWS).min(total);
    let spare = count.saturating_sub(visible.len()) / 2;
    let margin = (spare / 2).min(16);
    let start = visible.start.saturating_sub(spare).min(total - count);
    let wanted = start..start + count;
    let covered = visible.start.saturating_sub(margin) >= cached.start
        && (visible.end + margin).min(total) <= cached.end;
    (!covered && wanted != cached).then_some(wanted)
}

struct Line {
    source: &'static str,
    id: i64,
    reason: String,
}

fn describe(source: &str, id: i64, codes: &str) -> Line {
    let source = match source {
        "Favorite" => "关注  Favorite",
        "History" => "历史  History",
        _ => "未知表",
    };
    // 即使本地库遭到修改，也不回显未知的表名或原因。
    let reason = codes
        .split(',')
        .take(3)
        .map(|code| match code {
            "unknown_site" => "站点未知",
            "invalid_room" => "房间号无效",
            "invalid_watch_time" => "观看时间无效",
            _ => "其他异常",
        })
        .collect::<Vec<_>>()
        .join("、");
    Line { source, id, reason }
}

enum Status {
    Loading,
    Failed,
    Empty,
    Ready(Batch, Range<usize>, Vec<Line>),
}

type Fetch = (Batch, Range<usize>);

fn read(db: &Database, request: Option<Fetch>) -> anyhow::Result<Status> {
    let store = db.lock().map_err(|_| anyhow::anyhow!("数据库不可用"))?;
    // 滚动始终使用同一批次。仅再次打开或主动刷新才查看新的批次。
    let (batch, range) = if let Some(request) = request {
        request
    } else {
        let Some(row) = store.imports(0, 1)?.pop() else {
            return Ok(Status::Empty);
        };
        (
            Batch {
                id: row.batch_id,
                favorites: row.favorites,
                history: row.history,
                skipped: row.skipped,
                issues: row.issues,
            },
            0..row.issues.min(INITIAL),
        )
    };
    if range.is_empty() {
        return Ok(Status::Ready(batch, range, Vec::new()));
    }
    let rows = store.import_issue_reasons(batch.id, range.start, range.len())?;
    anyhow::ensure!(rows.len() == range.len());
    let lines = rows
        .into_iter()
        .map(|(s, id, c)| describe(&s, id, &c))
        .collect();
    Ok(Status::Ready(batch, range, lines))
}

struct Report {
    db: Database,
    palette: Palette,
    backdrop: Backdrop,
    material: Material,
    offline: bool,
    focus: FocusHandle,
    status: Status,
    scroll: UniformListScrollHandle,
    visible: Range<usize>,
    fetching: bool,
    refresh_pending: bool,
    traced: Option<Range<usize>>,
    _owner: Subscription,
}

impl Home {
    pub(super) fn open_import_report(&mut self, cx: &mut Context<Self>) {
        let palette = self.palette;
        let material = self.prefs.material;
        if let Some(handle) = cx.windows().iter().find_map(|w| w.downcast::<Report>())
            && handle
                .update(cx, |report, w, cx| {
                    w.activate_window();
                    report.focus.focus(w, cx);
                    report.palette = palette;
                    report.material = material;
                    report.load(None, cx);
                })
                .is_ok()
        {
            return;
        }
        let db = self.db.clone();
        let offline = self.offline;
        let owner = cx.entity();
        let bounds = Bounds::centered(None, size(px(656.), px(500.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(580.), px(330.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(simple_live_fluent::caption::window_title("UWP 导入明细").into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(move |cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let mut view = Report {
                        db,
                        palette,
                        backdrop: Backdrop::new(),
                        material,
                        offline,
                        focus,
                        status: Status::Empty,
                        scroll: Default::default(),
                        visible: 0..0,
                        fetching: false,
                        refresh_pending: false,
                        traced: None,
                        _owner: cx
                            .observe_release_in(&owner, window, |_, _, w, _| w.remove_window()),
                    };
                    view.load(None, cx);
                    view
                })
            },
        );
        cx.spawn(async move |this, cx| {
            if opening.await.is_err() {
                let _ = this.update(cx, |home, cx| {
                    home.notice = Some("无法打开导入明细".into());
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Report {
    fn load(&mut self, request: Option<Fetch>, cx: &mut Context<Self>) {
        // 始终只在后台保留一个查询。刷新优先于旧批次的预读。
        if self.fetching {
            self.refresh_pending |= request.is_none();
            return;
        }
        self.fetching = true;
        if request.is_none() {
            self.status = Status::Loading;
            self.scroll = Default::default();
            self.visible = 0..0;
            self.traced = None;
            cx.notify();
        }
        let db = self.db.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { read(&db, request).unwrap_or(Status::Failed) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.fetching = false;
                if std::mem::take(&mut view.refresh_pending) {
                    view.load(None, cx);
                    return;
                }
                // 滚动速度超过查询时，下一次绘制会直接转到最新可见区。
                view.status = result;
                cx.notify();
            });
        })
        .detach();
    }

    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "enter" | "escape" if !e.is_held => w.remove_window(),
            "f5" if !e.is_held => self.load(None, cx),
            key => {
                let Status::Ready(batch, _, _) = self.status else {
                    return;
                };
                let Some(last) = batch.issues.checked_sub(1) else {
                    return;
                };
                let top = self.visible.start;
                let height = self.scroll.0.borrow().base_handle.bounds().size.height;
                let step = ((f32::from(height) / ROW_HEIGHT) as usize).max(1);
                let index = match key {
                    "pageup" => top.saturating_sub(step),
                    "pagedown" => top.saturating_add(step).min(last),
                    "up" => top.saturating_sub(1),
                    "down" => (top + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                self.scroll
                    .scroll_to_item_strict(index, ScrollStrategy::Top);
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    fn row(&self, source: &'static str, id: String, reason: String) -> Div {
        let p = self.palette;
        div()
            .flex()
            .items_center()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(12.))
            .border_b_1()
            .border_color(p.line)
            .line_height(px(18.))
            .child(div().w(px(120.)).flex_shrink_0().child(source))
            .child(div().w(px(166.)).flex_shrink_0().child(id))
            .child(div().flex_1().min_w_0().truncate().child(reason))
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Div> {
        let Status::Ready(batch, cache, rows) = &self.status else {
            return Vec::new();
        };
        let result = range
            .clone()
            .map(|i| {
                if let Some(line) = i.checked_sub(cache.start).and_then(|n| rows.get(n)) {
                    self.row(line.source, line.id.to_string(), line.reason.clone())
                } else {
                    self.row("", String::new(), "正在读取…".into())
                        .text_color(self.palette.dim)
                }
            })
            .collect();
        // GPUI 另外请求第 0 行测量固定行高。不能把这次测量当成滚回列表开头。
        if range.is_empty() || (range == (0..1) && batch.issues > 1) {
            return result;
        }
        self.visible = range.clone();
        if !self.fetching {
            if let Some(wanted) = prefetch(batch.issues, cache.clone(), &range) {
                self.load(Some((*batch, wanted)), cx);
            } else if self.offline
                && self.traced.as_ref() != Some(&range)
                && range.start >= cache.start
                && range.end <= cache.end
            {
                println!(
                    "import_report_ready first={} end={} total={} cache_start={} cached={}",
                    range.start,
                    range.end,
                    batch.issues,
                    cache.start,
                    rows.len()
                );
                self.traced = Some(range);
            }
        }
        result
    }

    fn content(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(12.))
            .w_full();
        let batch = match &self.status {
            Status::Failed => return body.child("无法读取导入明细，请刷新重试。"),
            Status::Empty => return body.child("暂无 UWP 导入记录"),
            Status::Loading => return body.child("正在读取导入明细…"),
            Status::Ready(batch, _, _) => batch,
        };
        let body = body.child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!(
                    "批次 #{}　·　关注 {}　历史 {}　重复或已保留 {}　异常 {}",
                    batch.id, batch.favorites, batch.history, batch.skipped, batch.issues
                )),
        );
        if batch.issues == 0 {
            return body.child("本批次没有异常记录");
        }
        let list = uniform_list(
            "import-rows",
            batch.issues,
            cx.processor(|view, range: Range<usize>, _, cx| view.rows(range, cx)),
        )
        .track_scroll(&self.scroll)
        .size_full();
        body.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .rounded(px(6.))
                .overflow_hidden()
                .border_1()
                .border_color(p.line)
                .bg(p.surface)
                .child(
                    self.row("来源表", "原表行号（id）".into(), "未导入原因".into())
                        .flex_shrink_0()
                        .text_color(p.dim)
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(div().flex_1().min_h_0().w_full().child(list)),
        )
    }
}

impl Render for Report {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let state = self
            .backdrop
            .apply(w, self.material, p.dark, p.high_contrast);
        let control = |name: &'static str| {
            button(name, name, p.hover, p.selected)
                .w(px(80.))
                .bg(p.surface)
                .border_1()
                .border_color(p.line)
                .child(name)
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .bg(state.background(p.background))
            .text_color(p.text)
            .font_family(simple_live_fluent::UI_FONT)
            .text_size(px(13.))
            .flex()
            .flex_col()
            .p(px(20.))
            .gap(px(12.))
            .child(self.content(cx))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        control("刷新").on_click(cx.listener(|view, _, _, cx| view.load(None, cx))),
                    )
                    .child(control("关闭").on_click(|_, w, _| w.remove_window())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_bounded_and_follow_large_jumps_without_scanning_the_gap() {
        assert_eq!(prefetch(9, 0..9, &(0..9)), None);
        assert_eq!(prefetch(900, 0..64, &(15..31)), None);
        let around = prefetch(900, 0..64, &(46..62)).unwrap();
        assert_eq!(around.len(), 64);
        assert_eq!(prefetch(900, around.clone(), &(46..62)), None);
        let end = prefetch(900, around, &(880..900)).unwrap();
        assert_eq!(end, 836..900);
        assert_eq!(prefetch(900, end, &(0..12)), Some(0..64));
        assert_eq!(prefetch(900, 0..64, &(110..400)).unwrap().len(), MAX_ROWS);
        assert_eq!(prefetch(900, 0..64, &(0..0)), None);
    }

    #[test]
    fn labels_are_local_even_for_unknown_or_corrupted_values() {
        let item = describe("History", 9, "unknown_site,invalid_room,invalid_watch_time");
        assert_eq!(item.source, "历史  History");
        assert_eq!(item.reason, "站点未知、房间号无效、观看时间无效");
        assert_eq!(item.id, 9);
        let item = describe("敏感表名", 4, "任意旧数据,invalid_room");
        assert_eq!(item.source, "未知表");
        assert_eq!(item.reason, "其他异常、房间号无效");
    }
}
