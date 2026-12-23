use std::collections::BTreeMap;

fn rank(site: &str, id: &str) -> Option<u64> {
    // 适配器的数字 ID 均由整数 to_string 生成。拒绝别名，不能让两个 ID 指向同一档。
    let positive = || {
        crate::fields::positive(id)
            .ok()
            .filter(|_| !id.starts_with('0'))
    };
    match site {
        // B 站的 accept_qn 仅保留小于当前 qn 的低档。
        "bilibili" => positive(),
        // 虎牙的原画为 0（不附加 ratio），其他档位是有符号 32 位范围内的正码率。
        "huya" if id == "0" => Some(u64::MAX),
        "huya" => positive().filter(|&rate| rate <= i32::MAX as u64),
        "douyin" => crate::douyin::quality_rank(id),
        // 斗鱼 rate 是选择编号。直链会按协议重排，Web 也可能前置实际获配档，无法证明高低。
        _ => None,
    }
}

/// 仅从当前播放票据提供的菜单中选出最接近的较低档。选择结果不授予播放权限。
/// 菜单有未知或重复项时交由用户手选，不读取显示名称，也不发起站点请求。
pub fn lower_playback_quality<'a>(
    site: &str,
    current: &str,
    qualities: &'a [String],
) -> Option<&'a str> {
    if !(2..=32).contains(&qualities.len()) || !(1..=64).contains(&current.len()) {
        return None;
    }
    let mut selected = None;
    let mut menu = BTreeMap::new();
    for id in qualities {
        if !(1..=64).contains(&id.len()) {
            return None;
        }
        let level = rank(site, id)?;
        if menu.insert(level, id.as_str()).is_some() {
            return None;
        }
        if id == current {
            selected = Some(level);
        }
    }
    menu.range(..selected?).next_back().map(|(_, &id)| id)
}

#[cfg(test)]
mod tests {
    use super::lower_playback_quality as lower;

    #[test]
    fn numeric_menus_use_the_nearest_granted_lower_level_in_any_order() {
        let qn = ["150", "10000", "80", "250", "400"].map(String::from);
        assert_eq!(lower("bilibili", "400", &qn), Some("250"));
        assert_eq!(lower("bilibili", "150", &qn), Some("80"));
        assert_eq!(lower("bilibili", "80", &qn), None);
        assert_eq!(lower("bilibili", "10000", &qn[1..4]), Some("250"));
        assert_eq!(lower("bilibili", "400", &qn[..4]), None);

        let rates = ["900", "0", "2000", "4000"].map(String::from);
        assert_eq!(lower("huya", "0", &rates), Some("4000"));
        assert_eq!(lower("huya", "4000", &rates), Some("2000"));
        assert_eq!(lower("huya", "2000", &rates), Some("900"));
        assert_eq!(lower("huya", "900", &rates), None);
    }

    #[test]
    fn sdk_keys_follow_known_levels_only_and_douyu_rate_is_not_a_rank() {
        let levels = ["hd", "ld", "uhd", "sd", "origin"].map(String::from);
        for (from, to) in [("origin", "uhd"), ("uhd", "hd"), ("hd", "sd"), ("sd", "ld")] {
            assert_eq!(lower("douyin", from, &levels), Some(to));
        }
        assert_eq!(lower("douyin", "ld", &levels), None);
        assert_eq!(lower("douyin", "hd", &levels[..2]), Some("ld"));
        assert_eq!(lower("douyin", "origin", &levels[..4]), None);
        // 当前档可能为优先的 FLV，下一项却是 HLS 原画。
        let rates = ["1", "0", "4"].map(String::from);
        assert_eq!(lower("douyu", "1", &rates), None);
        assert_eq!(lower("douyu", "0", &rates), None);
    }

    #[test]
    fn ambiguous_or_malformed_menus_never_suggest_a_quality() {
        for bad in [
            "",
            "0",
            "0150",
            "+80",
            "80 ",
            "80.0",
            "18446744073709551616",
            "高清",
            "250",
            "150",
        ] {
            let qn = ["250", "150", bad].map(String::from);
            assert_eq!(lower("bilibili", "250", &qn), None);
        }
        let rates = ["0", "2000", "2147483648"].map(String::from);
        assert_eq!(lower("huya", "0", &rates), None);
        let duplicate = ["0", "2000", "2000"].map(String::from);
        assert_eq!(lower("huya", "0", &duplicate), None);
        let levels = ["origin", "hd", "unknown"].map(String::from);
        assert_eq!(lower("douyin", "origin", &levels), None);
        assert_eq!(lower("douyin", "unknown", &levels), None);
        assert_eq!(lower("douyin", "origin", &levels[..1]), None);
        assert_eq!(lower("douyin", "origin", &[]), None);
        let long = "q".repeat(65);
        let oversized = ["origin", "hd", &long].map(String::from);
        assert_eq!(lower("douyin", "origin", &oversized), None);
        assert_eq!(lower("douyin", &long, &oversized), None);
        let too_many: Vec<_> = (1..=33).map(|n| n.to_string()).collect();
        assert_eq!(lower("bilibili", "32", &too_many[..32]), Some("31"));
        assert_eq!(lower("bilibili", "32", &too_many), None);
        assert_eq!(lower("unknown", "32", &too_many[..32]), None);
    }
}
