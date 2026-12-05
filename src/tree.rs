use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Context, Ui};

pub struct FolderTree {
    roots: Vec<PathBuf>,
    expanded: BTreeSet<PathBuf>,
    nodes: HashMap<PathBuf, Children>,
    rows: Vec<Row>,
    dirty: bool,
    reveal_target: Option<PathBuf>,
    hidden: bool,
    requests: Sender<(PathBuf, bool)>,
    results: Receiver<(PathBuf, bool, Option<Vec<PathBuf>>)>,
    #[cfg(windows)]
    network: Network,
    #[cfg(windows)]
    dropped: Option<FileDrop>,
}

#[cfg(windows)]
pub(crate) struct DraggedFiles {
    pub paths: Vec<PathBuf>,
    pub preview: Option<egui::TextureHandle>,
}

#[cfg(windows)]
pub(crate) struct FileDrop {
    pub files: std::sync::Arc<DraggedFiles>,
    pub destination: PathBuf,
    pub copy: Option<bool>,
}

#[cfg(windows)]
pub(crate) fn file_drop(
    response: &egui::Response,
    path: &Path,
    feedback: bool,
) -> Option<FileDrop> {
    if response.dnd_hover_payload::<DraggedFiles>().is_some() {
        response.ctx.set_cursor_icon(
            if response
                .ctx
                .input(|input| input.modifiers.shift && !input.modifiers.ctrl)
            {
                egui::CursorIcon::Move
            } else {
                egui::CursorIcon::Copy
            },
        );
        if feedback {
            let painter = response.ctx.layer_painter(response.layer_id);
            painter.rect_filled(
                response.interact_rect,
                4.0,
                crate::app::accent_color().gamma_multiply(0.18),
            );
            painter.rect_stroke(
                response.interact_rect,
                4.0,
                egui::Stroke::new(2.0, crate::app::accent_color()),
                egui::StrokeKind::Inside,
            );
        }
    }
    let files = response.dnd_release_payload::<DraggedFiles>()?;
    let copy = response.ctx.input(|input| {
        if input.modifiers.ctrl {
            Some(true)
        } else if input.modifiers.shift {
            Some(false)
        } else {
            None
        }
    });
    Some(FileDrop {
        files,
        destination: path.to_owned(),
        copy,
    })
}

#[cfg(windows)]
struct Network {
    enabled: bool,
    known: Vec<PathBuf>,
    saved: Vec<PathBuf>,
    dirty: bool,
    add_open: bool,
    address: String,
    workers: Option<Sender<(PathBuf, bool)>>,
    publish: Sender<(PathBuf, bool, Option<Vec<PathBuf>>)>,
    ctx: Context,
}

enum Children {
    Waiting,
    Loaded(Vec<PathBuf>),
    Unavailable,
}

struct Row {
    path: PathBuf,
    depth: usize,
}

impl FolderTree {
    pub fn new(ctx: &Context) -> Self {
        let (publish, results) = mpsc::channel();
        let requests = scan_workers(ctx, &publish, subdirectories);
        Self {
            roots: roots(),
            expanded: BTreeSet::new(),
            nodes: HashMap::new(),
            rows: Vec::new(),
            dirty: true,
            reveal_target: None,
            hidden: true,
            requests,
            results,
            #[cfg(windows)]
            dropped: None,
            #[cfg(windows)]
            network: Network {
                enabled: true,
                known: Vec::new(),
                saved: Vec::new(),
                dirty: false,
                add_open: false,
                address: String::new(),
                workers: None,
                publish,
                ctx: ctx.clone(),
            },
        }
    }

    pub fn reveal(&mut self, folder: &Path) {
        self.show_folder(folder, true);
    }

    #[cfg(windows)]
    pub(crate) fn take_file_drop(&mut self) -> Option<FileDrop> {
        self.dropped.take()
    }

    pub fn select_in_place(&mut self, folder: &Path) {
        self.show_folder(folder, false);
    }

