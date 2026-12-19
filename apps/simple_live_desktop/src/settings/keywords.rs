//! 关键字框与每一行的删除按钮共享设置卡焦点。异步更新只按词值匹配。
use super::*;

#[derive(Default)]
pub(super) struct KeywordFocus(Option<String>);

#[derive(Debug, PartialEq)]
enum Step {
    Pass,
    Focus(Option<usize>),
    Remove(String),
    Handled,
}

pub(super) fn without_word(value: &PlayerDefaults, word: &str) -> Option<PlayerDefaults> {
    let index = value.keywords.iter().position(|v| v == word)?;
    let mut result = value.clone();
    result.keywords.remove(index);
    Some(result)
}

impl KeywordFocus {
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }

    pub(super) fn selected(&self, value: &str) -> bool {
        self.0.as_deref() == Some(value)
    }

    pub(super) fn reconcile(&mut self, words: &[String]) {
        if self.0.as_ref().is_some_and(|v| !words.contains(v)) {
            self.clear();
        }
    }

    // None 是添加框。右键从第一项进入，左键从最后一项进入。B / Esc 先退回添加框。
    fn press(&mut self, words: &[String], key: &str, held: bool) -> Step {
        let at = words.iter().position(|word| self.selected(word));
        if self.0.is_some() && at.is_none() {
            self.clear();
            return Step::Focus(None);
        }
        let next = match key {
            "right" if !words.is_empty() => {
                Some(at.map_or(0, |i| i + 1)).filter(|i| *i < words.len())
            }
            "left" if !words.is_empty() => at.unwrap_or(words.len()).checked_sub(1),
            "escape" if at.is_some() => None,
            "enter" | "space" | "delete" if at.is_some() => {
                if held {
                    return Step::Handled;
                }
                return Step::Remove(self.0.take().expect("focused keyword"));
            }
            // 未选中单词时不按下标盲删最后一条，长按也不能删除相邻记录。
            "delete" => return Step::Handled,
            _ => return Step::Pass,
        };
        self.0 = next.map(|i| words[i].clone());
        Step::Focus(next)
    }
}

impl Home {
    pub(super) fn keyword_key(
        &mut self,
        key: &str,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self
            .form
            .keyword_focus
            .press(&self.form.player.keywords, key, held)
        {
            Step::Pass => return false,
            Step::Focus(at) => {
                if let Some(index) = at {
                    self.form.keyword_scroll.scroll_to_item(index);
                }
                cx.notify();
            }
            Step::Remove(word) => self.handle(Action::Setting(Command::Remove(word)), window, cx),
            Step::Handled => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_word_can_be_deleted_by_keyboard_or_controller_without_repeat() {
        let words = ["甲".into(), "中间".into(), "乙".into()];
        for key in ["delete", "enter", "space"] {
            let mut focus = KeywordFocus::default();
            assert_eq!(focus.press(&words, "right", false), Step::Focus(Some(0)));
            assert_eq!(focus.press(&words, "right", false), Step::Focus(Some(1)));
            assert_eq!(focus.press(&words, key, true), Step::Handled);
            assert_eq!(focus.press(&words, key, false), Step::Remove("中间".into()));
            assert_eq!(focus.press(&words, "delete", true), Step::Handled);
            assert_eq!(focus.press(&words, "enter", false), Step::Pass);
        }
    }

    #[test]
    fn removing_a_keyword_does_not_overwrite_other_settings() -> anyhow::Result<()> {
        use simple_live_store::Store;
        let folder = std::env::temp_dir().join(format!(
            "simple_live_words-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir(&folder)?;
        let path = folder.join("prefs.db");
        let original = PlayerDefaults {
            keywords: vec!["甲".into(), "中间".into(), "乙".into()],
            ..Default::default()
        };
        {
            let db = Store::open(&path)?;
            db.edit_player_defaults(&PlayerDefaults::default(), &original)?;
            let mut focus = KeywordFocus::default();
            focus.press(&original.keywords, "right", false);
            focus.press(&original.keywords, "right", false);
            let Step::Remove(word) = focus.press(&original.keywords, "delete", false) else {
                panic!("middle word was not selected");
            };
            let updated = without_word(&original, &word).unwrap();
            assert!(without_word(&updated, &word).is_none());
            let concurrent = PlayerDefaults {
                font_size: 26,
                ..original.clone()
            };
            db.edit_player_defaults(&original, &concurrent)?;
            db.edit_player_defaults(&original, &updated)?;
        }
        let saved = Store::open(&path)?.player_defaults()?;
        assert_eq!(saved.keywords, ["甲", "乙"]);
        assert_eq!(saved.font_size, 26);
        std::fs::remove_file(path)?;
        std::fs::remove_dir(folder)?;
        Ok(())
    }

    #[test]
    fn focus_moves_with_word_when_other_window_edits_the_list() {
        let mut words = ["甲".into(), "乙".into(), "丙".into()];
        let mut focus = KeywordFocus::default();
        assert_eq!(focus.press(&words, "left", false), Step::Focus(Some(2)));
        words.swap(2, 0);
        focus.reconcile(&words);
        assert!(focus.selected("丙"));
        assert_eq!(focus.press(&words, "right", false), Step::Focus(Some(1)));
        words[1] = "新".into();
        focus.reconcile(&words);
        assert_eq!(focus.press(&words, "delete", false), Step::Handled);
        assert_eq!(focus.press(&words, "left", false), Step::Focus(Some(2)));
        assert_eq!(focus.press(&words, "escape", false), Step::Focus(None));
        assert_eq!(focus.press(&words, "escape", false), Step::Pass);
        assert_eq!(focus.press(&[], "enter", false), Step::Pass);
    }
}
