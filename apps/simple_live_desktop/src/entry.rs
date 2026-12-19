//! 搜索框与命令行共用同一条分享入口。UI 只解析文本，短链在后台匿名展开。
use super::*;
use simple_live_sites::{SiteError, SiteResult, share};

pub(super) const EMPTY_QUERY: &str = "关键字不能为空";

enum Destination {
    Room(usize, String),
    Short(usize, share::Share),
    Keyword,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Query {
    Empty,
    Navigation,
    Results,
}

fn query(page: &Page, expanded: bool, site: usize, text: &str) -> Option<Query> {
    if !expanded && !matches!(page, Page::Search(_)) {
        None
    } else if text.trim().is_empty() {
        Some(Query::Empty)
    } else if expanded
        || (Some(site) == platform("douyin") && text.trim().bytes().all(|b| b.is_ascii_digit()))
        || !matches!(share::parse(text), Ok(None))
    {
        // 抖音匿名搜索受限，结果页也允许按房间号进房。其他平台保留数字关键词。
        // 不把完整链接或其查询参数交给当前平台的搜索接口。
        Some(Query::Navigation)
    } else {
        Some(Query::Results)
    }
}

fn destination(text: &str, site: usize, cli: bool) -> SiteResult<Destination> {
    let text = text.trim();
    if text.is_empty() || site >= SITES.len() || text.len() > 4096 {
        return Err(SiteError::InvalidInput);
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return if text.len() <= 24 {
            Ok(Destination::Room(site, text.into()))
        } else {
            Err(SiteError::InvalidInput)
        };
    }
    if let Some(link) = share::parse(text)? {
        let index = platform(link.site()).ok_or(SiteError::InvalidInput)?;
        return match link.room_id() {
            Some(id) if valid_room(id) => Ok(Destination::Room(index, id.into())),
            Some(_) => Err(SiteError::InvalidInput),
            None => Ok(Destination::Short(index, link)),
        };
    }
    if cli && valid_room(text) {
        Ok(Destination::Room(site, text.into()))
    } else if cli || text.contains("://") {
        Err(SiteError::InvalidInput)
    } else {
        Ok(Destination::Keyword)
    }
}

impl Home {
    /// 主导航查找先尝试进房，结果页内联输入框沿用 SearchPage 的关键字语义。
    pub(super) fn submit_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.value();
        let expanded = self.expanded
            || self.toolbar_search()
            || (self.prefs.top_nav && self.top_bar(window).search);
        let Some(query) = query(&self.page, expanded, self.prefs.site, &value) else {
            return;
        };
        let outcome = if query == Query::Empty {
            if !self.toolbar_search() {
                self.expanded = expanded;
            }
            self.resolving.cancel();
            self.notice = Some(EMPTY_QUERY.into());
            self.input.focus.focus(window, cx);
            "empty"
        } else {
            self.expanded = false;
            if query == Query::Navigation && self.submit_room(&value, false, cx) {
                // 两个输入框共用编辑器。进房后还原结果页的词，避免把分享链接留在搜索框。
                if let Page::Search(keyword) = &self.page {
                    self.input.replace_value(keyword);
                } else {
                    self.input.replace_value("");
                }
                "room"
            } else {
                self.search_again(value, cx);
                "keyword"
            }
        };
        if self.catalog.fixture {
            // 只记合成目录的提交入口和分支，不记录输入文本或具体房间。
            println!("find_submit expanded={} outcome={outcome}", expanded as u8);
        }
    }

