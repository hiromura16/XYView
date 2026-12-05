use super::*;
use crate::file_ops::{HistoryBatch, HistoryItem, HistorySnapshot};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Filter {
    start: String,
    end: String,
    min_kib: String,
    max_kib: String,
    session: Option<String>,
}

pub(super) struct AppliedFilter<'a> {
    start: Option<&'a str>,
    end: Option<&'a str>,
    min_bytes: Option<u64>,
    max_bytes: Option<u64>,
    session: Option<&'a str>,
}

impl Filter {
    #[cfg(feature = "qa")]
    pub fn set_verification_values(&mut self) {
        self.start = "2026-01-01".into();
        self.end = "2026-12-31".into();
        self.min_kib = "40".into();
        self.max_kib = "120".into();
        self.session = Some("sample-project".into());
    }

    pub fn edit(
        &mut self,
        ui: &mut Ui,
        history: &HistorySnapshot,
        ranges: bool,
        sessions: bool,
    ) -> bool {
        if !ranges && !sessions {
            return false;
        }
        let mut editing = false;
        let active = ranges
            && !(self.start.is_empty()
                && self.end.is_empty()
                && self.min_kib.is_empty()
                && self.max_kib.is_empty())
            || sessions && self.session.is_some();
        let title = if active {
            "期間・容量・レビュー案件　絞り込み中"
        } else {
            "期間・容量・レビュー案件"
        };
        egui::CollapsingHeader::new(title)
            .id_salt("quarantine-filters")
            .default_open(active)
            .show(ui, |ui| {
                if ranges {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("期間");
                        editing |= ui
                            .add(
                                egui::TextEdit::singleline(&mut self.start)
                                    .hint_text("開始 YYYY-MM-DD")
                                    .desired_width(128.0),
                            )
                            .has_focus();
                        editing |= ui
                            .add(
                                egui::TextEdit::singleline(&mut self.end)
                                    .hint_text("終了 YYYY-MM-DD")
                                    .desired_width(128.0),
                            )
                            .has_focus();
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("1ファイルの容量（KiB）");
                        editing |= ui
                            .add(
                                egui::TextEdit::singleline(&mut self.min_kib)
                                    .hint_text("最小")
                                    .desired_width(74.0),
                            )
                            .has_focus();
                        editing |= ui
                            .add(
                                egui::TextEdit::singleline(&mut self.max_kib)
                                    .hint_text("最大")
                                    .desired_width(74.0),
                            )
                            .has_focus();
                    });
                }
                if sessions {
                    let names: BTreeMap<_, _> = history
                        .batches
                        .iter()
                        .filter_map(|batch| {
                            batch
                                .quarantine_session
                                .as_ref()
                                .map(|session| (session.id.as_str(), session.name.as_str()))
                        })
                        .collect();
                    let label = match self.session.as_deref() {
                        Some("") => "案件の記録なし",
                        Some(id) => names.get(id).copied().unwrap_or("保存中の案件指定"),
                        None => "すべての案件",
                    }
                    .to_owned();
                    egui::ComboBox::from_id_salt("quarantine-review-session")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.session, None, "すべての案件");
                            ui.selectable_value(
                                &mut self.session,
                                Some(String::new()),
                                "案件の記録なし",
                            );
                            for (id, name) in names {
                                ui.selectable_value(&mut self.session, Some(id.to_owned()), name);
                            }
                        });
                }
                if ui.small_button("期間・容量・案件をリセット").clicked() {
                    *self = Self::default();
                }
            });
        editing
    }

    pub fn applied(&self, ranges: bool, sessions: bool) -> Result<AppliedFilter<'_>, &'static str> {
        let start = if ranges { date(&self.start)? } else { None };
        let end = if ranges { date(&self.end)? } else { None };
        let min_bytes = if ranges {
            capacity(&self.min_kib)?
        } else {
            None
        };
        let max_bytes = if ranges {
            capacity(&self.max_kib)?
        } else {
            None
        };
        if start.zip(end).is_some_and(|(low, high)| low > high) {
            return Err("終了日は開始日以降を指定してください");
        }
        if min_bytes
            .zip(max_bytes)
            .is_some_and(|(low, high)| low > high)
        {
            return Err("最大容量は最小容量以上を指定してください");
        }
        Ok(AppliedFilter {
            start,
            end,
            min_bytes,
            max_bytes,
            session: if sessions {
                self.session.as_deref()
            } else {
                None
            },
        })
    }
}

impl AppliedFilter<'_> {
    pub fn uses_capacity(&self) -> bool {
        self.min_bytes.is_some() || self.max_bytes.is_some()
    }

    pub fn batch(&self, batch: &HistoryBatch) -> bool {
        if (self.start.is_some() || self.end.is_some())
            && !batch
                .date
                .as_deref()
                .and_then(|date| date.get(..10))
                .is_some_and(|date| {
                    self.start.is_none_or(|start| start <= date)
                        && self.end.is_none_or(|end| date <= end)
                })
        {
            return false;
        }
        if !self
            .session
            .is_none_or(|wanted| match &batch.quarantine_session {
                Some(session) => session.id == wanted,
                None => wanted.is_empty(),
            })
        {
            return false;
        }
        !self.uses_capacity() || batch.items.iter().any(|item| self.item(item))
    }

    pub fn item(&self, item: &HistoryItem) -> bool {
        !self.uses_capacity()
            || item.bytes().is_some_and(|bytes| {
                self.min_bytes.is_none_or(|minimum| minimum <= bytes)
                    && self.max_bytes.is_none_or(|maximum| bytes <= maximum)
            })
    }
}

