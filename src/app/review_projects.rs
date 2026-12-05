use super::*;
use crate::settings::{ReviewMark, save_at};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader};
use std::sync::mpsc;
use std::thread::JoinHandle;

const CHECKPOINT_DELAY: Duration = Duration::from_millis(450);
const DEFAULT_GROUP: &str = "保留";

#[derive(Clone, Deserialize, Serialize)]
struct Checkpoint {
    name: String,
    cursor: usize,
    decisions: std::collections::BTreeMap<usize, Decision>,
    compare: [Option<usize>; 2],
    group: String,
    #[serde(default)]
    groups: BTreeSet<String>,
}

#[derive(Clone, Deserialize, Serialize)]
enum Decision {
    Keep,
    Hold(String),
    Removed,
}

struct Project {
    directory: PathBuf,
    _lock: File,
    paths: Vec<PathBuf>,
    checkpoint: Arc<Checkpoint>,
    positions: HashMap<usize, usize>,
    ids: Vec<Option<usize>>,
    dirty_at: Option<Instant>,
    writer: Option<JoinHandle<io::Result<()>>>,
}

impl Project {
    fn changed(&mut self) {
        self.dirty_at = Some(Instant::now() + CHECKPOINT_DELAY);
    }

    fn checkpoint_mut(&mut self) -> &mut Checkpoint {
        self.changed();
        Arc::make_mut(&mut self.checkpoint)
    }

    fn finish_writer(&mut self) -> io::Result<()> {
        if let Some(writer) = self.writer.take() {
            let result = writer
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("案件を保存できませんでした")));
            if result.is_err() {
                self.changed();
            }
            result?;
        }
        Ok(())
    }

    fn tick(&mut self, ctx: &Context) -> io::Result<()> {
        if self.writer.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Err(error) = self.finish_writer() {
                ctx.request_repaint_after(CHECKPOINT_DELAY);
                return Err(error);
            }
        }
        if let Some(due) = self.dirty_at {
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(wait);
            } else if self.writer.is_none() {
                let checkpoint = Arc::clone(&self.checkpoint);
                let path = self.directory.join("state.json");
                let ctx = ctx.clone();
                self.writer = Some(std::thread::spawn(move || {
                    let result = save_at(&path, checkpoint.as_ref());
                    ctx.request_repaint();
                    result
                }));
                self.dirty_at = None;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self.finish_writer();
        if self.dirty_at.is_some() {
            save_at(&self.directory.join("state.json"), self.checkpoint.as_ref())?;
            self.dirty_at = None;
        }
        Ok(())
    }

    fn update_cursor(&mut self, index: usize) {
        if let Some(&position) = self.positions.get(&index)
            && self.checkpoint.cursor != position
        {
            self.checkpoint_mut().cursor = position;
        }
    }

    fn index_at(&self, position: usize) -> Option<usize> {
        self.ids.get(position).copied().flatten()
    }

    fn set_group(&mut self, group: String) {
        let checkpoint = self.checkpoint_mut();
        checkpoint.groups.insert(group.clone());
        checkpoint.group = group;
    }

    fn remember_compare(&mut self, slot: usize, index: usize) {
        if let Some(&ordinal) = self.positions.get(&index) {
            let checkpoint = self.checkpoint_mut();
            if checkpoint.compare[1 - slot] == Some(ordinal) {
                checkpoint.compare[1 - slot] = None;
            }
            checkpoint.compare[slot] = Some(ordinal);
        }
    }

    fn compare_pair(&self) -> Option<[usize; 2]> {
        let [left, right] = self.checkpoint.compare;
        Some([self.index_at(left?)?, self.index_at(right?)?])
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[derive(Default)]
pub(super) struct ReviewProjects {
    pub collection: bool,
    active: Option<Project>,
    restoring: Option<Project>,
    pending_saves: Vec<Project>,
    dialog: Option<Dialog>,
    job: Option<Receiver<io::Result<Loaded>>>,
    error: Option<String>,
    group_name: String,
    creating: bool,
}

enum Dialog {
    New(String),
    Choose(Vec<ProjectEntry>),
}

struct ProjectEntry {
    directory: PathBuf,
    name: String,
    count: usize,
}

enum Loaded {
    Choices(Vec<ProjectEntry>),
    Created(Project),
    Resume(Project),
}

impl ReviewProjects {
    pub fn quarantine_session(&self) -> Option<crate::file_ops::QuarantineSession> {
        let active = self.active.as_ref()?;
        let id = active.directory.file_name()?.to_str()?;
        Some(crate::file_ops::QuarantineSession {
            id: format!("project-{id}"),
            name: active.checkpoint.name.clone(),
        })
    }

    pub fn record_mark(&mut self, index: usize, mark: ReviewMark) {
        if let Some(project) = &mut self.active
            && let Some(&position) = project.positions.get(&index)
        {
            let decision = match mark {
                ReviewMark::Keep => Decision::Keep,
                ReviewMark::Hold => Decision::Hold(project.checkpoint.group.clone()),
            };
            project
                .checkpoint_mut()
                .decisions
                .insert(position, decision);
        }
    }

    pub fn mark_for(&self, index: usize) -> Option<Option<ReviewMark>> {
        let project = self.active.as_ref()?;
        let position = project.positions.get(&index)?;
        Some(match project.checkpoint.decisions.get(position) {
            Some(Decision::Keep) => Some(ReviewMark::Keep),
            Some(Decision::Hold(_)) => Some(ReviewMark::Hold),
            _ => None,
        })
    }

    pub fn record_removed(&mut self, removed: &BTreeSet<usize>) {
        if let Some(project) = &mut self.active {
            for index in removed {
                if let Some(position) = project.positions.remove(index) {
                    project.ids[position] = None;
                    project
                        .checkpoint_mut()
                        .decisions
                        .insert(position, Decision::Removed);
                }
            }
        }
    }

    pub fn finish(&mut self, index: Option<usize>) {
        if self.creating {
            self.creating = false;
            if let Some(job) = self.job.take() {
                match job.recv() {
                    Ok(Ok(Loaded::Created(project))) => self.active = Some(project),
                    Ok(Err(error)) => self.error = Some(error.to_string()),
                    _ => self.error = Some("案件の保存を確認できませんでした".into()),
                }
            }
        }
        if let Some(mut project) = self.active.take() {
            if let Some(index) = index {
                project.update_cursor(index);
            }
            if let Err(error) = project.flush() {
                self.error = Some(error.to_string());
                self.pending_saves.push(project);
            }
        }
    }

    pub fn leave_location(&mut self) {
        self.collection = false;
        self.restoring = None;
        self.dialog = None;
        self.job = None;
        self.creating = false;
    }

    pub fn creating_project(&self) -> bool {
        self.creating && self.job.is_some()
    }

    fn start_job(
        &mut self,
        ctx: &Context,
        task: impl FnOnce() -> io::Result<Loaded> + Send + 'static,
    ) {
        let (send, receive) = mpsc::sync_channel(1);
        self.job = Some(receive);
        self.error = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(task());
            ctx.request_repaint();
        });
    }

    fn update_pending_saves(&mut self, ctx: &Context) {
        self.pending_saves.retain_mut(|project| {
            if let Err(error) = project.tick(ctx) {
                self.error = Some(error.to_string());
            }
            project.writer.is_some() || project.dirty_at.is_some()
        });
    }
}

