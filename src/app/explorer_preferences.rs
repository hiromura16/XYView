use super::*;
use crate::explorer_menu::{Integration, Status, Target};

const TARGETS: [Target; 2] = [Target::Files, Target::Folders];

struct Outcome {
    statuses: Result<[Status; 2], String>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Panel {
    outcome: Option<Outcome>,
    worker: Option<Receiver<Outcome>>,
}

impl Panel {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: Option<&Path>,
        profile: Option<&str>,
        portable: bool,
    ) {
        if let Some(worker) = &self.worker {
            match worker.try_recv() {
                Ok(outcome) => {
                    self.outcome = Some(outcome);
                    self.worker = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.outcome = Some(Outcome {
                        statuses: Err("Explorerの登録を確認できません".into()),
                        error: None,
                    });
                    self.worker = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        ui.strong("Explorerの右クリックメニュー");
        ui.label(RichText::new("このユーザーのExplorerに追加します。Windows 11では「その他のオプションを確認」から開きます。").color(muted_text()));
        let mut request = None;
        let mut reload = false;
        if let Some(outcome) = &self.outcome {
            if let Some(error) = &outcome.error {
                ui.colored_label(accent_color(), error);
            }
            match &outcome.statuses {
                Ok(statuses) => {
                    ui.add_enabled_ui(self.worker.is_none(), |ui| {
                        for (target, status) in TARGETS.into_iter().zip(statuses.iter().copied()) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(target.label());
                                match status {
                                    Status::Installed => {
                                        ui.label(RichText::new("登録済み").color(muted_text()));
                                    }
                                    Status::Disabled => {
                                        if ui.small_button("登録").clicked() {
                                            request = Some((target, true));
                                        }
                                    }
                                    Status::NeedsUpdate => {
                                        if ui.small_button("現在のXYViewに更新").clicked() {
                                            request = Some((target, true));
                                        }
                                    }
                                }
                                if status != Status::Disabled
                                    && ui.small_button("登録解除").clicked()
                                {
                                    request = Some((target, false));
                                }
                            });
                        }
                    });
                }
                Err(error) => {
                    ui.colored_label(accent_color(), error);
                    reload = ui
                        .add_enabled(self.worker.is_none(), egui::Button::new("状態を再確認"))
                        .clicked();
                }
            }
        }
        if self.worker.is_some() {
            ui.spinner();
        } else if self.outcome.is_none() || request.is_some() || reload {
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            self.worker = Some(receive);
            let ctx = ui.ctx().clone();
            let state = state.map(Path::to_owned);
            let profile = profile.map(str::to_owned);
            std::thread::spawn(move || {
                let outcome =
                    match Integration::current(state.as_deref(), profile.as_deref(), portable) {
                        Ok(integration) => {
                            let error = request
                                .and_then(|(target, enable)| integration.set(target, enable).err())
                                .map(|error| {
                                    format!("Explorerのメニューを更新できません ({error})")
                                });
                            let statuses = integration
                                .status(Target::Files)
                                .and_then(|files| {
                                    integration
                                        .status(Target::Folders)
                                        .map(|folders| [files, folders])
                                })
                                .map_err(|error| {
                                    format!("Explorerの登録を確認できません ({error})")
                                });
                            Outcome { statuses, error }
                        }
                        Err(error) => Outcome {
                            statuses: Err(format!("XYViewの場所を取得できません ({error})")),
                            error: None,
                        },
                    };
                let _ = send.send(outcome);
                ctx.request_repaint();
            });
        }
    }
}
