//! The countries and categories offered by the pickers. iptv-org names its lists by ISO 3166 country code
//! (`countries/fr.m3u`) and by category id (`categories/news.m3u`); only what is listed here can be asked for.
//! Names are in fr, en, ja, zh (index 0 to 3, the order of `Lang`).

pub type Names = [&'static str; 4];

/// (iptv-org code, names)
pub const COUNTRIES: &[(&str, Names)] = &[
    ("fr", ["France", "France", "フランス", "法国"]),
    ("be", ["Belgique", "Belgium", "ベルギー", "比利时"]),
    ("ch", ["Suisse", "Switzerland", "スイス", "瑞士"]),
    ("ca", ["Canada", "Canada", "カナダ", "加拿大"]),
    ("lu", ["Luxembourg", "Luxembourg", "ルクセンブルク", "卢森堡"]),
    ("us", ["États-Unis", "United States", "アメリカ", "美国"]),
    ("uk", ["Royaume-Uni", "United Kingdom", "イギリス", "英国"]),
    ("ie", ["Irlande", "Ireland", "アイルランド", "爱尔兰"]),
    ("de", ["Allemagne", "Germany", "ドイツ", "德国"]),
    ("at", ["Autriche", "Austria", "オーストリア", "奥地利"]),
    ("it", ["Italie", "Italy", "イタリア", "意大利"]),
    ("es", ["Espagne", "Spain", "スペイン", "西班牙"]),
    ("pt", ["Portugal", "Portugal", "ポルトガル", "葡萄牙"]),
    ("nl", ["Pays-Bas", "Netherlands", "オランダ", "荷兰"]),
    ("se", ["Suède", "Sweden", "スウェーデン", "瑞典"]),
    ("no", ["Norvège", "Norway", "ノルウェー", "挪威"]),
    ("dk", ["Danemark", "Denmark", "デンマーク", "丹麦"]),
    ("fi", ["Finlande", "Finland", "フィンランド", "芬兰"]),
    ("pl", ["Pologne", "Poland", "ポーランド", "波兰"]),
    ("cz", ["Tchéquie", "Czechia", "チェコ", "捷克"]),
    ("gr", ["Grèce", "Greece", "ギリシャ", "希腊"]),
    ("ro", ["Roumanie", "Romania", "ルーマニア", "罗马尼亚"]),
    ("ru", ["Russie", "Russia", "ロシア", "俄罗斯"]),
    ("ua", ["Ukraine", "Ukraine", "ウクライナ", "乌克兰"]),
    ("tr", ["Turquie", "Türkiye", "トルコ", "土耳其"]),
    ("ma", ["Maroc", "Morocco", "モロッコ", "摩洛哥"]),
    ("dz", ["Algérie", "Algeria", "アルジェリア", "阿尔及利亚"]),
    ("tn", ["Tunisie", "Tunisia", "チュニジア", "突尼斯"]),
    ("eg", ["Égypte", "Egypt", "エジプト", "埃及"]),
    ("sn", ["Sénégal", "Senegal", "セネガル", "塞内加尔"]),
    ("ci", ["Côte d'Ivoire", "Côte d'Ivoire", "コートジボワール", "科特迪瓦"]),
    ("za", ["Afrique du Sud", "South Africa", "南アフリカ", "南非"]),
    ("sa", ["Arabie saoudite", "Saudi Arabia", "サウジアラビア", "沙特阿拉伯"]),
    ("il", ["Israël", "Israel", "イスラエル", "以色列"]),
    ("in", ["Inde", "India", "インド", "印度"]),
    ("cn", ["Chine", "China", "中国", "中国"]),
    ("hk", ["Hong Kong", "Hong Kong", "香港", "香港"]),
    ("tw", ["Taïwan", "Taiwan", "台湾", "台湾"]),
    ("jp", ["Japon", "Japan", "日本", "日本"]),
    ("kr", ["Corée du Sud", "South Korea", "韓国", "韩国"]),
    ("th", ["Thaïlande", "Thailand", "タイ", "泰国"]),
    ("vn", ["Viêt Nam", "Vietnam", "ベトナム", "越南"]),
    ("id", ["Indonésie", "Indonesia", "インドネシア", "印度尼西亚"]),
    ("au", ["Australie", "Australia", "オーストラリア", "澳大利亚"]),
    ("nz", ["Nouvelle-Zélande", "New Zealand", "ニュージーランド", "新西兰"]),
    ("br", ["Brésil", "Brazil", "ブラジル", "巴西"]),
    ("ar", ["Argentine", "Argentina", "アルゼンチン", "阿根廷"]),
    ("mx", ["Mexique", "Mexico", "メキシコ", "墨西哥"]),
    ("cl", ["Chili", "Chile", "チリ", "智利"]),
    ("co", ["Colombie", "Colombia", "コロンビア", "哥伦比亚"]),
];

/// (iptv-org category id, names)
pub const CATEGORIES: &[(&str, Names)] = &[
    ("general", ["Généraliste", "General", "総合", "综合"]),
    ("news", ["Info", "News", "ニュース", "新闻"]),
    ("sports", ["Sport", "Sports", "スポーツ", "体育"]),
    ("movies", ["Cinéma", "Movies", "映画", "电影"]),
    ("series", ["Séries", "Series", "ドラマ", "剧集"]),
    ("music", ["Musique", "Music", "音楽", "音乐"]),
    ("kids", ["Enfants", "Kids", "キッズ", "儿童"]),
    ("animation", ["Animation", "Animation", "アニメ", "动画"]),
    ("documentary", ["Documentaire", "Documentary", "ドキュメンタリー", "纪录片"]),
    ("entertainment", ["Divertissement", "Entertainment", "エンタメ", "娱乐"]),
    ("comedy", ["Humour", "Comedy", "コメディ", "喜剧"]),
    ("culture", ["Culture", "Culture", "文化", "文化"]),
    ("education", ["Éducation", "Education", "教育", "教育"]),
    ("science", ["Sciences", "Science", "科学", "科学"]),
    ("classic", ["Classiques", "Classic", "クラシック", "经典"]),
    ("family", ["Famille", "Family", "ファミリー", "家庭"]),
    ("lifestyle", ["Art de vivre", "Lifestyle", "ライフスタイル", "生活"]),
    ("cooking", ["Cuisine", "Cooking", "料理", "美食"]),
    ("travel", ["Voyage", "Travel", "旅行", "旅游"]),
    ("outdoor", ["Plein air", "Outdoor", "アウトドア", "户外"]),
    ("auto", ["Auto", "Auto", "自動車", "汽车"]),
    ("business", ["Économie", "Business", "ビジネス", "财经"]),
    ("weather", ["Météo", "Weather", "天気", "天气"]),
    ("religious", ["Religion", "Religious", "宗教", "宗教"]),
    ("public", ["Service public", "Public", "公共", "公共"]),
    ("legislative", ["Parlement", "Legislative", "議会", "议会"]),
    ("relax", ["Détente", "Relax", "リラックス", "放松"]),
    ("shop", ["Téléachat", "Shop", "ショッピング", "购物"]),
    ("interactive", ["Interactif", "Interactive", "インタラクティブ", "互动"]),
];

/// (Radio Browser tag, names): the genres of the radio list. Tags are the lower-case words the service uses.
pub const RADIO_TAGS: &[(&str, Names)] = &[
    ("pop", ["Pop", "Pop", "ポップ", "流行"]),
    ("rock", ["Rock", "Rock", "ロック", "摇滚"]),
    ("jazz", ["Jazz", "Jazz", "ジャズ", "爵士"]),
    ("classical", ["Classique", "Classical", "クラシック", "古典"]),
    ("electronic", ["Électro", "Electronic", "エレクトロ", "电子"]),
    ("dance", ["Dance", "Dance", "ダンス", "舞曲"]),
    ("hiphop", ["Hip-hop", "Hip-hop", "ヒップホップ", "嘻哈"]),
    ("reggae", ["Reggae", "Reggae", "レゲエ", "雷鬼"]),
    ("world", ["Musiques du monde", "World", "ワールド", "世界音乐"]),
    ("oldies", ["Vieux tubes", "Oldies", "オールディーズ", "怀旧"]),
    ("chillout", ["Détente", "Chillout", "チルアウト", "放松"]),
    ("news", ["Info", "News", "ニュース", "新闻"]),
    ("talk", ["Parole", "Talk", "トーク", "谈话"]),
    ("sports", ["Sport", "Sports", "スポーツ", "体育"]),
    ("culture", ["Culture", "Culture", "文化", "文化"]),
    ("kids", ["Enfants", "Kids", "キッズ", "儿童"]),
    ("religious", ["Religion", "Religious", "宗教", "宗教"]),
];

/// Names of an item in the language with this index (0 fr, 1 en, 2 ja, 3 zh).
pub fn name(names: &Names, lang: usize) -> &'static str {
    names[lang.min(3)]
}

