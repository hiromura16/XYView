use super::*;
use crate::generation::{self, Details};
use std::sync::mpsc;

type Data = [Result<Details, String>; 2];

pub(super) struct Lookup {
    names: [String; 2],
    incoming: Receiver<Data>,
    result: Option<Data>,
    closed: bool,
    changed_only: bool,
}

impl Lookup {
    #[cfg(feature = "qa")]
    pub(super) fn differences_ready(&self) -> bool {
        if let Some([Ok(left), Ok(right)]) = &self.result {
            return left.settings.get("シード").is_some()
                && left.settings.get("シード") == right.settings.get("シード")
                && left.settings.get("ステップ") != right.settings.get("ステップ");
        }
        false
    }

    pub(super) fn start(paths: [Arc<Path>; 2], xmp: bool, json: bool, ctx: Context) -> Self {
        let names = paths.each_ref().map(|path| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        let (send, incoming) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let data = paths.map(|path| {
                generation::read(&path, xmp, json)
                    .map(|metadata| Details::from_metadata(&metadata))
                    .map_err(|error| error.to_string())
            });
            let _ = send.send(data);
            ctx.request_repaint();
        });
        Self {
            names,
            incoming,
            result: None,
            closed: false,
            changed_only: true,
        }
    }

    pub(super) fn ui(&mut self, ctx: &Context) -> bool {
        if self.result.is_none() && !self.closed {
            match self.incoming.try_recv() {
                Ok(data) => self.result = Some(data),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.closed = true,
            }
        }
        let mut open = true;
        egui::Window::new("生成条件を比較")
            .open(&mut open)
            .default_width(640.0)
            .show(ctx, |ui| {
                ui.checkbox(&mut self.changed_only, "差のある項目だけ");
                let Some([left, right]) = &self.result else {
                    if self.closed {
                        ui.label("生成条件の読み込みが中断されました");
                    } else {
                        ui.spinner();
                    }
                    return;
                };
                let settings = |data: &Result<Details, String>| {
                    data.as_ref().map_or(0, |data| data.settings.len())
                };
                if settings(left) == 0 && settings(right) == 0 {
                    ui.label("比較できる生成条件が見つかりません");
                }
                for (file, data) in self.names.iter().zip([left, right]) {
                    if let Err(error) = data {
                        ui.label(RichText::new(format!("{file} · {error}")).color(accent_color()));
                    }
                }
                let keys: BTreeSet<_> = [left, right]
                    .into_iter()
                    .filter_map(|data| data.as_ref().ok())
                    .flat_map(|data| data.settings.keys())
                    .collect();
                let mut differences = 0;
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        egui::Grid::new("generation-conditions")
                            .num_columns(3)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("項目");
                                ui.add(egui::Label::new(&self.names[0]).truncate());
                                ui.add(egui::Label::new(&self.names[1]).truncate());
                                ui.end_row();
                                for field in keys {
                                    let left = left
                                        .as_ref()
                                        .ok()
                                        .and_then(|data| data.settings.get(field));
                                    let right = right
                                        .as_ref()
                                        .ok()
                                        .and_then(|data| data.settings.get(field));
                                    let changed = left != right;
                                    differences += usize::from(changed);
                                    if self.changed_only && !changed {
                                        continue;
                                    }
                                    ui.label(field);
                                    for values in [left, right] {
                                        let text = values.map_or_else(
                                            || "—".into(),
                                            |values| values.join(" / "),
                                        );
                                        let color =
                                            if changed { accent_color() } else { text_ink() };
                                        ui.add(
                                            egui::Label::new(RichText::new(&text).color(color))
                                                .truncate(),
                                        )
                                        .on_hover_text(text);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                if settings(left) + settings(right) > 0 && differences == 0 {
                    ui.label("読み取れた設定は同じです");
                }
                if let (Ok(left), Ok(right)) = (left, right)
                    && !left.prompts.is_empty()
                    && left.prompts == right.prompts
                {
                    ui.label("保存されているプロンプトは同じです");
                }
            });
        open
    }
}
