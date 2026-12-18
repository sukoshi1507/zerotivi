// SPDX-License-Identifier: MIT
//! French, English, Japanese and Simplified Chinese strings. Texts of several lines are separated by `\n`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Fr,
    En,
    Ja,
    Zh,
}

pub const LANGS: [Lang; 4] = [Lang::Fr, Lang::En, Lang::Ja, Lang::Zh];

impl Lang {
    /// From a locale such as `fr_FR.UTF-8` or `zh_CN`; anything unknown gives French.
    pub fn from_code(code: &str) -> Lang {
        let c = code.to_lowercase();
        if c.starts_with("en") {
            Lang::En
        } else if c.starts_with("ja") {
            Lang::Ja
        } else if c.starts_with("zh") {
            Lang::Zh
        } else {
            Lang::Fr
        }
    }

    pub fn code(self) -> &'static str {
        ["fr", "en", "ja", "zh"][self as usize]
    }

    /// The language written in itself, as the picker lists it.
    pub fn native_name(self) -> &'static str {
        ["Français", "English", "日本語", "中文"][self as usize]
    }

    pub fn next(self) -> Lang {
        LANGS[(self as usize + 1) % LANGS.len()]
    }

    /// Face of the Noto Sans CJK collection (Han glyphs differ: Japanese = 0, Simplified Chinese = 2).
    pub fn cjk_face(self) -> u32 {
        if self == Lang::Zh {
            2
        } else {
            0
        }
    }
}

macro_rules! strings {
    ($($name:ident: $fr:expr, $en:expr, $ja:expr, $zh:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Str { $($name),* }

        pub const ALL: &[Str] = &[$(Str::$name),*];

        pub fn tr(lang: Lang, s: Str) -> &'static str {
            match s { $(Str::$name => [$fr, $en, $ja, $zh][lang as usize]),* }
        }
    };
}

strings! {
    TabTv: "TV", "TV", "テレビ", "电视";
    TabRetro: "Rétro", "Retro", "レトロ", "复古";
    TabRadio: "Radio", "Radio", "ラジオ", "广播";
    TabBrowse: "Parcourir", "Browse", "ブラウズ", "浏览";
    TabFavs: "Favoris", "Favs", "お気に入り", "收藏";
    Subtitle: "TV et radio en ligne", "Internet TV and radio", "ネットTV・ラジオ", "网络电视与广播";
    HintMove: "chaîne", "channel", "チャンネル", "频道";
    HintTab: "onglet", "tab", "タブ", "标签";
    HintQuit: "quitter", "quit", "終了", "退出";
    NoChannels: "Aucune chaîne", "No channels", "チャンネルなし", "没有频道";
    Loading: "Chargement…", "Loading…", "読み込み中…", "加载中…";
    NoticeNoNetwork: "Réseau indisponible", "Network unavailable", "ネットワークに接続できません", "网络不可用";
    NoticeCurlMissing: "curl introuvable", "curl not found", "curl が見つかりません", "找不到 curl";
    NoticeNoChannels: "Aucune chaîne iptv-org", "No iptv-org channels", "iptv-org のチャンネルなし", "没有 iptv-org 频道";
    NoticeNoStations: "Aucune station", "No stations", "局なし", "没有电台";
    HintRadio: "radio", "radio", "ラジオ", "电台";
    NoFavs: "Aucun favori (B pour ajouter)", "No favourites (B to add)", "お気に入りなし（Bで追加）", "没有收藏（按B添加）";
    FavAdded: "Ajouté", "Added", "追加", "已添加";
    FavRemoved: "Retiré", "Removed", "削除", "已移除";
    HintFav: "fav", "fav", "お気に入り", "收藏";
    PickLang: "Langue", "Language", "言語", "语言";
    HintLang: "langue", "lang", "言語", "语言";
    NoticeStale: "Liste en cache (hors ligne)", "Cached list (offline)", "キャッシュのリスト（オフライン）", "缓存列表（离线）";
    HintCountry: "pays", "country", "国", "国家";
    HintGenre: "genre", "genre", "ジャンル", "类别";
    HintPick: "choisir", "pick", "選択", "选择";
    HintBack: "retour", "back", "戻る", "返回";
    PickCountry: "Pays", "Country", "国を選ぶ", "选择国家";
    PickCategory: "Genre", "Category", "ジャンルを選ぶ", "选择类别";
    NoRetro: "Pas de retro.txt", "No retro.txt", "retro.txt なし", "没有 retro.txt";
    NoticeNoProgrammes: "Aucun programme", "No programmes", "番組なし", "没有节目";
    RetroNow: "Maintenant", "Now", "現在", "正在播放";
    RetroLeft: "restant", "left", "残り", "剩余";
    RetroNext: "Ensuite", "Next", "次", "接下来";
    HintGuide: "fiche", "guide", "詳細", "详情";
    HintExt: "écran ext.", "ext. screen", "外部", "外屏";
    HintYes: "oui", "yes", "はい", "是";
    HintNo: "non", "no", "いいえ", "否";
    ConfirmExt: "Voyez-vous l'image\nsur l'écran externe ?", "Do you see the picture\non the external screen?", "外部画面に\n画像が見えますか?", "外接屏幕上\n能看到画面吗?";
    StartingExt: "Écran externe en préparation…", "Starting external screen…", "外部画面を準備中…", "正在准备外接屏幕…";
    NoticeUnavailable: "Écran externe indisponible", "External screen unavailable", "外部画面を使えません", "外接屏幕不可用";
    NoticeBusy: "Écran externe déjà utilisé", "External screen already in use", "外部画面は使用中です", "外接屏幕正在使用";
    NoticeFfmpegMissing: "ffmpeg introuvable", "ffmpeg not found", "ffmpeg が見つかりません", "找不到 ffmpeg";
    PlayStarting: "Démarrage…", "Starting…", "開始中…", "启动中…";
    PlayPlaying: "Lecture", "Playing", "再生中", "播放中";
    PlayStopped: "Arrêté", "Stopped", "停止", "已停止";
    PlayFailed: "Échec de lecture", "Playback failed", "再生できません", "播放失败";
    NoticeLost: "Écran externe perdu", "External screen lost", "外部画面が切れました", "外接屏幕已断开";
    NoticeBack: "Écran interne", "Built-in screen", "本体画面", "内置屏幕";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_string_exists_in_every_language_with_the_same_number_of_lines() {
        for &s in ALL {
            for lang in LANGS {
                assert!(!tr(lang, s).is_empty(), "{lang:?} {s:?}");
                assert_eq!(tr(lang, s).lines().count(), tr(Lang::Fr, s).lines().count(), "{lang:?} {s:?}");
            }
        }
    }

    #[test]
    fn the_language_follows_the_locale() {
        assert_eq!(Lang::from_code("ja_JP.UTF-8"), Lang::Ja);
        assert_eq!(Lang::from_code("C"), Lang::Fr);
        assert_eq!(Lang::Zh.next(), Lang::Fr);
    }
}
