use super::*;
use std::io;
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct FileLists {
    writing: Option<Receiver<io::Result<usize>>>,
    result: Option<io::Result<usize>>,
}

impl Browser {
    pub(super) fn file_list_commands(&mut self, ui: &mut Ui) {
        if self.enabled(Feature::OpenFileList) && ui.button("ファイル一覧を開く…").clicked()
        {
            self.choose_file_list(ui.ctx());
            ui.close();
        }
        if self.enabled(Feature::SaveFileList)
            && ui
                .add_enabled(
                    !self.order.is_empty() && self.file_lists.writing.is_none(),
                    egui::Button::new("ファイル一覧を書き出す…"),
                )
                .clicked()
        {
            let mut picker = rfd::FileDialog::new()
                .set_title("表示中のファイル一覧を書き出す")
                .add_filter("プレイリスト", &["m3u8"])
                .add_filter("テキスト", &["txt"])
                .set_file_name("写真一覧.m3u8");
            if let Some(folder) = &self.folder {
                picker = picker.set_directory(folder);
            }
            if let Some(destination) = picker.save_file() {
                let items: Vec<_> = self
                    .order
                    .iter()
                    .copied()
                    .filter(|index| self.selected.is_empty() || self.selected.contains(index))
                    .map(|index| Arc::clone(&self.photos[index].path))
                    .collect();
                let (sender, receiver) = mpsc::sync_channel(1);
                self.file_lists.writing = Some(receiver);
                self.file_lists.result = None;
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = sender.send(crate::file_list::write(&destination, &items));
                    ctx.request_repaint();
                });
            }
            ui.close();
        }
    }

    pub(super) fn choose_file_list(&mut self, ctx: &Context) {
        let mut picker = rfd::FileDialog::new()
            .set_title("ファイル一覧を開く")
            .add_filter("ファイル一覧", &["m3u8", "m3u", "txt"]);
        if let Some(folder) = &self.folder {
            picker = picker.set_directory(folder);
        }
        if let Some(list) = picker.pick_file() {
            self.open(list, ctx);
        }
    }

    pub(super) fn file_lists_ui(&mut self, ctx: &Context) {
        if let Some(worker) = &self.file_lists.writing {
            let result = match worker.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => {
                    Some(Err(io::Error::other("書き出しが中断されました")))
                }
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.file_lists.writing = None;
                self.file_lists.result = Some(result);
            }
        }
        if self.file_lists.writing.is_none() && self.file_lists.result.is_none() {
            return;
        }
        let mut open = true;
        egui::Window::new("ファイル一覧の書き出し")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| match &self.file_lists.result {
                Some(Ok(count)) => {
                    ui.label(format!("{count} 件のファイルのパスを保存しました。"));
                }
                Some(Err(error)) => {
                    ui.label(RichText::new(error.to_string()).color(accent_color()));
                }
                None => {
                    ui.spinner();
                }
            });
        if !open {
            self.file_lists.result = None;
        }
    }
}
