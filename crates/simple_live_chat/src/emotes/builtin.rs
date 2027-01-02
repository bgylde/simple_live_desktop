//! 网页端基础表情的公开名称和静态资源路径。来源为 Dart Simple Live 的
//! douyu_emoticon、huya_emoticon。这里只保存映射，不随包分发图片。
pub(super) const HUYA: &[(&str, &str)] = &[
    ("大笑", "dx"),
    ("送花", "sh"),
    ("偷笑", "tx"),
    ("大哭", "dk"),
    ("嘿哈", "hh"),
    ("666", "66"),
    ("感动", "gd"),
    ("疑问", "yw"),
    ("喜欢", "xh"),
    ("奸笑", "jx"),
    ("赞", "zan"),
    ("可爱", "ka"),
    ("傲慢", "am"),
    ("开心", "kx"),
    ("拜拜", "88"),
    ("害羞", "hx"),
    ("衰", "zs"),
    ("吐血", "pu"),
    ("嘴馋", "zc"),
    ("生气", "sq"),
    ("扶额", "fe"),
    ("闭嘴", "bz"),
    ("枯萎", "kw"),
    ("嘘", "xu"),
    ("笑哭", "xk"),
    ("流汗", "lh"),
    ("不看", "bk"),
    ("哈欠", "hq"),
    ("调皮", "tp"),
    ("鬼脸", "gl"),
    ("戳脸", "cl"),
    ("大哥", "dg"),
    ("困", "kun"),
    ("拥抱", "yb"),
    ("猪头", "zt"),
    ("骷髅", "kl"),
    ("臭臭", "cc"),
    ("心动", "xd"),
    ("刀", "dao"),
];
pub(super) const DOUYU: &[(&str, &str)] = &[
    (
        "大叫",
        "https://img.douyucdn.cn/data/yuba/emotion/2020/06/05/202006052017391405125927966.png",
    ),
    (
        "就这",
        "https://img.douyucdn.cn/data/yuba/emotion/2020/06/05/202006052017599826555609738.png",
    ),
    (
        "口罩",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/kouzhao_18771f5.png",
    ),
    (
        "喷子",
        "https://img.douyucdn.cn/data/yuba/emotion/2020/06/05/202006052018439848438484956.png",
    ),
    (
        "招财猫",
        "https://img.douyucdn.cn/data/yuba/emotion/2020/06/05/202006052019021652322498063.png",
    ),
    (
        "白妹",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/baimei_c02a7d8.png",
    ),
    (
        "半遮面",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/banzhemian_63ad982.png",
    ),
    (
        "憨憨",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/hanhan_9bce763.png",
    ),
    (
        "开车",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/kaiche_5da53a8.png",
    ),
    (
        "奈斯",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/20191122110933474751962373.png",
    ),
    (
        "嘻嘻",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109334830819644607.png",
    ),
    (
        "暴躁",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109338791104809856.png",
    ),
    (
        "吃惊",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/chijing_ff6ad76.png",
    ),
    (
        "瞅瞅",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109345892206725751.png",
    ),
    (
        "发狂",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/fakuang_714ca05.png",
    ),
    (
        "跟我来",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/genwolai_0993438.png",
    ),
    (
        "呱呱",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/guagua_b735435.png",
    ),
    (
        "鼓掌",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/guzhang_7307034.png",
    ),
    (
        "哈喽",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/halou_710cca7.png",
    ),
    (
        "好困",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109368803147669567.png",
    ),
    (
        "哼",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109372436826126339.png",
    ),
    (
        "猴子",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/houzi_0c868ce.png",
    ),
    (
        "绝望",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/20191122110938107752806862.png",
    ),
    (
        "乐呵",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/lehe_996dbeb.png",
    ),
    (
        "喵喵",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109388626230251833.png",
    ),
    (
        "内伤",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/neishang_0e0ed95.png",
    ),
    (
        "凝视",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/ningshi_8d0bed4.png",
    ),
    (
        "期待",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/20191122110940308531516290.png",
    ),
    (
        "伤感",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109404796147084483.png",
    ),
    (
        "伤心",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/shangxin_51a921e.png",
    ),
    (
        "生气",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109411953110444059.png",
    ),
    (
        "思考",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109415456321094167.png",
    ),
    (
        "six",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/six_02f6b81.png",
    ),
    (
        "天呐",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/tianna_ee42268.png",
    ),
    (
        "调戏",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/tiaoxi_957638f.png",
    ),
    (
        "哇",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/wa_281d84c.png",
    ),
    (
        "我去",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109434306279714848.png",
    ),
    (
        "咬",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/yao_376d56d.png",
    ),
    (
        "有毒",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/youdu_aa0e7b1.png",
    ),
    (
        "赞一个",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/zanyige_088bee5.png",
    ),
    (
        "阵亡",
        "https://img.douyucdn.cn/data/yuba/emotion/2019/11/22/201911221109448611190366642.png",
    ),
    (
        "6666",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/6666_e3dd0e9.png",
    ),
    (
        "比心",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/bixin_3d646bc.png",
    ),
    (
        "什么",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/shenme_2850187.png",
    ),
    (
        "冲冲冲",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/chongchongchong_adaebe4.png",
    ),
    (
        "谢谢啦",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/xiexiela_f2ceb2f.png",
    ),
    (
        "胜利",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/shengli_2e7d119.png",
    ),
    (
        "打扰啦",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/daraola_390c6bb.png",
    ),
    (
        "哭哭",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/kuku_a53b578.png",
    ),
    (
        "MVP",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/mvp_c4f594b.png",
    ),
    (
        "加油啦",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/jiayoula_fcd9cd4.png",
    ),
    (
        "别毒奶",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/biedunai_f7f0d3b.png",
    ),
    (
        "给力嗷",
        "https://shark2.douyucdn.cn/front-publish/live-next-player-aside-master/assets/images/geiliao_4b7e33b.png",
    ),
];