    fn show_folder(&mut self, folder: &Path, scroll: bool) {
        let mut ancestors: Vec<_> = folder.ancestors().filter(|path| path.has_root()).collect();
        let Some(root) = ancestors.pop() else { return };
        #[cfg(windows)]
        let network = self.network.enabled && crate::network::is_unc(root);
        #[cfg(not(windows))]
        let network = false;
        #[cfg(windows)]
        if network {
            if !self.network.known.iter().any(|path| path == root) {
                self.network.known.push(root.to_owned());
            }
            self.expand(Path::new(crate::network::ROOT));
        }
        if !network && !self.roots.iter().any(|path| path == root) {
            self.roots.push(root.to_owned());
        }
        if folder != root {
            self.expand(root);
        }
        for ancestor in ancestors.into_iter().rev().filter(|path| *path != folder) {
            self.expand(ancestor);
        }
        self.expand(folder);
        self.reveal_target = scroll.then(|| folder.to_owned());
        self.dirty = true;
    }

    pub fn refresh(&mut self, folder: &Path) {
        if !matches!(self.nodes.get(folder), Some(Children::Waiting)) {
            self.nodes.remove(folder);
            if self.expanded.contains(folder) {
                self.expand(folder);
            }
            self.dirty = true;
        }
    }

    #[cfg(windows)]
    pub fn restore_network(&mut self, enabled: bool, paths: Vec<PathBuf>) {
        self.set_network(enabled);
        self.network.saved = paths;
        self.dirty = true;
    }

    #[cfg(windows)]
    pub fn set_network(&mut self, enabled: bool) {
        if self.network.enabled != enabled {
            self.network.enabled = enabled;
            self.dirty = true;
        }
    }

    #[cfg(windows)]
    pub fn take_network_places(&mut self) -> Option<Vec<PathBuf>> {
        std::mem::take(&mut self.network.dirty).then(|| self.network.saved.clone())
    }

    #[cfg(windows)]
    pub fn reveal_server(&mut self, server: PathBuf) {
        if !self.network.known.contains(&server) {
            self.network.known.push(server.clone());
        }
        self.expand(Path::new(crate::network::ROOT));
        self.expand(&server);
        self.reveal_target = Some(server);
        self.dirty = true;
    }

    pub fn update(&mut self) {
        for (path, hidden, result) in self.results.try_iter() {
            if self.hidden != hidden {
                continue;
            }
            self.nodes
                .insert(path, result.map_or(Children::Unavailable, Children::Loaded));
            self.dirty = true;
        }
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        self.nodes.clear();
        let expanded: Vec<_> = self.expanded.iter().cloned().collect();
        for path in expanded {
            self.expand(&path);
        }
        self.dirty = true;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        selected: Option<&Path>,
        compact: bool,
        drag_feedback: bool,
    ) -> Option<PathBuf> {
        let selection = ui
            .scope(|ui| {
                let height = if compact { 19.0 } else { 28.0 };
                ui.spacing_mut().interact_size.y = height;
                ui.spacing_mut().item_spacing.y = if compact { 1.0 } else { 3.0 };
                ui.spacing_mut().button_padding.y = if compact { 1.0 } else { 3.0 };
                self.show_rows(ui, selected, height, drag_feedback)
            })
            .inner;
        #[cfg(windows)]
        self.add_network_dialog(ui.ctx());
        selection
    }