pub fn country_name(code: &str, lang: usize) -> Option<&'static str> {
    COUNTRIES.iter().find(|(c, _)| *c == code).map(|(_, n)| name(n, lang))
}

pub fn category_name(code: &str, lang: usize) -> Option<&'static str> {
    CATEGORIES.iter().find(|(c, _)| *c == code).map(|(_, n)| name(n, lang))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iptv::{playlist_url, List};
    use std::collections::HashSet;

    #[test]
    fn codes_are_unique_valid_file_names_and_every_name_exists() {
        for table in [COUNTRIES, CATEGORIES, RADIO_TAGS] {
            let mut seen = HashSet::new();
            for (code, names) in table {
                assert!(seen.insert(*code), "duplicate {code}");
                assert!(names.iter().all(|n| !n.is_empty()), "{code}");
            }
        }
        for (c, _) in COUNTRIES {
            assert_eq!(c.len(), 2, "{c}");
            assert!(playlist_url(&List::Country((*c).into())).is_some());
        }
        for (c, _) in RADIO_TAGS {
            assert!(crate::radio::search_url("h", &crate::radio::Query::Tag((*c).into())).is_some(), "{c}");
        }
        for (c, _) in CATEGORIES {
            assert!(playlist_url(&List::Category((*c).into())).is_some(), "{c}");
        }
    }

    #[test]
    fn names_follow_the_language_index() {
        assert_eq!(country_name("jp", 0), Some("Japon"));
        assert_eq!(country_name("jp", 2), Some("日本"));
        assert_eq!(category_name("news", 1), Some("News"));
        assert_eq!(country_name("zz", 0), None);
    }
}
