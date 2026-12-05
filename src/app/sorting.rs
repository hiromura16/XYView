use super::*;
use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::mpsc;
use std::time::SystemTime;

#[derive(Clone, Copy, Eq, PartialEq)]
struct RequestKey {
    folder: u64,
    count: usize,
    field: SortBy,
    group: GroupBy,
}

impl RequestKey {
    fn same_group(self, other: Self) -> bool {
        self.folder == other.folder && self.count == other.count && self.group == other.group
    }
}

type GroupValues = Arc<[Option<String>]>;

struct Row {
    id: usize,
    path: Arc<Path>,
    mark: u8,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Value {
    Number(u64),
    Time(SystemTime),
    Text(String),
}

struct Request {
    key: RequestKey,
    rows: Vec<Row>,
    cancelled: Arc<AtomicBool>,
    groups: Option<GroupValues>,
}

struct ResultOrder {
    key: RequestKey,
    cancelled: Arc<AtomicBool>,
    ascending: Vec<usize>,
    descending: Vec<usize>,
    groups: Option<GroupValues>,
    warning: Option<String>,
}

#[derive(Default)]
pub(super) struct Sorting {
    worker: Option<(mpsc::Sender<Request>, mpsc::Receiver<ResultOrder>)>,
    pending: Option<(RequestKey, Arc<AtomicBool>)>,
    result: Option<ResultOrder>,
    group_result: Option<(RequestKey, GroupValues)>,
}

impl Sorting {
    pub fn clear(&mut self) {
        self.clear_order();
        self.group_result = None;
    }

    fn clear_order(&mut self) {
        if let Some((_, token)) = self.pending.take() {
            token.store(true, AtomicOrdering::Relaxed);
        }
        self.result = None;
    }

    fn groups(&self, expected: RequestKey) -> Option<&GroupValues> {
        self.group_result
            .as_ref()
            .filter(|(key, _)| key.same_group(expected))
            .map(|(_, groups)| groups)
    }

    fn take_result(&mut self) -> bool {
        let Some((_, results)) = &self.worker else {
            return false;
        };
        let mut accepted = false;
        for result in results.try_iter() {
            if self.pending.as_ref().is_some_and(|(key, token)| {
                *key == result.key && Arc::ptr_eq(token, &result.cancelled)
            }) {
                self.pending = None;
                if let Some(groups) = &result.groups {
                    self.group_result = Some((result.key, Arc::clone(groups)));
                }
                self.result = Some(result);
                accepted = true;
            }
        }
        accepted
    }
}

impl Browser {
    fn ordering_key(&self) -> RequestKey {
        RequestKey {
            folder: self.folder_ticket,
            count: self.photos.len(),
            field: self.sort_choice().0,
            group: self.group_choice(),
        }
    }

    pub(super) fn sort_choice(&self) -> (SortBy, bool) {
        let collection = self.collection_open();
        let default = if collection {
            SortBy::Discovery
        } else {
            SortBy::Name
        };
        if !self.enabled(Feature::Sort) {
            return (default, false);
        }
        let (field, descending) = if collection {
            (self.list_sort, self.list_sort_descending)
        } else {
            (self.settings.sort, self.settings.sort_descending)
        };
        if field
            .feature()
            .is_some_and(|feature| !self.enabled(feature))
        {
            (default, false)
        } else if field == SortBy::ReverseName {
            (SortBy::Name, true)
        } else {
            (field, descending)
        }
    }

    pub(super) fn current_background_order(
        &self,
        field: SortBy,
        descending: bool,
    ) -> Option<&[usize]> {
        let expected = self.ordering_key();
        if field != expected.field || !field.background() {
            return None;
        }
        let result = self.sorting.result.as_ref().filter(|result| {
            result.key.folder == expected.folder
                && result.key.count == expected.count
                && result.key.field == expected.field
        })?;
        Some(if descending {
            &result.descending
        } else {
            &result.ascending
        })
    }

    pub(super) fn extension_order_pending(&self) -> bool {
        let (field, descending) = self.sort_choice();
        field == SortBy::Extension && self.current_background_order(field, descending).is_none()
    }

    pub(super) fn background_order_pending(&self) -> bool {
        let (field, descending) = self.sort_choice();
        field.background() && self.current_background_order(field, descending).is_none()
            || self.group_choice() != GroupBy::None && self.group_keys().is_none()
    }

    pub(super) fn group_keys(&self) -> Option<&[Option<String>]> {
        let expected = self.ordering_key();
        self.sorting.groups(expected).map(AsRef::as_ref)
    }