impl Browser {
    pub(super) fn prompt_review_project_name(&mut self) {
        if self.review.active
            && self.enabled(Feature::ReviewProjects)
            && self.state.is_some()
            && self.review_projects.active.is_none()
            && self.review_projects.job.is_none()
        {
            self.review_projects.dialog = Some(Dialog::New(String::new()));
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_review_project(&mut self, ctx: &Context) {
        let Some(mode) = crate::qa::review_project() else {
            return;
        };
        if self.probe.is_none() || self.changes.is_some() || self.review_projects.job.is_some() {
            return;
        }
        const NAME: &str = "編集レビュー QA";
        const GROUP: &str = "確認待ち";
        match mode.as_str() {
            "create" => {
                let Some(viewer) = &self.viewer else {
                    if self.order.len() == 3 {
                        self.start_review(ctx);
                    }
                    return;
                };
                let [first, second, third] = viewer.sequence.as_slice() else {
                    return;
                };
                if let Some(project) = &mut self.review_projects.active {
                    if project.checkpoint.compare == [None; 2] {
                        project.set_group(GROUP.into());
                        project.remember_compare(0, *first);
                        project.remember_compare(1, *third);
                        self.settings.review_options.advance_hold = false;
                        self.step(1, false);
                        self.review_mark(ReviewMark::Hold);
                        return;
                    }
                    if viewer.sequence[viewer.position] == *second
                        && self.review_projects.mark_for(*second) == Some(Some(ReviewMark::Hold))
                        && self
                            .video_player
                            .as_ref()
                            .is_some_and(|(_, player)| player.texture.is_some())
                        && let Some(probe) = &mut self.probe
                    {
                        probe.capture_stable_surface(ctx, "review-project-created.png");
                    }
                } else if self.review.active {
                    self.create_review_project(NAME.into(), ctx);
                }
            }
            "resume" => {
                if self.review_projects.active.is_none() && self.review_projects.restoring.is_none()
                {
                    if let Some(Dialog::Choose(entries)) = &self.review_projects.dialog {
                        if let Some(entry) = entries.iter().find(|entry| entry.name == NAME) {
                            self.resume_review_project(entry.directory.clone(), ctx);
                        }
                    } else if !self.review_projects.collection {
                        self.open_review_projects(ctx);
                    }
                    return;
                }
                if let Some(project) = &self.review_projects.active
                    && let Some(viewer) = &self.viewer
                    && self.photos[viewer.sequence[viewer.position]].name == "a_video.mp4"
                    && matches!(project.checkpoint.decisions.get(&project.checkpoint.cursor), Some(Decision::Hold(group)) if group == GROUP)
                    && let Some([left, right]) = project.compare_pair()
                    && self.photos[left].name == "z_older.ARW"
                    && self.photos[right].name == "b_fallback.jpg"
                {
                    if self.comparison.is_none() {
                        self.open_comparison_pair([left, right]);
                    } else if [left, right]
                        .iter()
                        .all(|index| self.full.get(index).is_some_and(Option::is_some))
                        && let Some(probe) = &mut self.probe
                    {
                        probe.capture_stable_surface(ctx, "review-project-resumed.png");
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn open_review_projects(&mut self, ctx: &Context) {
        if self.review_projects.job.is_some() {
            return;
        }
        let Some(root) = &self.state else {
            self.review_projects.error = Some("案件の保存先を取得できません".into());
            return;
        };
        let root = root.join("review-projects");
        self.review_projects
            .start_job(ctx, move || list_projects(&root).map(Loaded::Choices));
    }

    fn resume_review_project(&mut self, directory: PathBuf, ctx: &Context) {
        self.review_projects.dialog = None;
        self.review_projects
            .start_job(ctx, move || open_project(directory).map(Loaded::Resume));
    }

    fn create_review_project(&mut self, name: String, ctx: &Context) {
        let (Some(root), Some(viewer)) = (&self.state, &self.viewer) else {
            return;
        };
        let root = root.join("review-projects");
        let mut paths = Vec::with_capacity(viewer.sequence.len());
        let mut decisions = std::collections::BTreeMap::new();
        let mut positions = HashMap::with_capacity(viewer.sequence.len());
        let ids = viewer.sequence.iter().copied().map(Some).collect();
        for (position, &index) in viewer.sequence.iter().enumerate() {
            let path = &self.photos[index].path;
            if let Some(mark) = self.library.marks(path).and_then(|mark| mark.review) {
                let decision = match mark {
                    ReviewMark::Keep => Decision::Keep,
                    ReviewMark::Hold => Decision::Hold(DEFAULT_GROUP.into()),
                };
                decisions.insert(position, decision);
            }
            paths.push(path.to_path_buf());
            positions.insert(index, position);
        }
        let checkpoint = Checkpoint {
            name,
            cursor: viewer.position,
            decisions,
            compare: [None; 2],
            group: DEFAULT_GROUP.into(),
            groups: BTreeSet::from([DEFAULT_GROUP.to_owned()]),
        };
        self.review_projects.creating = true;
        self.review_projects.start_job(ctx, move || {
            fs::create_dir_all(&root)?;
            let directory = root.join(format!("{:016x}", fastrand::u64(..)));
            fs::create_dir(&directory)?;
            let lock = project_lock(&directory)?;
            save_at(&directory.join("files.json"), &paths)?;
            save_at(&directory.join("state.json"), &checkpoint)?;
            Ok(Loaded::Created(Project {
                directory,
                _lock: lock,
                paths,
                checkpoint: Arc::new(checkpoint),
                positions,
                ids,
                dirty_at: None,
                writer: None,
            }))
        });
    }

    pub(super) fn update_review_projects(&mut self, ctx: &Context) {
        self.review_projects.update_pending_saves(ctx);
        if let Some(job) = &self.review_projects.job {
            let received = match job.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err(io::Error::other("案件を開けませんでした")))
                }
            };
            if let Some(received) = received {
                self.review_projects.job = None;
                self.review_projects.creating = false;
                match received {
                    Ok(Loaded::Choices(entries)) => {
                        self.review_projects.dialog = Some(Dialog::Choose(entries))
                    }
                    Ok(Loaded::Created(project)) if self.review.active => {
                        self.review_projects.active = Some(project)
                    }
                    Ok(Loaded::Created(_)) => {}
                    Ok(Loaded::Resume(project)) => {
                        self.reset_location(ctx);
                        self.address = format!("レビュー案件 / {}", project.checkpoint.name);
                        let hidden = self.enabled(Feature::HiddenEntries);
                        self.changes = Some(self.scanner.open_album(
                            project.paths.clone(),
                            hidden,
                            crate::catalog::ExtraFiles::default(),
                            ctx.clone(),
                        ));
                        self.review_projects.collection = true;
                        self.review_projects.restoring = Some(project);
                    }
                    Err(error) => self.review_projects.error = Some(error.to_string()),
                }
            }
        }
        if self.changes.is_none()
            && let Some(mut project) = self.review_projects.restoring.take()
        {
            let original: HashMap<_, _> = project
                .paths
                .iter()
                .enumerate()
                .map(|(ordinal, path)| (path.as_path(), ordinal))
                .collect();
            let mut sequence = Vec::new();
            let mut current = None;
            for (index, photo) in self.photos.iter().enumerate() {
                if self.review_eligible(photo)
                    && let Some(&ordinal) = original.get(photo.path.as_ref())
                {
                    sequence.push(index);
                    project.positions.insert(index, ordinal);
                    project.ids[ordinal] = Some(index);
                    if ordinal >= project.checkpoint.cursor && current.is_none() {
                        current = Some(index);
                    }
                }
            }
            self.order
                .retain(|index| project.positions.contains_key(index));
            if let Some(index) = current.or_else(|| sequence.last().copied()) {
                self.open_review_sequence(index, sequence);
                self.review_projects.active = Some(project);
            } else {
                self.review_projects.error = Some("案件に開けるファイルがありません".into());
            }
        }
        if let Some(project) = &mut self.review_projects.active {
            if self.review.active
                && let Some(viewer) = &self.viewer
            {
                project.update_cursor(viewer.sequence[viewer.position]);
            }
            if let Err(error) = project.tick(ctx) {
                self.review_projects.error = Some(error.to_string());
            }
        }
    }

    pub(super) fn review_project_controls(&mut self, ui: &mut Ui, index: usize) {
        if !self.enabled(Feature::ReviewProjects) || self.state.is_none() {
            return;
        }
        if self.review_projects.active.is_none() {
            if ui
                .add_enabled(
                    self.review_projects.job.is_none(),
                    egui::Button::new("案件として保存…"),
                )
                .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::ReviewSaveProject))
                .clicked()
            {
                self.prompt_review_project_name();
            }
            return;
        }
        let allow_compare = self.enabled(Feature::Compare);
        let mut compare = None;
        let mut jump = None;
        ui.menu_button("案件", |ui| {
            let Some(project) = &mut self.review_projects.active else {
                return;
            };
            ui.strong(&project.checkpoint.name);
            ui.label(format!(
                "処理済み {} / {}",
                project.checkpoint.decisions.len(),
                project.paths.len()
            ));
            if allow_compare {
                ui.separator();
                let photo = &self.photos[index];
                if !photo.video {
                    for (slot, label) in ["現在の画像を左に登録", "現在の画像を右に登録"]
                        .into_iter()
                        .enumerate()
                    {
                        if ui.small_button(label).clicked() {
                            project.remember_compare(slot, index);
                        }
                    }
                }
                let pair = project.compare_pair();
                for (side, position) in ["左", "右"].into_iter().zip(project.checkpoint.compare) {
                    if let Some(path) = position.and_then(|ordinal| project.paths.get(ordinal)) {
                        ui.label(format!("{side} · {}", file_label(path)));
                    }
                }
                if ui
                    .add_enabled(pair.is_some(), egui::Button::new("保存した2枚を比較"))
                    .clicked()
                {
                    compare = pair;
                    ui.close();
                }
            }
            ui.separator();
            let mut selected = project.checkpoint.group.clone();
            egui::ComboBox::from_id_salt("review-hold-group")
                .selected_text(&selected)
                .show_ui(ui, |ui| {
                    for group in &project.checkpoint.groups {
                        ui.selectable_value(&mut selected, group.clone(), group);
                    }
                });
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.review_projects.group_name)
                        .hint_text("新しい保留グループ")
                        .char_limit(64),
                );
                self.keyboard_editing |= response.has_focus();
                let name = self.review_projects.group_name.trim();
                if ui
                    .add_enabled(!name.is_empty(), egui::Button::new("追加"))
                    .clicked()
                {
                    selected = name.to_owned();
                    self.review_projects.group_name.clear();
                }
            });
            if selected != project.checkpoint.group {
                project.set_group(selected);
            }
            ui.label("保留にすると、選択中のグループに入ります");
            let held: Vec<_> = project.checkpoint.decisions.iter().filter_map(|(&ordinal, decision)| {
                if matches!(decision, Decision::Hold(group) if group == &project.checkpoint.group) {
                    Some(ordinal)
                } else {
                    None
                }
            }).collect();
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .show_rows(ui, ui.spacing().interact_size.y, held.len(), |ui, rows| {
                    for &ordinal in &held[rows] {
                        if let Some(path) = project.paths.get(ordinal) {
                            let target = project.index_at(ordinal);
                            if ui
                                .add_enabled(target.is_some(), egui::Button::new(file_label(path)))
                                .clicked()
                            {
                                jump = target;
                                ui.close();
                            }
                        }
                    }
                });
        });
        if let Some(ids) = compare {
            self.open_comparison_pair(ids);
        }
        if let Some(index) = jump
            && let Some(viewer) = &self.viewer
            && let Some(position) = viewer.sequence.iter().position(|&id| id == index)
        {
            self.step(position as isize - viewer.position as isize, false);
        }
    }

    pub(super) fn review_projects_ui(&mut self, ctx: &Context) {
        let projects = &mut self.review_projects;
        if projects.dialog.is_none()
            && projects.job.is_none()
            && projects.error.is_none()
            && projects.restoring.is_none()
        {
            return;
        }
        let mut open = true;
        let mut create = None;
        let mut resume = None;
        egui::Window::new("レビュー案件")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(error) = &projects.error {
                    ui.label(RichText::new(error).color(accent_color()));
                }
                if projects.job.is_some() || projects.restoring.is_some() {
                    ui.spinner();
                } else if let Some(Dialog::New(name)) = &mut projects.dialog {
                    let response = ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text("案件名")
                            .char_limit(80),
                    );
                    self.keyboard_editing |= response.has_focus();
                    if ui
                        .add_enabled(!name.trim().is_empty(), egui::Button::new("保存"))
                        .clicked()
                    {
                        create = Some(name.trim().to_owned());
                    }
                } else if let Some(Dialog::Choose(entries)) = &projects.dialog {
                    if entries.is_empty() {
                        ui.label("保存した案件がありません");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for entry in entries {
                                if ui
                                    .button(format!("{} · 処理済み {} 件", entry.name, entry.count))
                                    .clicked()
                                {
                                    resume = Some(entry.directory.clone());
                                }
                            }
                        });
                }
            });
        if !open && !projects.creating_project() {
            projects.dialog = None;
            projects.job = None;
            projects.restoring = None;
            projects.error = None;
            projects.creating = false;
        } else if let Some(name) = create {
            projects.dialog = None;
            self.create_review_project(name, ctx);
        } else if let Some(directory) = resume {
            self.resume_review_project(directory, ctx);
        }
    }
}

