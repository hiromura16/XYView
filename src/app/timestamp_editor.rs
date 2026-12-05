use super::*;
use crate::file_ops::times::{self, Base, Changed, Preview};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Reference {
    #[default]
    Modified,
    Created,
    Capture,
    Exact,
}

impl Reference {
    fn label(self) -> &'static str {
        match self {
            Self::Modified => "現在の更新日時",
            Self::Created => "ファイルの作成日時",
            Self::Capture => "画像の撮影日時",
            Self::Exact => "日時を入力",
        }
    }
}

enum Event {
    Preview(std::io::Result<Preview>),
    Applied(Changed),
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    paths: Vec<PathBuf>,
    reference: Reference,
    exact: String,
    minutes: i32,
    pending: Option<Receiver<Event>>,
    preview: Option<Preview>,
    result: Option<Changed>,
    error: Option<String>,
}

impl Panel {
    fn launch(&mut self, ctx: &Context, job: impl FnOnce() -> Event + Send + 'static) {
        let (send, receive) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.pending = Some(receive);
        self.error = None;
        self.result = None;
        std::thread::spawn(move || {
            let _ = send.send(job());
            ctx.request_repaint();
        });
    }
}

impl Browser {
    pub(super) fn open_timestamp_editor(&mut self) {
        let panel = &mut self.timestamp_editor;
        if panel.pending.is_none() {
            panel.preview = None;
            panel.result = None;
            panel.error = None;
            self.timestamp_editor.paths = self.selected_paths();
        }
        self.timestamp_editor.open = true;
    }

    pub(super) fn timestamp_editor_updates(&mut self, ctx: &Context) {
        let panel = &mut self.timestamp_editor;
        let Some(pending) = &panel.pending else {
            return;
        };
        let event = match pending.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        panel.pending = None;
        match event {
            Some(Event::Preview(Ok(preview))) => panel.preview = Some(preview),
            Some(Event::Preview(Err(error))) => panel.error = Some(error.to_string()),
            Some(Event::Applied(result)) => {
                let refresh =
                    result.count > 0 && self.viewer.is_none() && self.comparison.is_none();
                panel.result = Some(result);
                if refresh {
                    self.refresh(ctx);
                }
            }
            None => panel.error = Some("ファイルの日時を処理できませんでした".into()),
        }
    }

    pub(super) fn timestamp_editor_ui(&mut self, ctx: &Context) {
        if !self.timestamp_editor.open || !self.enabled(Feature::FileTimestamps) {
            return;
        }
        let sidecars = self.enabled(Feature::SidecarInfo);
        let ready = self.file_action_ready();
        let panel = &mut self.timestamp_editor;
        let mut open = true;
        let mut plan = false;
        let mut apply = false;
        let mut edit = false;
        let mut help = false;
        egui::Window::new("ファイルの更新日時を変更")
            .default_width(535.0)
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(error) = &panel.error {
                    ui.label(RichText::new(error).color(accent_color()));
                }
                if panel.pending.is_some() {
                    ui.spinner();
                } else if let Some(result) = &panel.result {
                    ui.label(format!("{}件の更新日時を変更しました", result.count));
                    show_errors(ui, &result.errors);
                } else if let Some(preview) = &panel.preview {
                    ui.label(format!(
                        "{}件を変更 · {}件は同じ日時",
                        preview.items.len(),
                        preview.unchanged
                    ));
                    egui::ScrollArea::vertical().max_height(290.0).show_rows(
                        ui,
                        43.0,
                        preview.items.len(),
                        |ui, rows| {
                            for item in &preview.items[rows] {
                                let name =
                                    item.path.file_name().unwrap_or_default().to_string_lossy();
                                ui.add(egui::Label::new(name).truncate())
                                    .on_hover_text(item.path.display().to_string());
                                ui.weak(format!("{} → {}", item.before, item.after));
                            }
                        },
                    );
                    show_errors(ui, &preview.errors);
                    ui.horizontal(|ui| {
                        edit = ui.button("設定に戻る").clicked();
                        apply = ui
                            .add_enabled(
                                ready && !preview.items.is_empty(),
                                egui::Button::new("更新日時を変更"),
                            )
                            .clicked();
                    });
                } else {
                    egui::ComboBox::from_label("基準")
                        .selected_text(panel.reference.label())
                        .show_ui(ui, |ui| {
                            for reference in [
                                Reference::Modified,
                                Reference::Created,
                                Reference::Capture,
                                Reference::Exact,
                            ] {
                                ui.selectable_value(
                                    &mut panel.reference,
                                    reference,
                                    reference.label(),
                                );
                            }
                        });
                    if panel.reference == Reference::Exact {
                        let input = ui.add(
                            egui::TextEdit::singleline(&mut panel.exact)
                                .hint_text("YYYY-MM-DD hh:mm:ss"),
                        );
                        self.keyboard_editing |= input.has_focus();
                        ui.weak("Windowsのローカル時刻。末尾に +09:00 や Z を指定できます。");
                    }
                    ui.horizontal(|ui| {
                        ui.label("基準からのずれ");
                        ui.add(egui::DragValue::new(&mut panel.minutes).suffix(" 分"));
                    });
                    plan = ui
                        .add_enabled(
                            ready && !panel.paths.is_empty(),
                            egui::Button::new("変更前後を確認"),
                        )
                        .clicked();
                }
                help = ui.button("ヘルプ").clicked();
            });
        panel.open = open;
        if edit {
            panel.preview = None;
        }
        if plan {
            let base = match panel.reference {
                Reference::Modified => Base::Modified,
                Reference::Created => Base::Created,
                Reference::Capture => Base::Capture { sidecars },
                Reference::Exact => Base::Exact(panel.exact.clone()),
            };
            let paths = panel.paths.clone();
            let minutes = panel.minutes;
            panel.launch(ctx, move || {
                Event::Preview(times::prepare(paths, base, minutes))
            });
        }
        if apply && let Some(preview) = panel.preview.take() {
            panel.launch(ctx, move || Event::Applied(times::apply(preview.items)));
        }
        if help {
            self.open_help_topic(Feature::FileTimestamps.label());
        }
    }
}

fn show_errors(ui: &mut Ui, failures: &[(PathBuf, String)]) {
    if !failures.is_empty() {
        ui.collapsing(
            format!("{}件を処理できません", failures.len()),
            |ui| {
                egui::ScrollArea::vertical().max_height(135.0).show_rows(
                    ui,
                    24.0,
                    failures.len(),
                    |ui, rows| {
                        for (path, error) in &failures[rows] {
                            let message = format!("{}　{error}", path.display());
                            ui.add(egui::Label::new(message.as_str()).truncate())
                                .on_hover_text(message);
                        }
                    },
                );
            },
        );
    }
}