    pub(super) fn sort_picker(&mut self, ui: &mut Ui) -> bool {
        if !self.enabled(Feature::Sort) {
            return false;
        }
        let (mut field, mut descending) = self.sort_choice();
        let initial = (field, descending);
        egui::ComboBox::from_id_salt("sort_photos")
            .selected_text(format!(
                "{} {}",
                field.label(),
                if descending { "↓" } else { "↑" }
            ))
            .show_ui(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut descending, false, "昇順 ↑");
                    ui.selectable_value(&mut descending, true, "降順 ↓");
                });
                ui.separator();
                for choice in SortBy::ALL {
                    if choice.feature().is_none_or(|feature| self.enabled(feature)) {
                        ui.selectable_value(&mut field, choice, choice.label());
                    }
                }
            });
        if field.background()
            && self.current_background_order(field, descending).is_none()
            && !self.photos.is_empty()
        {
            ui.spinner()
                .on_hover_text("並べ替えに必要な情報を読み込み中");
        }
        if let Some(warning) = self
            .sorting
            .result
            .as_ref()
            .filter(|result| result.key == self.ordering_key())
            .and_then(|result| result.warning.as_deref())
        {
            ui.label(RichText::new("撮影情報を読み込めない項目があります").color(accent_color()))
                .on_hover_text(warning);
        }
        if initial == (field, descending) {
            return false;
        }
        if self.collection_open() {
            self.list_sort = field;
            self.list_sort_descending = descending;
        } else {
            self.settings.sort = field;
            self.settings.sort_descending = descending;
            self.persist();
        }
        ui.ctx().request_repaint();
        true
    }

    pub(super) fn update_sort(&mut self, ctx: &Context) {
        let expected = self.ordering_key();
        let field = expected.field;
        if self.sorting.take_result() && (field.background() || expected.group != GroupBy::None) {
            self.sort_and_filter();
            self.sort_open_viewer();
        }
        let groups = self.sorting.groups(expected).cloned();
        let needed = field.background() || (expected.group != GroupBy::None && groups.is_none());
        if !needed || self.photos.is_empty() || self.changes.is_some() {
            if self.sorting.pending.is_some() {
                self.sorting.clear_order();
            }
            return;
        }
        if self
            .sorting
            .result
            .as_ref()
            .is_some_and(|result| result.key == expected)
            || self
                .sorting
                .pending
                .as_ref()
                .is_some_and(|(key, _)| *key == expected)
        {
            return;
        }
        self.sorting.clear_order();
        let make = |id| {
            let photo: &Photo = &self.photos[id];
            let mark = if field.feature() == Some(Feature::SortMarks) {
                self.library
                    .marks(&photo.path)
                    .map_or(0, |mark| match field {
                        SortBy::Rating => mark.stars,
                        SortBy::Color => mark.color,
                        _ => u8::from(mark.checked),
                    })
            } else {
                0
            };
            Row {
                id,
                path: photo.path.clone(),
                mark,
            }
        };
        let rows = if let Some(orders) = self
            .orders
            .as_ref()
            .filter(|orders| orders.names.len() == expected.count)
        {
            orders.names.iter().copied().map(make).collect()
        } else {
            (0..expected.count).map(make).collect()
        };
        let (worker, _) = self.sorting.worker.get_or_insert_with(|| worker(ctx));
        let cancelled = Arc::new(AtomicBool::new(false));
        self.sorting.pending = Some((expected, cancelled.clone()));
        let _ = worker.send(Request {
            key: expected,
            rows,
            cancelled,
            groups,
        });
    }

    pub(super) fn invalidate_mark_sort(&mut self) {
        if self.sort_choice().0.feature() == Some(Feature::SortMarks) {
            self.sorting.clear_order();
        }
    }
}