fn file_label(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

fn project_lock(directory: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("session.lock"))?;
    lock.try_lock()
        .map_err(|_| io::Error::other("この案件は別のウィンドウで開いています"))?;
    Ok(lock)
}

fn open_project(directory: PathBuf) -> io::Result<Project> {
    let lock = project_lock(&directory)?;
    let paths: Vec<PathBuf> =
        serde_json::from_reader(BufReader::new(File::open(directory.join("files.json"))?))?;
    let ids = vec![None; paths.len()];
    Ok(Project {
        _lock: lock,
        paths,
        ids,
        checkpoint: Arc::new(serde_json::from_reader(BufReader::new(File::open(
            directory.join("state.json"),
        )?))?),
        directory,
        positions: HashMap::new(),
        dirty_at: None,
        writer: None,
    })
}

fn list_projects(root: &Path) -> io::Result<Vec<ProjectEntry>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut projects = Vec::new();
    for entry in entries {
        let entry = entry?;
        let directory = entry.path();
        let state = match File::open(directory.join("state.json")) {
            Ok(file) => file,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound || !entry.file_type()?.is_dir() =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let checkpoint: Checkpoint = serde_json::from_reader(BufReader::new(state))?;
        projects.push(ProjectEntry {
            directory,
            name: checkpoint.name,
            count: checkpoint.decisions.len(),
        });
    }
    projects.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.directory.cmp(&right.directory))
    });
    Ok(projects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_reopens_the_saved_position_and_skips_missing_files_without_losing_the_pair() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("state");
        let ctx = Context::default();
        let paths =
            ["left.jpg", "hold.mp4", "right.jpg", "last.jpg"].map(|name| temp.path().join(name));
        for path in &paths {
            fs::write(path, b"fixture").unwrap();
        }
        let wait = |app: &mut Browser, ready: fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ready(app) && Instant::now() < deadline {
                app.scan_updates(&ctx);
                app.update_review_projects(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(ready(app), "{:?}", app.review_projects.error);
        };
        let mut app = Browser::with_state(&ctx, None, Some(root.clone()));
        for (index, path) in paths.iter().enumerate() {
            let name = file_label(path).into_owned();
            app.photos.push(Photo {
                name: name.clone(),
                search_name: name,
                path: Arc::from(path.as_path()),
                video: index == 1,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        app.open_review_sequence(0, vec![0, 1, 2, 3]);
        app.create_review_project("再開テスト".into(), &ctx);
        wait(&mut app, |app| app.review_projects.active.is_some());
        let project = app.review_projects.active.as_mut().unwrap();
        project.set_group("要納品確認".into());
        project.remember_compare(0, 0);
        project.remember_compare(1, 2);
        let directory = project.directory.clone();
        assert!(open_project(directory.clone()).is_err());
        app.settings.review_options.advance_hold = false;
        app.step(1, false);
        app.review_mark(ReviewMark::Hold);
        drop(app);

        let mut reopened = Browser::with_state(&ctx, None, Some(root.clone()));
        reopened.resume_review_project(directory.clone(), &ctx);
        wait(&mut reopened, |app| app.review_projects.active.is_some());
        let current_path = |app: &Browser| {
            let viewer = app.viewer.as_ref().unwrap();
            app.photos[viewer.sequence[viewer.position]]
                .path
                .to_path_buf()
        };
        assert_eq!(current_path(&reopened), paths[1]);
        let project = reopened.review_projects.active.as_ref().unwrap();
        assert!(
            matches!(project.checkpoint.decisions.get(&1), Some(Decision::Hold(group)) if group == "要納品確認")
        );
        let pair = project.compare_pair().unwrap();
        assert_eq!(
            pair.map(|id| reopened.photos[id].path.to_path_buf()),
            [paths[0].clone(), paths[2].clone()]
        );
        reopened.open_comparison_pair(pair);
        reopened.close_comparison(&ctx);
        assert!(reopened.review.active);
        assert_eq!(current_path(&reopened), paths[1]);
        drop(reopened);

        fs::remove_file(&paths[1]).unwrap();
        let mut missing = Browser::with_state(&ctx, None, Some(root));
        missing.resume_review_project(directory, &ctx);
        wait(&mut missing, |app| app.review_projects.active.is_some());
        assert_eq!(current_path(&missing), paths[2]);
        let project = missing.review_projects.active.as_ref().unwrap();
        assert!(
            matches!(project.checkpoint.decisions.get(&1), Some(Decision::Hold(group)) if group == "要納品確認")
        );
        assert!(project.index_at(1).is_none());
        assert_eq!(
            project
                .compare_pair()
                .unwrap()
                .map(|id| missing.photos[id].path.to_path_buf()),
            [paths[0].clone(), paths[2].clone()]
        );

        let state = project.directory.join("state.json");
        fs::remove_file(&state).unwrap();
        fs::create_dir(&state).unwrap();
        missing
            .review_projects
            .active
            .as_mut()
            .unwrap()
            .set_group("再保存".into());
        missing.close_viewer(&ctx);
        assert!(missing.review_projects.active.is_none());
        assert_eq!(missing.review_projects.pending_saves.len(), 1);
        fs::remove_dir(&state).unwrap();
        wait(&mut missing, |app| {
            app.review_projects.pending_saves.is_empty()
        });
        let checkpoint: Checkpoint = serde_json::from_reader(File::open(state).unwrap()).unwrap();
        assert_eq!(checkpoint.group, "再保存");
    }
}