    fn show_rows(
        &mut self,
        ui: &mut Ui,
        selected: Option<&Path>,
        height: f32,
        _drag_feedback: bool,
    ) -> Option<PathBuf> {
        if self.dirty {
            self.rows.clear();
            #[cfg(windows)]
            if self.network.enabled {
                let root = Path::new(crate::network::ROOT);
                self.rows.push(Row {
                    path: root.to_owned(),
                    depth: 0,
                });
                if self.expanded.contains(root) {
                    let mut children = self.network.saved.clone();
                    children.extend(self.network.known.iter().cloned());
                    if let Some(Children::Loaded(paths)) = self.nodes.get(root) {
                        children.extend(paths.iter().cloned());
                    }
                    crate::network::sort_unique(&mut children);
                    for child in children {
                        visible_rows(&child, 1, &self.expanded, &self.nodes, &mut self.rows);
                    }
                }
            }
            for root in &self.roots {
                visible_rows(root, 0, &self.expanded, &self.nodes, &mut self.rows);
            }
            self.dirty = false;
        }
        let mut selected_path = None;
        let mut change_expansion = None;
        #[cfg(windows)]
        let mut refresh_network = None;
        #[cfg(windows)]
        let mut remove_network = None;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("folder-tree")
            .auto_shrink([false; 2]);
        if let Some(path) = &self.reveal_target {
            if let Some(position) = self.rows.iter().position(|row| &row.path == path) {
                let offset =
                    (position as f32 * (height + ui.spacing().item_spacing.y) - 90.0).max(0.0);
                scroll = scroll.vertical_scroll_offset(offset);
                self.reveal_target = None;
            }
        }
        scroll.show_rows(ui, height, self.rows.len(), |ui, rows| {
                for index in rows {
                    let row = &self.rows[index];
                    let expanded = self.expanded.contains(&row.path);
                    #[cfg(windows)]
                    let network_root = row.path == Path::new(crate::network::ROOT);
                    #[cfg(not(windows))]
                    let network_root = false;
                    #[cfg(windows)]
                    let server = crate::network::is_server(&row.path);
                    #[cfg(not(windows))]
                    let server = false;
                    let leaf = !network_root && !server && matches!(self.nodes.get(&row.path), Some(Children::Loaded(paths)) if paths.is_empty());
                    ui.horizontal(|ui| {
                        ui.add_space((row.depth.min(14) * 10) as f32);
                        let toggle = if expanded { "▾" } else { "▸" };
                        if leaf {
                            ui.add_space(20.0);
                        } else if ui.add(egui::Button::new(toggle).min_size(egui::vec2(19.0, height)).frame(false))
                            .on_hover_text(if expanded { "折りたたむ" } else { "展開する" }).clicked()
                        {
                            change_expansion = Some(row.path.clone());
                        }
                        #[cfg(windows)]
                        let name = if network_root { "ネットワーク".into() } else { crate::network::display_name(&row.path) };
                        #[cfg(not(windows))]
                        let name = row.path.file_name().unwrap_or(row.path.as_os_str()).to_string_lossy();
                        let is_current = selected == Some(&row.path);
                        let label = egui::Button::new(name.as_ref()).frame(is_current).selected(is_current).truncate();
                        let tooltip = if network_root { "共有フォルダやネットワークドライブを開く".into() } else { row.path.display().to_string() };
                        let response = ui.add(label).on_hover_text(tooltip);
                        #[cfg(windows)]
                        if !network_root && !server && !is_current
                            && let Some(dropped) = file_drop(&response, &row.path, _drag_feedback)
                        {
                            self.dropped = Some(dropped);
                        }
                        if response.clicked() {
                            if network_root || server {
                                change_expansion = Some(row.path.clone());
                            } else {
                                selected_path = Some(row.path.clone());
                            }
                        }
                        #[cfg(windows)]
                        if network_root {
                            if ui.small_button("＋").on_hover_text("ネットワーク共有を追加").clicked() {
                                self.network.add_open = true;
                            }
                            if expanded && matches!(self.nodes.get(&row.path), Some(Children::Waiting)) { ui.spinner(); }
                        }
                        #[cfg(windows)]
                        if network_root || server || row.depth == 1 && self.network.saved.contains(&row.path) {
                            response.context_menu(|ui| {
                                if network_root && ui.button("共有パスを追加…").clicked() {
                                    self.network.add_open = true;
                                    ui.close();
                                }
                                if (network_root || server) && ui.button("ネットワークを更新").clicked() {
                                    refresh_network = Some(row.path.clone());
                                    ui.close();
                                }
                                if self.network.saved.contains(&row.path) && ui.button("ツリーの登録を解除").clicked() {
                                    remove_network = Some(row.path.clone());
                                    ui.close();
                                }
                            });
                        }
                    });
                }
            });
        if let Some(path) = change_expansion {
            if !self.expanded.remove(&path) {
                self.expand(&path);
            }
            self.dirty = true;
        }
        #[cfg(windows)]
        if let Some(path) = refresh_network {
            self.refresh(&path);
            self.expand(&path);
        }
        #[cfg(windows)]
        if let Some(path) = remove_network {
            self.network.saved.retain(|entry| entry != &path);
            self.network.dirty = true;
            self.dirty = true;
        }
        selected_path
    }