fn worker(ctx: &Context) -> (mpsc::Sender<Request>, mpsc::Receiver<ResultOrder>) {
    let ctx = ctx.clone();
    let (send, jobs) = mpsc::channel();
    let (ordered, receive) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(job) = jobs.recv() {
            let request = jobs.try_iter().last().unwrap_or(job);
            if let Some(result) = calculate(request) {
                if ordered.send(result).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    (send, receive)
}

fn calculate(request: Request) -> Option<ResultOrder> {
    let Request {
        key,
        rows,
        cancelled,
        groups,
    } = request;
    let current = || !cancelled.load(AtomicOrdering::Relaxed);
    if !current() {
        return None;
    }
    let mut warning = None;
    let capture_sort = key.field.feature() == Some(Feature::SortCapture);
    let new_group = groups.is_none() && key.group != GroupBy::None;
    let capture_group = new_group && key.group == GroupBy::Captured;
    let mut capture = Vec::new();
    if capture_sort || capture_group {
        capture.reserve(rows.len());
        match crate::metadata::runtime() {
            Ok(program) => {
                for batch in rows.chunks(192) {
                    if !current() {
                        return None;
                    }
                    match capture_values(&program, key.field, capture_group, batch) {
                        Ok(batch) => capture.extend(batch),
                        Err(error) => {
                            warning.get_or_insert_with(|| error.to_string());
                            capture.resize_with(capture.len() + batch.len(), CaptureValue::default);
                        }
                    }
                }
            }
            Err(error) => {
                warning = Some(error.to_string());
                capture.resize_with(rows.len(), CaptureValue::default);
            }
        }
    }
    let decoder = matches!(key.field, SortBy::Width | SortBy::Height | SortBy::Pixels)
        .then(photos::Decoder::new);
    let mut capture = capture.into_iter();
    let mut keyed = Vec::with_capacity(if key.field.background() {
        rows.len()
    } else {
        0
    });
    let mut new_groups = new_group.then(|| vec![None; key.count]);
    for (rank, row) in rows.into_iter().enumerate() {
        if !current() {
            return None;
        }
        let capture = capture.next().unwrap_or_default();
        let grouped_modified = new_group && key.group == GroupBy::Modified;
        let modified = grouped_modified.then(|| row.path.metadata().ok()).flatten();
        if let Some(groups) = &mut new_groups {
            groups[row.id] = match key.group {
                GroupBy::Captured => capture.day,
                GroupBy::Modified => modified
                    .as_ref()
                    .and_then(photos::modified_label)
                    .and_then(|value| calendar_day(&value)),
                GroupBy::Folder => row
                    .path
                    .parent()
                    .map(|path| path.to_string_lossy().into_owned()),
                GroupBy::Format => row
                    .path
                    .extension()
                    .map(|ext| ext.to_string_lossy().to_uppercase()),
                GroupBy::None => None,
            };
        }
        if key.field.background() {
            let value = if capture_sort {
                capture.value
            } else if key.field == SortBy::Modified && grouped_modified {
                modified
                    .and_then(|info| info.modified().ok())
                    .map(Value::Time)
            } else {
                row_value(key.field, &row, decoder.as_ref())
            };
            keyed.push((row.id, rank, value));
        }
    }
    let mut sorted = |descending: bool| -> Vec<usize> {
        keyed.sort_unstable_by(|a, b| {
            compare(key.field, &a.2, &b.2, descending).then(a.1.cmp(&b.1))
        });
        keyed.iter().map(|item| item.0).collect()
    };
    let ascending = sorted(false);
    let descending = if key.field == SortBy::Extension {
        // Extension order is reversed as a whole, including names within each extension.
        ascending.iter().rev().copied().collect()
    } else {
        sorted(true)
    };
    Some(ResultOrder {
        key,
        cancelled,
        ascending,
        descending,
        groups: groups.or_else(|| new_groups.map(Arc::from)),
        warning,
    })
}

fn row_value(field: SortBy, row: &Row, decoder: Option<&photos::Decoder>) -> Option<Value> {
    let path = &row.path;
    Some(match field {
        SortBy::Extension => Value::Text(crate::catalog::extension(path)),
        SortBy::NaturalName => Value::Text(path.file_name()?.to_string_lossy().to_lowercase()),
        SortBy::Folder => Value::Text(path.parent()?.to_string_lossy().to_lowercase()),
        SortBy::FileSize => Value::Number(path.metadata().ok()?.len()),
        SortBy::Modified => Value::Time(path.metadata().ok()?.modified().ok()?),
        SortBy::Created => Value::Time(path.metadata().ok()?.created().ok()?),
        SortBy::Rating | SortBy::Color | SortBy::Checked => Value::Number(u64::from(row.mark)),
        SortBy::Width | SortBy::Height | SortBy::Pixels => {
            let (width, height) = decoder?.dimensions(path)?;
            let (width, height) = (u64::from(width), u64::from(height));
            Value::Number(match field {
                SortBy::Width => width,
                SortBy::Height => height,
                _ => width * height,
            })
        }
        _ => return None,
    })
}

#[derive(Default)]
struct CaptureValue {
    value: Option<Value>,
    day: Option<String>,
}

fn calendar_day(text: &str) -> Option<String> {
    let day = text.get(..10)?;
    let bytes = day.as_bytes();
    let separator = bytes[4];
    if !matches!(separator, b'-' | b':') || bytes[7] != separator {
        return None;
    }
    let year = day.get(..4)?.parse::<u16>().ok()?;
    let month = day.get(5..7)?.parse::<u8>().ok()?;
    let day = day.get(8..)?.parse::<u8>().ok()?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    (year != 0 && (1..=12).contains(&month) && (1..=days[usize::from(month - 1)]).contains(&day))
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

fn capture_values(
    program: &Path,
    field: SortBy,
    with_day: bool,
    rows: &[Row],
) -> std::io::Result<Vec<CaptureValue>> {
    let mut tags = Vec::new();
    if field == SortBy::Captured || with_day {
        tags.extend(["-DateTimeOriginal", "-OffsetTimeOriginal"]);
    }
    match field {
        SortBy::Camera => tags.push("-Model"),
        SortBy::Iso => tags.push("-ISO"),
        _ => {}
    }
    let paths: Vec<_> = rows.iter().map(|row| row.path.to_path_buf()).collect();
    let bytes = crate::metadata::run_tool(program, &paths, &tags)?;
    let records: Vec<serde_json::Map<String, serde_json::Value>> = serde_json::from_slice(&bytes)?;
    let records: HashMap<_, _> = records
        .iter()
        .filter_map(|record| {
            Some((
                crate::metadata::source_path(record.get("SourceFile")?.as_str()?),
                record,
            ))
        })
        .collect();
    Ok(paths
        .iter()
        .map(|path| {
            let Some(record) = records.get(&crate::metadata::source_path(&path.to_string_lossy()))
            else {
                return CaptureValue::default();
            };
            let tag = |name| {
                record
                    .iter()
                    .filter(|(key, _)| key.rsplit(':').next() == Some(name))
                    .min_by_key(|(key, _)| !key.starts_with("EXIF:"))
                    .map(|(_, value)| value)
            };
            let date = tag("DateTimeOriginal").and_then(serde_json::Value::as_str);
            let value = (|| match field {
                SortBy::Captured => {
                    let date = date?;
                    #[cfg(windows)]
                    return Some(Value::Number(
                        crate::file_ops::times::date_ticks(
                            date,
                            tag("OffsetTimeOriginal").and_then(serde_json::Value::as_str),
                        )
                        .ok()?,
                    ));
                    #[cfg(not(windows))]
                    Some(Value::Text(date.to_owned()))
                }
                SortBy::Camera => Some(Value::Text(tag("Model")?.as_str()?.to_lowercase())),
                SortBy::Iso => {
                    let iso = tag("ISO")?;
                    Some(Value::Number(
                        iso.as_u64().or_else(|| iso.as_str()?.parse().ok())?,
                    ))
                }
                _ => None,
            })();
            CaptureValue {
                value,
                day: if with_day {
                    date.and_then(calendar_day)
                } else {
                    None
                },
            }
        })
        .collect())
}

fn compare(field: SortBy, a: &Option<Value>, b: &Option<Value>, descending: bool) -> Ordering {
    let order = match (a, b) {
        (None, None) => return Ordering::Equal,
        (None, Some(_)) => return Ordering::Greater,
        (Some(_), None) => return Ordering::Less,
        (Some(Value::Text(a)), Some(Value::Text(b))) if field == SortBy::NaturalName => {
            natural_order(a.as_bytes(), b.as_bytes())
        }
        (Some(a), Some(b)) => a.cmp(b),
    };
    if descending { order.reverse() } else { order }
}

pub(super) fn natural_order(mut a: &[u8], mut b: &[u8]) -> Ordering {
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let width = |text: &[u8]| {
                text.iter()
                    .position(|part| !part.is_ascii_digit())
                    .unwrap_or(text.len())
            };
            let (a_digits, a_tail) = a.split_at(width(a));
            let (b_digits, b_tail) = b.split_at(width(b));
            let trimmed = |digits: &[u8]| {
                digits
                    .iter()
                    .position(|&digit| digit != b'0')
                    .unwrap_or(digits.len())
            };
            let a_digits = &a_digits[trimmed(a_digits)..];
            let b_digits = &b_digits[trimmed(b_digits)..];
            let order = a_digits
                .len()
                .cmp(&b_digits.len())
                .then_with(|| a_digits.cmp(b_digits));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (a_tail, b_tail);
        } else {
            let order = x.cmp(&y);
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (&a[1..], &b[1..]);
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_order_is_computed_on_demand_and_preserves_the_open_photo() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("写真");
        std::fs::create_dir(&folder).unwrap();
        for (name, format) in [
            ("a.PNG", image::ImageFormat::Png),
            ("b.JPG", image::ImageFormat::Jpeg),
            ("c.jpg", image::ImageFormat::Jpeg),
            ("d.png", image::ImageFormat::Png),
        ] {
            image::RgbImage::new(12, 8)
                .save_with_format(folder.join(name), format)
                .unwrap();
        }
        let state = root.path().join("state");
        let mut app = Browser::with_state(&ctx, Some(folder.clone()), Some(state.clone()));
        let wait_for_scan = |app: &mut Browser| {
            let until = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < until {
                app.scan_updates(&ctx);
                app.update_sort(&ctx);
                std::thread::yield_now();
            }
            assert!(app.changes.is_none());
        };
        let names = |app: &Browser| {
            app.order
                .iter()
                .map(|&id| app.photos[id].name.clone())
                .collect::<Vec<_>>()
        };
        wait_for_scan(&mut app);
        assert_eq!(names(&app), ["a.PNG", "b.JPG", "c.jpg", "d.png"]);
        assert!(app.sorting.worker.is_none());
        drop(app);

        let settings = Settings {
            sort: SortBy::Extension,
            ..Settings::default()
        };
        settings.save(Some(&state)).unwrap();
        let mut app = Browser::with_state(&ctx, Some(folder.join("a.PNG")), Some(state));
        wait_for_scan(&mut app);
        assert!(app.viewer.as_ref().unwrap().follows_scan);
        app.open_photo(0);
        let until = Instant::now() + Duration::from_secs(5);
        while app
            .current_background_order(SortBy::Extension, false)
            .is_none()
            && Instant::now() < until
        {
            app.update_sort(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(names(&app), ["b.JPG", "c.jpg", "a.PNG", "d.png"]);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence, app.order);
        assert_eq!(app.photos[viewer.sequence[viewer.position]].name, "a.PNG");
        app.settings.sort_descending = true;
        app.sort_and_filter();
        assert_eq!(names(&app), ["d.png", "a.PNG", "c.jpg", "b.JPG"]);
    }

    #[test]
    fn sort_keeps_missing_files_last_and_compares_numeric_filename_runs() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, bytes) in [
            ("写真2.jpg", "a"),
            ("写真10.jpg", "aaaaa"),
            ("写真100.jpg", "aaa"),
        ] {
            std::fs::write(tmp.path().join(name), bytes).unwrap();
        }
        let names = ["写真10.jpg", "写真100.jpg", "写真2.jpg", "missing.jpg"];
        let request = |field| Request {
            key: RequestKey {
                folder: 1,
                count: names.len(),
                field,
                group: GroupBy::None,
            },
            rows: names
                .iter()
                .enumerate()
                .map(|(id, name)| Row {
                    id,
                    path: Arc::from(tmp.path().join(name)),
                    mark: 0,
                })
                .collect(),
            cancelled: Arc::new(AtomicBool::new(false)),
            groups: None,
        };
        let bytes = calculate(request(SortBy::FileSize)).unwrap();
        assert_eq!(bytes.ascending, [2, 1, 0, 3]);
        assert_eq!(bytes.descending, [0, 1, 2, 3]);
        assert_eq!(
            calculate(request(SortBy::NaturalName)).unwrap().ascending,
            [3, 2, 0, 1]
        );
    }

    #[test]
    fn capture_sort_reads_a_real_japanese_camera_path_in_a_batch() {
        let (Some(program), Some(camera)) = (
            std::env::var_os("XYVIEW_TEST_EXIFTOOL"),
            std::env::var_os("XYVIEW_TEST_EXIF_IMAGE"),
        ) else {
            return;
        };
        let missing = Arc::from(PathBuf::from(&camera).with_file_name("撮影情報がない画像.jpg"));
        let rows = [
            Row {
                id: 0,
                path: Arc::from(PathBuf::from(camera)),
                mark: 0,
            },
            Row {
                id: 1,
                path: missing,
                mark: 0,
            },
        ];
        let values = capture_values(Path::new(&program), SortBy::Captured, true, &rows).unwrap();
        assert!(values[0].value.is_some());
        assert!(values[0].day.is_some());
        assert!(values[1].value.is_none());
        assert!(values[1].day.is_none());
    }
}