    /// 只让普通文本进入关键词搜索，避免把带查询参数的链接发送给当前站点。
    pub(super) fn submit_room(&mut self, text: &str, cli: bool, cx: &mut Context<Self>) -> bool {
        match destination(text, self.prefs.site, cli) {
            Ok(Destination::Keyword) => return false,
            Ok(Destination::Room(index, id)) => self.play(index, id, cx),
            Ok(Destination::Short(index, link)) => self.open_share(index, link, cx),
            Err(_) => {
                self.resolving.cancel();
                self.notice = Some("请输入房间号或一条支持的直播间链接".into());
                cx.notify();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_box_distinguishes_navigation_from_inline_numeric_search() {
        let results = Page::Search("模拟".into());
        for page in [&Page::Home, &results, &Page::Settings, &Page::Sync] {
            assert_eq!(query(page, true, 0, "模拟"), Some(Query::Navigation));
            assert_eq!(query(page, true, 0, "　 取景 "), Some(Query::Navigation));
            assert_eq!(query(page, true, 0, "　 "), Some(Query::Empty));
        }
        assert_eq!(query(&results, false, 0, ""), Some(Query::Empty));
        assert_eq!(query(&results, false, 0, "12345"), Some(Query::Results));
        assert_eq!(query(&results, true, 0, "12345"), Some(Query::Navigation));
        let dy = platform("douyin").unwrap();
        assert_eq!(
            query(&results, false, dy, " 12345 "),
            Some(Query::Navigation)
        );
        assert_eq!(query(&results, false, dy, "音乐"), Some(Query::Results));
        for link in [
            "示例 https://live.bilibili.com/1?ignored=a",
            "直播分享 live.bilibili.com/1?ignored=a",
            "b23.tv/demo/",
            "www.huya.com.bad.invalid/1?ignored=a",
            "https://example.invalid",
            " //example.invalid",
        ] {
            assert_eq!(query(&results, false, 0, link), Some(Query::Navigation));
        }
        assert_eq!(query(&Page::Settings, false, 0, "12345"), None);
        assert_eq!(query(&Page::Sync, false, 0, "12345"), None);
    }

    fn direct(value: &str, site: usize) -> Option<(usize, String)> {
        match destination(value, site, false).ok()? {
            Destination::Room(index, id) => Some((index, id)),
            _ => None,
        }
    }

    #[test]
    fn room_jump_discards_query_and_never_requests_unknown_hosts() {
        assert_eq!(direct(" 006 ", 0), Some((0, "006".into())));
        assert_eq!(
            direct("https://live.bilibili.com/blanc/12?token=ignored", 3),
            Some((0, "12".into()))
        );
        assert_eq!(
            direct("https://www.huya.com/live123", 0),
            Some((2, "live123".into()))
        );
        for raw in [
            "",
            "https://live.bilibili.com.bad.test/1",
            "https://a@live.bilibili.com/1",
            "http://localhost/1",
            "https://live.bilibili.com/1/2",
            "https://live.bilibili.com/1%2F2",
            "file:///1",
        ] {
            assert!(direct(raw, 0).is_none());
        }
        assert_eq!(web(0, "../a"), "https://live.bilibili.com/");
    }

    #[test]
    fn bare_share_links_are_routed_across_sites_and_never_used_as_search_terms() {
        assert_eq!(
            direct("LIVE.BILIBILI.COM/12?x=1", 2),
            Some((0, "12".into()))
        );
        assert_eq!(
            direct("斗鱼 www.douyu.com/abc_1", 0),
            Some((1, "abc_1".into()))
        );
        assert_eq!(direct("m.huya.com/abc", 3), Some((2, "abc".into())));
        assert_eq!(direct("live.douyin.com/12", 1), Some((3, "12".into())));
        assert!(matches!(
            destination("v.douyin.com/Ab1/", 0, false),
            Ok(Destination::Short(3, _))
        ));
        for value in [
            "live.bilibili.com/0?ignored=a",
            "www.huya.com/abc douyu.com/42",
            "a@b23.tv/abc",
        ] {
            assert!(destination(value, 0, false).is_err());
        }
        assert_eq!(
            query(&Page::Search("模拟".into()), false, 0, "AC/DC"),
            Some(Query::Results)
        );
    }

    #[test]
    fn sharing_respects_the_link_host_and_retains_keyword_search() {
        assert!(matches!(
            destination("直播推荐", 1, false),
            Ok(Destination::Keyword)
        ));
        assert!(matches!(
            destination("game123", 2, false),
            Ok(Destination::Keyword)
        ));
        assert!(matches!(
            destination("game123", 2, true),
            Ok(Destination::Room(2, _))
        ));
        assert_eq!(
            direct("快来看 https://live.bilibili.com/123?ignored=a 直播", 2),
            Some((0, "123".into()))
        );
        assert!(matches!(
            destination("https://b23.tv/Abc123", 1, false),
            Ok(Destination::Short(0, _))
        ));
        assert!(
            destination(
                "https://www.huya.com/abc https://live.bilibili.com/42",
                0,
                false
            )
            .is_err()
        );
        assert!(destination("https://other.invalid/12?secret=s", 3, false).is_err());
    }
}