    fn expand(&mut self, path: &Path) {
        self.expanded.insert(path.to_owned());
        if !self.nodes.contains_key(path) {
            self.nodes.insert(path.to_owned(), Children::Waiting);
            self.send_scan(path);
        }
    }

    fn send_scan(&mut self, path: &Path) {
        #[cfg(windows)]
        if path == Path::new(crate::network::ROOT) || crate::network::is_unc(path) {
            let requests = self.network.workers.get_or_insert_with(|| {
                scan_workers(&self.network.ctx, &self.network.publish, |path, hidden| {
                    if path == Path::new(crate::network::ROOT) {
                        Some(crate::network::discover(&roots()))
                    } else if crate::network::is_server(path) {
                        crate::network::server_shares(path)
                    } else {
                        subdirectories(path, hidden)
                    }
                })
            });
            let _ = requests.send((path.to_owned(), self.hidden));
            return;
        }
        let _ = self.requests.send((path.to_owned(), self.hidden));
    }

    #[cfg(windows)]
    fn add_network_dialog(&mut self, ctx: &Context) {
        if !self.network.add_open {
            return;
        }
        let mut open = true;
        let mut saved = None;
        egui::Window::new("ネットワーク共有を追加")
            .open(&mut open)
            .default_width(400.0)
            .collapsible(false)
            .show(ctx, |ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.network.address)
                        .hint_text(r"\\サーバー\共有名")
                        .desired_width(360.0),
                );
                let path = crate::network::unc_path(&self.network.address);
                if ui
                    .add_enabled(path.is_some(), egui::Button::new("左のツリーに追加"))
                    .clicked()
                    || path.is_some()
                        && response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    saved = path;
                }
                ui.label(r"サーバー名だけの \サーバー も登録できます。");
            });
        self.network.add_open = open && saved.is_none();
        if let Some(path) = saved {
            self.network.saved.push(path);
            crate::network::sort_unique(&mut self.network.saved);
            self.network.address.clear();
            self.network.dirty = true;
            self.expand(Path::new(crate::network::ROOT));
            self.dirty = true;
        }
    }
}

type ScanResult = (PathBuf, bool, Option<Vec<PathBuf>>);

fn scan_workers(
    ctx: &Context,
    publish: &Sender<ScanResult>,
    scan: fn(&Path, bool) -> Option<Vec<PathBuf>>,
) -> Sender<(PathBuf, bool)> {
    let (requests, receive) = mpsc::channel();
    let receive = Arc::new(Mutex::new(receive));
    for _ in 0..2 {
        let ctx = ctx.clone();
        let receive: Arc<Mutex<Receiver<(PathBuf, bool)>>> = Arc::clone(&receive);
        let publish = publish.clone();
        std::thread::spawn(move || {
            loop {
                let requested = receive.lock().unwrap().recv();
                let Ok((path, hidden)) = requested else { break };
                let children = scan(&path, hidden);
                if publish.send((path, hidden, children)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }
    requests
}

fn visible_rows(
    path: &Path,
    depth: usize,
    expanded: &BTreeSet<PathBuf>,
    nodes: &HashMap<PathBuf, Children>,
    rows: &mut Vec<Row>,
) {
    rows.push(Row {
        path: path.to_owned(),
        depth,
    });
    if expanded.contains(path) {
        if let Some(Children::Loaded(children)) = nodes.get(path) {
            for child in children {
                visible_rows(child, depth + 1, expanded, nodes, rows);
            }
        }
    }
}

fn subdirectories(directory: &Path, hidden: bool) -> Option<Vec<PathBuf>> {
    let mut entries = fs::read_dir(directory)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| hidden || !crate::catalog::entry_is_hidden(entry))
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|kind| crate::catalog::directory_entry(entry, kind))
        })
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().to_lowercase(),
                entry.path(),
            )
        })
        .collect::<Vec<_>>();
    entries.sort_unstable();
    Some(entries.into_iter().map(|(_, path)| path).collect())
}

