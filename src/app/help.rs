use super::*;

const BASIC_GROUP: &str = "基本操作";

const BASICS: &[(&str, &str)] = &[
    (
        "フォルダを開く",
        "画面上部の「フォルダを開く」から、写真が入っている場所を選びます。左のツリーから選ぶ方法もあります。",
    ),
    (
        "プレビューペインを閉じる",
        "ペイン右上の「閉じる」でプレビュー、ファイル情報、整理パネル、ヒストグラムをまとめて隠します。「表示」で必要な項目をチェックすると戻せます。",
    ),
    (
        "機能設定",
        "「機能設定」でカテゴリを選ぶか、検索欄に機能名を入力します。機能ごとにオン・オフを保存でき、横の「?」から使い方を確認できます。",
    ),
    (
        "写真と動画を開く",
        "一覧で1回クリックするとプレビュー、ダブルクリックすると写真の閲覧または動画の再生が始まります。フォルダをクリックするとそのフォルダを開きます。",
    ),
];

pub(super) struct Search {
    terms: Vec<String>,
}

impl Search {
    pub(super) fn new(query: &str) -> Self {
        Self {
            terms: normalize(query)
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        }
    }

    pub(super) fn matches(&self, group: &str, title: &str, body: &str, alias: &str) -> bool {
        if self.terms.is_empty() {
            return true;
        }
        let text = normalize(&format!("{group} {title} {body} {alias}"));
        self.terms.iter().all(|term| text.contains(term))
    }
}

fn normalize(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch),
            _ => ch,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

impl Browser {
    pub(super) fn open_help_topic(&mut self, title: &str) {
        self.help_query.clear();
        self.help_query.push_str(title);
        self.help_group = None;
        self.help_scroll_reset = true;
        self.help_open = true;
    }

    pub(super) fn viewer_help_button(&mut self, ui: &mut Ui) {
        let key = self.shortcut_hint(crate::shortcuts::Action::Help);
        if ui
            .small_button("ヘルプ")
            .on_hover_text(if key.is_empty() {
                "機能の使い方を検索".into()
            } else {
                format!("機能の使い方を検索 · {key}")
            })
            .clicked()
        {
            let group = if self.comparison.is_some() {
                "比較"
            } else if self.current_video_index().is_some() {
                "動画"
            } else if self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.slideshow_mode)
            {
                crate::settings::SLIDES_SETTINGS
            } else {
                crate::settings::VIEWER_SETTINGS
            };
            self.open_help_topic(group);
        }
    }

    pub(super) fn help_ui(&mut self, ctx: &Context) {
        if !self.help_open {
            return;
        }
        let mut open = self.help_open;
        let browser = self.viewer.is_none() && self.comparison.is_none();
        let mut found = false;
        egui::Window::new("XYView ヘルプ")
            .open(&mut open)
            .resizable(true)
            .default_width(620.0)
            .default_pos(pos2(
                (ctx.content_rect().width() - 620.0).max(0.0) * 0.5,
                74.0,
            ))
            .show(ctx, |ui| {
                let changed = ui
                    .horizontal(|ui| {
                        let width = (ui.available_width() - 68.0).max(100.0);
                        let search = ui.add(
                            egui::TextEdit::singleline(&mut self.help_query)
                                .hint_text("機能名・操作・キーで検索")
                                .desired_width(width),
                        );
                        self.keyboard_editing |= search.has_focus();
                        if ui
                            .add_enabled(!self.help_query.is_empty(), egui::Button::new("クリア"))
                            .clicked()
                        {
                            self.help_query.clear();
                            search.request_focus();
                            true
                        } else {
                            search.changed()
                        }
                    })
                    .inner;
                let previous_group = self.help_group;
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button(self.help_group.unwrap_or("すべての分野"), |ui| {
                        if ui
                            .selectable_value(&mut self.help_group, None, "すべての分野")
                            .clicked()
                        {
                            ui.close();
                        }
                        for group in std::iter::once(BASIC_GROUP)
                            .chain(GROUPS.iter().map(|&(group, _)| group))
                        {
                            if ui
                                .selectable_value(&mut self.help_group, Some(group), group)
                                .clicked()
                            {
                                ui.close();
                            }
                        }
                    });
                    if browser && ui.small_button("機能設定を開く").clicked() {
                        self.settings_open = true;
                    }
                    if ui.small_button("ショートカット一覧").clicked() {
                        self.open_keymap();
                    }
                    ui.label(
                        RichText::new(env!("CARGO_PKG_VERSION"))
                            .color(muted_text())
                            .small(),
                    );
                });
                ui.separator();
                let query = Search::new(&self.help_query);
                let height = (ctx.content_rect().height() * 0.66).clamp(175.0, 620.0);
                let mut results = egui::ScrollArea::vertical().max_height(height);
                if changed
                    || previous_group != self.help_group
                    || std::mem::take(&mut self.help_scroll_reset)
                {
                    results = results.vertical_scroll_offset(0.0);
                }
                results.show(ui, |ui| {
                    let mut basics = BASICS
                        .iter()
                        .copied()
                        .filter(|&(title, body)| {
                            self.help_group.is_none_or(|group| group == BASIC_GROUP)
                                && query.matches(BASIC_GROUP, title, body, "")
                        })
                        .peekable();
                    if basics.peek().is_some() {
                        ui.heading(BASIC_GROUP);
                        for (title, body) in basics {
                            topic(ui, title, body);
                        }
                        found = true;
                    }
                    for &(group, entries) in GROUPS {
                        if self.help_group.is_some_and(|filter| filter != group) {
                            continue;
                        }
                        let mut entries = entries
                            .iter()
                            .copied()
                            .filter(|&(feature, title)| {
                                query.matches(group, title, feature.help(), feature.search_name())
                            })
                            .peekable();
                        if entries.peek().is_none() {
                            continue;
                        }
                        ui.heading(group);
                        for (feature, title) in entries {
                            topic(ui, title, feature.help());
                        }
                        found = true;
                    }
                    if !found {
                        ui.label("該当する機能が見つかりません。検索語や分野を変えてください。");
                    }
                });
            });
        self.help_open = open;
        #[cfg(feature = "qa")]
        if found
            && crate::qa::help_query().is_some()
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "help.png");
        }
    }
}

fn topic(ui: &mut Ui, title: &str, body: &str) {
    ui.strong(title);
    ui.label(body);
    ui.add_space(7.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_titles_instructions_and_groups_case_insensitively() {
        assert!(Search::new("静止画 ｃｔｒｌ+ホイール").matches(
            "閲覧とスライドショー",
            "Ctrl＋ホイールで拡大・縮小",
            Feature::WheelZoom.help(),
            ""
        ));
        assert!(Search::new("動画 mp4").matches(
            "動画",
            "一覧に動画を表示",
            Feature::VideoFiles.help(),
            ""
        ));
        assert!(!Search::new("カード OCR").matches(
            "一覧と移動",
            "アドレス欄から移動",
            Feature::Address.help(),
            ""
        ));
        assert!(Search::new("OCR").matches(
            "整理",
            "画像に写った文字を検索",
            Feature::OcrSearch.help(),
            Feature::OcrSearch.search_name()
        ));
    }

    #[test]
    fn every_setting_has_help_that_its_button_can_find() {
        for &(group, entries) in GROUPS {
            for &(feature, title) in entries {
                assert!(!feature.help().trim().is_empty(), "{feature:?}");
                assert!(
                    Search::new(title).matches(group, title, feature.help(), feature.search_name()),
                    "{feature:?}"
                );
            }
        }
    }
}