fn date(text: &str) -> Result<Option<&str>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bytes = text.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || crate::file_ops::times::date_ticks(&format!("{text} 00:00:00Z"), None).is_err()
    {
        return Err("期間は YYYY-MM-DD の形式で入力してください");
    }
    Ok(Some(text))
}

fn capacity(text: &str) -> Result<Option<u64>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<u64>()
        .ok()
        .and_then(|kib| kib.checked_mul(1024))
        .map(Some)
        .ok_or("容量には KiB 単位の整数を入力してください")
}

pub(super) fn history_size(bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) if bytes >= 1_048_576 => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
        Some(bytes) if bytes >= 1024 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        Some(bytes) => format!("{bytes} B"),
        None => "容量不明".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_ops::{self, Options, QuarantineSession, Request};
    use std::fs;

    #[test]
    fn restores_only_the_selected_files_from_a_filtered_quarantine_history() {
        let sandbox = tempfile::tempdir().unwrap();
        let state = sandbox.path().join("state");
        let originals = sandbox.path().join("photos");
        let alternate = sandbox.path().join("restore");
        fs::create_dir(&originals).unwrap();
        fs::create_dir(&alternate).unwrap();
        let jpeg = originals.join("写真.jpg");
        let sidecar = originals.join("写真.xmp");
        let raw = originals.join("写真.ARW");
        let unrelated = originals.join("別の写真.jpg");
        for (file, kib) in [(&jpeg, 40), (&sidecar, 120), (&raw, 121), (&unrelated, 60)] {
            fs::write(file, vec![1u8; kib * 1024]).unwrap();
        }
        let named = QuarantineSession {
            id: "invoice-project".into(),
            name: "納品確認".into(),
        };
        let run = |request| file_ops::execute(&state, request, Options::default());
        for (sources, session) in [
            (
                vec![jpeg.clone(), sidecar.clone(), raw.clone()],
                Some(named.clone()),
            ),
            (vec![unrelated.clone()], None),
        ] {
            let report = run(Request::Quarantine {
                sources,
                root: state.clone(),
                reason: "再選別".into(),
                session,
            });
            assert!(report.error.is_none(), "{:?}", report.error);
        }

        let history_path = state.join("file-history.json");
        let mut stored: serde_json::Value =
            serde_json::from_slice(&fs::read(&history_path).unwrap()).unwrap();
        stored["started"][0]["date"] = "2026-03-01 17:45:00".into();
        stored["started"][1]["date"] = "2026-04-01 10:30:00".into();
        stored["batches"][0][1]
            .as_object_mut()
            .unwrap()
            .remove("bytes");
        fs::write(&history_path, serde_json::to_vec(&stored).unwrap()).unwrap();

        let history = file_ops::inspect_history(&state).unwrap();
        let filter = Filter {
            start: "2026-03-01".into(),
            end: "2026-03-01".into(),
            min_kib: "40".into(),
            max_kib: "120".into(),
            session: Some(named.id),
        };
        assert!(
            filter
                .applied(false, false)
                .unwrap()
                .batch(&history.batches[0])
        );
        let filter = filter.applied(true, true).unwrap();
        let batch = history
            .batches
            .iter()
            .find(|batch| filter.batch(batch))
            .unwrap();
        assert_eq!(batch.quarantine_session.as_ref().unwrap().name, "納品確認");
        assert_eq!(batch.quarantine_reason.as_deref(), Some("再選別"));
        assert!(!filter.batch(&history.batches[0]));
        let choices: Vec<_> = batch
            .items
            .iter()
            .filter(|item| filter.item(item))
            .cloned()
            .collect();
        assert_eq!(choices.len(), 2);
        assert!(
            choices
                .iter()
                .any(|item| item.source() == sidecar && item.bytes() == Some(122_880))
        );

        fs::write(&jpeg, b"already here").unwrap();
        let failed = run(Request::RestoreQuarantineSelection {
            items: choices.clone(),
            alternate_folder: None,
        });
        assert!(failed.error.is_some());
        assert_eq!(fs::read(&jpeg).unwrap(), b"already here");
        assert!(!sidecar.exists());
        assert!(choices.iter().all(|item| item.destination().is_file()));

        let restored = run(Request::RestoreQuarantineSelection {
            items: choices,
            alternate_folder: Some(alternate.clone()),
        });
        assert!(restored.error.is_none(), "{:?}", restored.error);
        assert_eq!(
            fs::metadata(alternate.join("写真.jpg")).unwrap().len(),
            40 * 1024
        );
        assert_eq!(
            fs::metadata(alternate.join("写真.xmp")).unwrap().len(),
            120 * 1024
        );
        assert!(!raw.exists() && !unrelated.exists());
        let remaining = file_ops::inspect_history(&state).unwrap();
        assert_eq!(remaining.batches.len(), 2);
        assert!(remaining.batches.iter().all(|batch| batch.items.len() == 1));
    }
}