#[cfg(windows)]
fn roots() -> Vec<PathBuf> {
    // This call returns a bitmask of assigned drive letters without opening any drives.
    let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26)
        .filter(|index| mask & (1 << index) != 0)
        .map(|index| PathBuf::from(format!("{}:\\", char::from(b'A' + index))))
        .collect()
}

#[cfg(not(windows))]
fn roots() -> Vec<PathBuf> {
    vec![PathBuf::from("/")]
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn folder_drop_receives_a_dragged_selection_and_the_copy_modifier() {
        use egui::{Event, Id, Modifiers, PointerButton, RawInput, Rect, Sense, pos2};
        let ctx = Context::default();
        let origin = pos2(42.0, 55.0);
        let target = pos2(205.0, 55.0);
        let sources = vec![PathBuf::from("写真 1.jpg"), PathBuf::from("写真 2.jpg")];
        let destination = PathBuf::from("コピー先");
        let mut received = None;
        let mut frame = |time, events| {
            let _ = ctx.run_ui(
                RawInput {
                    time: Some(time),
                    events,
                    screen_rect: Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 180.0))),
                    ..Default::default()
                },
                |ui| {
                    let source = ui.interact(
                        Rect::from_min_max(pos2(15.0, 30.0), pos2(75.0, 80.0)),
                        Id::unique("drop-test-source"),
                        Sense::click_and_drag(),
                    );
                    if source.drag_started_by(PointerButton::Primary) {
                        egui::DragAndDrop::set_payload(
                            ui.ctx(),
                            DraggedFiles {
                                paths: sources.clone(),
                                preview: None,
                            },
                        );
                    }
                    let target = ui.interact(
                        Rect::from_min_max(pos2(180.0, 30.0), pos2(230.0, 80.0)),
                        Id::unique("drop-test-target"),
                        Sense::click(),
                    );
                    if let Some(drop) = file_drop(&target, &destination, true) {
                        received = Some(drop);
                    }
                },
            );
        };
        let command = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        frame(0.0, vec![Event::PointerMoved(origin)]);
        frame(
            0.1,
            vec![Event::PointerButton {
                pos: origin,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        frame(0.2, vec![Event::PointerMoved(target)]);
        frame(
            0.3,
            vec![
                Event::ModifiersChanged(command),
                Event::PointerButton {
                    pos: target,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: command,
                },
            ],
        );
        let dropped = received.expect("drop target received the payload");
        assert_eq!(dropped.destination, destination);
        assert_eq!(dropped.files.paths, sources);
        assert_eq!(dropped.copy, Some(true));
    }
    use crate::network::ROOT;
    use std::time::{Duration, Instant};

    #[test]
    fn selecting_an_existing_tree_row_clears_a_pending_scroll_request() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("下のフォルダ");
        std::fs::create_dir(&folder).unwrap();
        let mut tree = FolderTree::new(&ctx);
        tree.reveal(temp.path());
        assert!(tree.reveal_target.is_some());
        tree.select_in_place(&folder);
        assert!(tree.reveal_target.is_none());
        assert!(tree.expanded.contains(&folder));
    }

    #[test]
    fn network_location_uses_the_tree_worker_to_open_real_smb_subfolders() {
        let Some(path) = std::env::var_os("XYVIEW_TEST_UNC_FOLDER").map(PathBuf::from) else {
            return;
        };
        let mut tree = FolderTree::new(&Context::default());
        tree.restore_network(true, vec![path.clone()]);
        tree.reveal(&path);
        assert!(tree.expanded.contains(Path::new(ROOT)));
        let end = Instant::now() + Duration::from_secs(7);
        while Instant::now() < end {
            tree.update();
            if let Some(Children::Loaded(children)) = tree.nodes.get(&path) {
                assert!(
                    children
                        .iter()
                        .any(|child| child.ends_with("共有サブフォルダ"))
                );
                assert_eq!(tree.network.saved, vec![path]);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("共有フォルダのサブフォルダをツリーで開けませんでした");
    }
}
