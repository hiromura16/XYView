use super::*;
use crate::controls::ContextItem;
use crate::file_ops::{self, CollisionPolicy, HistorySnapshot, Plan, Report, Request};
use crate::shell_clipboard;
use std::collections::BTreeMap;
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct FileActions {
    pending: Option<Request>,
    include_related: bool,
    planning: Option<Planning>,
    preview: Option<Plan>,
    photo_set_ui: bool,
    running: Option<Receiver<Report>>,
    reserved: Option<ReservedExecution>,
    direct_delete: Option<DirectDelete>,
    confirm_delete: Option<DeletePrompt>,
    delete_feedback_until: Option<Instant>,
    drop_transfer: Option<DropTransfer>,
    external_drops: Vec<ExternalDrop>,
    external_drag_checks: Vec<Receiver<(u64, BTreeSet<PathBuf>)>>,
    external_drag_finished: bool,
    outcome: Option<(String, bool)>,
    clipboard: Option<FileClipboard>,
    history_open: bool,
    history_index: usize,
    history_quarantine_only: bool,
    history_query: String,
    history_filter: quarantine_history::Filter,
    history_chosen: BTreeSet<PathBuf>,
    history_read: Option<Receiver<std::io::Result<HistorySnapshot>>>,
    history: Option<std::io::Result<HistorySnapshot>>,
}

struct Planning {
    result: Receiver<std::io::Result<Plan>>,
    apply_clear_drop: bool,
}

struct ExternalDrop {
    folder: u64,
    files: Arc<tree::DraggedFiles>,
    operation: crate::shell_drag::DropResult,
}

struct ReservedExecution {
    folder: u64,
    moves: BTreeMap<PathBuf, (PathBuf, bool)>,
}

enum RestoreElsewhere {
    Item(file_ops::HistoryItem),
    Selected(Vec<file_ops::HistoryItem>),
}

struct DirectDelete {
    folder: u64,
    viewer: bool,
    sources: Vec<(usize, PathBuf)>,
    frame: Option<TextureHandle>,
    target: RemovalTarget,
}

struct DeletePrompt {
    folder: u64,
    viewer: bool,
    indices: Vec<usize>,
    target: RemovalTarget,
}

#[derive(Clone, Copy)]
enum RemovalTarget {
    Quarantine,
    RecycleBin,
    ReviewDestination,
}

impl RemovalTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Quarantine => "廃棄保管",
            Self::RecycleBin => "Windowsのごみ箱",
            Self::ReviewDestination => "登録先フォルダ",
        }
    }
}

struct DropTransfer {
    dropped: tree::FileDrop,
    copy: bool,
    collision: CollisionPolicy,
}

struct FileClipboard {
    paths: Vec<PathBuf>,
    cut: bool,
    sequence: u32,
    published: bool,
}

fn quarantine_location(ui: &mut Ui, root: &Path) {
    let path = file_ops::quarantine_folder(root).display().to_string();
    ui.horizontal(|ui| {
        ui.strong("保管先");
        if ui.small_button("パスをコピー").clicked() {
            ui.ctx().copy_text(path.clone());
        }
    });
    ui.add(
        egui::Label::new(RichText::new(path).color(muted_text()))
            .selectable(true)
            .wrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(app: &mut Browser, ctx: &Context, keys: &[Key]) {
        let events = keys
            .iter()
            .flat_map(|&key| {
                [true, false].map(|pressed| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
            })
            .collect();
        let _ = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.update_shortcuts(ui.ctx()),
        );
    }

    #[test]
    fn folder_drop_copies_with_a_new_name_and_moves_with_a_recoverable_overwrite() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("画像 1.jpg");
        let destination = root.path().join("整理先");
        std::fs::create_dir(&destination).unwrap();
        let occupied = destination.join(source.file_name().unwrap());
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(&occupied, b"old").unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(root.path().join("state")));
        let drop_for = |copy| tree::FileDrop {
            files: Arc::new(tree::DraggedFiles {
                paths: vec![source.clone()],
                preview: None,
            }),
            destination: destination.clone(),
            copy: Some(copy),
        };
        let finish_transfer = |app: &mut Browser| {
            app.prepare_drop_transfer(&ctx);
            let until = Instant::now() + Duration::from_secs(5);
            while app.file_actions.planning.is_some() && Instant::now() < until {
                app.file_actions_update(&ctx);
                std::thread::yield_now();
            }
            let plan = app.file_actions.preview.take().unwrap();
            app.run_file_action(Request::Apply(plan), &ctx);
            while app.file_actions.running.is_some() && Instant::now() < until {
                app.file_actions_update(&ctx);
                std::thread::yield_now();
            }
            assert!(app.file_actions.running.is_none());
            assert!(
                app.file_actions
                    .outcome
                    .as_ref()
                    .is_some_and(|(_, error)| !error)
            );
        };

        app.open_drop_transfer(drop_for(true), &ctx);
        assert!(app.file_actions.drop_transfer.as_ref().unwrap().copy);
        finish_transfer(&mut app);
        assert_eq!(std::fs::read(&source).unwrap(), b"new");
        assert_eq!(std::fs::read(&occupied).unwrap(), b"old");
        assert_eq!(
            std::fs::read(destination.join("画像 1 (2).jpg")).unwrap(),
            b"new"
        );

        app.open_drop_transfer(drop_for(false), &ctx);
        let transfer = app.file_actions.drop_transfer.as_mut().unwrap();
        assert!(!transfer.copy);
        transfer.collision = CollisionPolicy::Replace;
        finish_transfer(&mut app);
        assert!(!source.exists());
        assert_eq!(std::fs::read(&occupied).unwrap(), b"new");

        app.run_file_action(Request::Undo, &ctx);
        let until = Instant::now() + Duration::from_secs(5);
        while app.file_actions.running.is_some() && Instant::now() < until {
            app.file_actions_update(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(std::fs::read(&source).unwrap(), b"new");
        assert_eq!(std::fs::read(&occupied).unwrap(), b"old");
        app.settings.set(Feature::DragFileTransfer, false);
        app.open_drop_transfer(drop_for(true), &ctx);
        assert!(app.file_actions.drop_transfer.is_none());
        app.open_external_drop_transfer(vec![source.clone()], destination.clone(), &ctx);
        let incoming = app.file_actions.drop_transfer.as_ref().unwrap();
        assert!(incoming.copy);
        assert_eq!(incoming.dropped.destination, destination);
        assert_eq!(incoming.dropped.files.paths, vec![source]);
    }

    #[test]
    fn drop_with_an_unused_name_runs_after_choosing_copy_or_move() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("gallery");
        std::fs::create_dir(&dest).unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(root.path().join("state")));

        for (name, copy) in [("copy.jpg", true), ("move.jpg", false)] {
            let source = root.path().join(name);
            std::fs::write(&source, b"fixture").unwrap();
            app.open_external_drop_transfer(vec![source.clone()], dest.clone(), &ctx);
            app.file_actions.drop_transfer.as_mut().unwrap().copy = copy;
            app.prepare_drop_transfer(&ctx);
            let until = Instant::now() + Duration::from_secs(5);
            while !app.file_action_ready() && Instant::now() < until {
                app.file_actions_update(&ctx);
                assert!(app.file_actions.preview.is_none());
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.file_action_ready());
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), b"fixture");
            assert_eq!(source.exists(), copy);
        }
    }

    #[test]
    fn catalog_registration_and_categories_follow_completed_operations_and_restart_undo() {
        let ctx = Context::default();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let registered = directory.path().join("registered");
        let outside = directory.path().join("outside");
        let excluded = directory.path().join("excluded");
        for folder in [&state, &registered, &outside, &excluded] {
            std::fs::create_dir(folder).unwrap();
        }
        let original = registered.join("photo.jpg");
        let copied = outside.join("photo.jpg");
        let moved = excluded.join("photo.jpg");
        let neighbor = outside.join("neighbor.jpg");
        for path in [&original, &neighbor] {
            std::fs::write(path, b"image").unwrap();
        }
        let run = |app: &mut Browser, request| {
            app.launch_file_action(request, None, &ctx);
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.file_actions.running.is_some() && Instant::now() < deadline {
                app.file_actions_update(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.file_actions.running.is_none());
            app.file_actions.outcome.as_ref().unwrap().1
        };
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        app.library.catalog.roots.insert(registered, true);
        app.library.catalog.excluded.insert(excluded.clone());
        let marks = Marks {
            stars: 4,
            categories: BTreeSet::from(["旅行|東京".to_owned()]),
            ..Marks::default()
        };
        app.library.update(&original, marks.clone());
        app.library.update(
            &copied,
            Marks {
                stars: 1,
                ..Marks::default()
            },
        );
        assert!(!run(
            &mut app,
            Request::Copy {
                sources: vec![original.clone()],
                destination: outside,
            }
        ));
        assert_eq!(app.library.marks(&copied), Some(&marks));
        assert!(app.library.catalog.files.contains(&copied));
        assert!(!app.library.catalog.includes(&neighbor));

        assert!(run(
            &mut app,
            Request::Move {
                sources: vec![original.clone(), neighbor.with_file_name("missing.jpg")],
                destination: excluded,
            }
        ));
        assert!(!original.exists());
        assert_eq!(app.library.marks(&moved), Some(&marks));
        assert!(app.library.catalog.files.contains(&moved));
        assert!(!app.library.catalog.includes(&moved));

        drop(app);
        let mut app = Browser::with_state(&ctx, None, Some(state));
        assert_eq!(app.library.marks(&moved), Some(&marks));
        assert!(!run(&mut app, Request::Undo));
        assert!(original.is_file());
        assert_eq!(app.library.marks(&original), Some(&marks));
        assert!(!app.library.catalog.files.contains(&moved));
        assert!(!app.library.catalog.files.contains(&original));
        let paths: BTreeSet<_> = crate::catalog::catalog_paths(app.library.catalog.clone(), false)
            .map(Result::unwrap)
            .collect();
        assert_eq!(paths, BTreeSet::from([original, copied]));
        assert_eq!(app.library.category_count("旅行|東京"), 2);
    }

    #[test]
    fn review_keeps_mixed_selection_and_moves_without_overwrite_or_an_extra_step() {
        use crate::settings::ReviewMark;
        use std::fs::{self, File, FileTimes};
        use std::time::SystemTime;

        let ctx = Context::default();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let accepted = directory.path().join("accepted");
        let occupied = directory.path().join("occupied");
        for folder in [&state, &accepted, &occupied] {
            fs::create_dir(folder).unwrap();
        }
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        let paths = ["last.jpg", "middle.mp4", "first.jpg", "outside.jpg"]
            .map(|name| directory.path().join(name));
        for (index, path) in paths.iter().enumerate() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            fs::write(path, &name).unwrap();
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(
                    SystemTime::UNIX_EPOCH + Duration::from_secs(4000 - index as u64 * 100),
                ))
                .unwrap();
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
        app.order = vec![0, 1, 2, 3];
        app.selected = BTreeSet::from([0, 1, 2]);
        app.settings.review_options.advance_hold = false;
        app.settings.review_options.advance_move = false;
        app.settings.review_options.destination = Some(occupied.clone());
        fs::write(occupied.join("middle.mp4"), b"existing movie").unwrap();
        app.start_review(&ctx);
        let drive = |app: &mut Browser, until: fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !until(app) && Instant::now() < deadline {
                app.update_review(&ctx);
                app.file_actions_update(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(until(app));
        };
        drive(&mut app, |app| app.review.active);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [2, 1, 0]);
        press(&mut app, &ctx, &[Key::K]);
        assert_eq!(
            app.library.marks(&paths[2]).unwrap().review,
            Some(ReviewMark::Keep)
        );
        assert_eq!(app.current_video_index(), Some(1));
        press(&mut app, &ctx, &[Key::H]);
        assert_eq!(
            app.library.marks(&paths[1]).unwrap().review,
            Some(ReviewMark::Hold)
        );
        assert_eq!(app.current_video_index(), Some(1));
        press(&mut app, &ctx, &[Key::M]);
        drive(&mut app, |app| app.file_actions.running.is_none());
        assert_eq!(
            fs::read(occupied.join("middle.mp4")).unwrap(),
            b"existing movie"
        );
        assert!(paths[1].is_file());
        assert_eq!(app.current_video_index(), Some(1));

        app.settings.review_options.destination = Some(accepted.clone());
        press(&mut app, &ctx, &[Key::M]);
        drive(&mut app, |app| app.file_actions.running.is_none());
        assert!(!paths[1].exists());
        let moved_path = accepted.join("middle.mp4");
        assert_eq!(fs::read(&moved_path).unwrap(), b"middle.mp4");
        assert!(app.review.waiting_after_removal);
        press(&mut app, &ctx, &[Key::Delete]);
        assert!(paths[0].is_file());
        press(&mut app, &ctx, &[Key::ArrowRight]);
        assert!(!app.review.waiting_after_removal);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence[viewer.position], 0);
        press(&mut app, &ctx, &[Key::Delete]);
        drive(&mut app, |app| app.file_actions.running.is_none());
        assert!(!paths[0].exists());
        assert!(paths[3].is_file());
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [2]);

        let restored = Library::load(Some(&state));
        assert_eq!(
            restored.marks(&moved_path).unwrap().review,
            Some(ReviewMark::Hold)
        );
        assert_eq!(
            restored.marks(&paths[2]).unwrap().review,
            Some(ReviewMark::Keep)
        );
        for _ in 0..2 {
            let result = file_ops::execute(&state, Request::Undo, file_ops::Options::default());
            assert!(result.error.is_none(), "{:?}", result.error);
        }
        assert!(paths[0].is_file());
        assert!(paths[1].is_file());
        assert!(!moved_path.exists());
    }

    #[test]
    fn delete_moves_files_immediately_and_slideshow_keeps_the_next_slide() {
        let ctx = Context::default();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let catalog_file = state.join("marks.json");
        let catalog = b" { \"files\" : {} } \n";
        std::fs::write(&catalog_file, catalog).unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        for name in ["first.jpg", "remove.jpg", "next.jpg", "last.jpg"] {
            let path = directory.path().join(name);
            std::fs::write(&path, name).unwrap();
            app.photos.push(Photo {
                name: name.into(),
                search_name: name.into(),
                path: Arc::from(path),
                video: false,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        app.order = vec![0, 1, 2, 3];
        let visible = ctx.load_texture(
            "visible before deletion",
            egui::ColorImage::filled([8, 8], accent_color()),
            egui::TextureOptions::LINEAR,
        );
        app.thumbs.insert(1, Some(visible.clone()));
        app.settings.slideshow_scope = SlideshowScope::All;
        app.settings.slideshow_order = SlideshowOrder::Listed;
        app.selected.insert(0);
        app.start_slideshow(&ctx);
        app.step(1, false);
        let drawn_center = |app: &mut Browser, texture_id| {
            let viewport = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    ..Default::default()
                },
                |ui| app.viewer_ui(ui),
            );
            ctx.tessellate(output.shapes, output.pixels_per_point).iter().any(|clipped| {
                matches!(&clipped.primitive, egui::epaint::Primitive::Mesh(mesh)
                    if mesh.texture_id == texture_id
                        && mesh.calc_bounds().intersect(clipped.clip_rect).contains(viewport.center()))
            })
        };
        assert!(
            drawn_center(&mut app, visible.id()),
            "the selected slide must be visible"
        );
        press(&mut app, &ctx, &[Key::ArrowRight, Key::Delete]);
        assert!(app.viewer_delete_pending());
        assert_eq!(
            app.pending_delete_frame().map(TextureHandle::id),
            Some(visible.id())
        );
        assert!(app.file_actions.pending.is_none());
        assert!(app.file_actions.preview.is_none());
        assert!(
            drawn_center(&mut app, visible.id()),
            "the old slide must still be painted while deletion runs"
        );
        let advance = |app: &mut Browser, until: fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !until(app) && Instant::now() < deadline {
                app.file_actions_update(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        advance(&mut app, |app| !app.viewer_delete_pending());
        assert_eq!(
            app.viewer
                .as_ref()
                .unwrap()
                .delete_frame
                .as_ref()
                .map(TextureHandle::id),
            Some(visible.id())
        );
        app.clear_ready_delete_frame();
        assert!(app.viewer.as_ref().unwrap().delete_frame.is_some());
        assert!(
            drawn_center(&mut app, visible.id()),
            "the old slide must still be painted after deletion while the next slide loads"
        );
        let next_texture = ctx.load_texture(
            "next slide after deletion",
            egui::ColorImage::filled([8, 8], Color32::from_rgb(40, 170, 210)),
            egui::TextureOptions::LINEAR,
        );
        app.thumbs.insert(2, Some(next_texture.clone()));
        assert!(
            drawn_center(&mut app, next_texture.id()),
            "the next slide must be painted as soon as it is ready"
        );
        assert!(app.viewer.as_ref().unwrap().delete_frame.is_none());
        let view = app.viewer.as_ref().unwrap();
        assert_eq!(view.sequence, [0, 2, 3]);
        assert_eq!(app.order, [0, 2, 3]);
        assert_eq!(view.sequence[view.position], 2);
        assert!(view.playing);
        assert_eq!(app.selected, BTreeSet::from([0]));
        assert!(!directory.path().join("remove.jpg").exists());
        assert_eq!(std::fs::read(&catalog_file).unwrap(), catalog);
        let undo = file_ops::execute(
            &state,
            Request::Undo,
            file_ops::Options { cross_volume: true },
        );
        assert!(undo.error.is_none(), "{:?}", undo.error);
        assert!(directory.path().join("remove.jpg").exists());

        app.close_viewer(&ctx);
        app.pick(0, egui::Modifiers::NONE);
        press(&mut app, &ctx, &[Key::Delete]);
        assert!(app.file_actions.running.is_some());
        assert!(app.file_actions.pending.is_none());
        advance(&mut app, |app| app.file_actions.running.is_none());
        assert_eq!(app.order, [2, 3]);
        assert_eq!(app.selected, BTreeSet::from([2]));
        assert_eq!(app.preview, Some(2));
        assert_eq!(app.anchor, Some(2));
        assert!(!directory.path().join("first.jpg").exists());
        assert!(directory.path().join("remove.jpg").exists());

        app.pick(1, egui::Modifiers::NONE);
        press(&mut app, &ctx, &[Key::Delete]);
        advance(&mut app, |app| app.file_actions.running.is_none());
        assert_eq!(app.order, [2]);
        assert_eq!(app.selected, BTreeSet::from([2]));
        assert_eq!(app.preview, Some(2));
        assert!(!directory.path().join("last.jpg").exists());

        let next = directory.path().join("next.jpg");
        let plan = file_ops::plan(
            Request::Quarantine {
                sources: vec![next.clone()],
                root: state,
                reason: "確認テスト".into(),
                session: None,
            },
            None,
        )
        .unwrap();
        app.run_file_action(Request::Apply(plan), &ctx);
        advance(&mut app, |app| app.file_actions.running.is_none());
        assert!(app.order.is_empty());
        assert!(app.selected.is_empty());
        assert!(!next.exists());
    }

    #[test]
    fn delete_failure_leaves_the_item_in_the_current_slideshow() {
        use std::os::windows::fs::OpenOptionsExt;

        let ctx = Context::default();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let path = directory.path().join("使用中.jpg");
        std::fs::write(&path, b"photo").unwrap();
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        app.photos.push(Photo {
            name: "使用中.jpg".into(),
            search_name: "使用中.jpg".into(),
            path: Arc::from(path.clone()),
            video: false,
            raw: false,
            pdf: false,
            hdr: None,
            extra: None,
        });
        app.order = vec![0];
        app.start_slideshow(&ctx);
        press(&mut app, &ctx, &[Key::Delete]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.viewer_delete_pending() && Instant::now() < deadline {
            app.file_actions_update(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            app.file_actions
                .outcome
                .as_ref()
                .is_some_and(|(_, error)| *error)
        );
        assert_eq!(app.order, [0]);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [0]);
        assert!(path.exists());
        drop(locked);

        let temporary_lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(temporary_lock);
        });
        press(&mut app, &ctx, &[Key::Delete]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.viewer_delete_pending() && Instant::now() < deadline {
            app.file_actions_update(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        release.join().unwrap();
        assert!(!path.exists());
        assert!(app.viewer.is_none());
    }

    #[test]
    fn windows_recycle_keeps_list_selection_and_slideshow_sequence_current() {
        let Some(root) = std::env::var_os("XYVIEW_TEST_RECYCLE").map(PathBuf::from) else {
            return;
        };
        let ctx = Context::default();
        let directory = tempfile::tempdir_in(root).unwrap();
        let state = directory.path().join("state");
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        app.settings.set(Feature::WindowsRecycleBin, true);
        app.settings.set(Feature::ConfirmDelete, true);
        app.settings.slideshow_order = SlideshowOrder::Listed;
        let id = fastrand::u64(..);
        let paths = ["XYView-一覧", "XYView-再生", "XYView-次の画像"]
            .map(|stem| directory.path().join(format!("{stem}-{id:016x}.jpg")));
        for path in &paths {
            std::fs::write(path, b"recycle QA").unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            app.photos.push(Photo {
                search_name: name.to_lowercase(),
                name,
                path: Arc::from(path.as_path()),
                video: false,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        let finish = |app: &mut Browser| {
            let until = Instant::now() + Duration::from_secs(5);
            while app.file_actions.running.is_some() && Instant::now() < until {
                app.file_actions_update(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.file_actions.running.is_none(), "recycle did not finish");
            assert!(
                app.file_actions
                    .outcome
                    .as_ref()
                    .is_some_and(|(_, error)| !error)
            );
        };
        app.order = vec![0, 1, 2];
        app.pick(0, egui::Modifiers::NONE);
        press(&mut app, &ctx, &[Key::Delete]);
        assert!(app.delete_confirmation_open());
        assert!(paths[0].is_file());
        assert!(app.file_actions.running.is_none());
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.delete_confirmation_ui(ui.ctx())
        });
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::Escape,
                    physical_key: Some(Key::Escape),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| app.delete_confirmation_ui(ui.ctx()),
        );
        assert!(!app.delete_confirmation_open());
        assert!(paths[0].is_file());

        app.settings.set(Feature::ConfirmDelete, false);
        press(&mut app, &ctx, &[Key::Delete]);
        finish(&mut app);
        assert!(!paths[0].exists());
        assert_eq!(app.selected, BTreeSet::from([1]));
        assert_eq!(app.preview, Some(1));
        assert_eq!(app.order, [1, 2]);

        app.settings.slideshow_scope = SlideshowScope::All;
        app.start_slideshow(&ctx);
        press(&mut app, &ctx, &[Key::Delete]);
        finish(&mut app);
        assert!(!paths[1].exists());
        assert!(paths[2].is_file());
        assert_eq!(app.order, [2]);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence, [2]);
        assert_eq!(viewer.position, 0);
        assert!(viewer.playing);
        assert!(
            file_ops::inspect_history(&state)
                .unwrap()
                .batches
                .is_empty()
        );
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_slide_delete(&mut self, ctx: &Context) {
        if !crate::qa::delete_slide() {
            return;
        }
        let Some(viewer) = self
            .viewer
            .as_ref()
            .filter(|viewer| viewer.slideshow_mode && viewer.playing)
        else {
            return;
        };
        let Some(probe) = self.probe.as_mut() else {
            return;
        };
        let current = viewer.sequence[viewer.position];
        let photo = &self.photos[current];
        let ready = if photo.video {
            self.video_player.as_ref().is_some_and(|(index, player)| {
                *index == current && player.position() > 0.18 && player.texture.is_some()
            })
        } else {
            self.full.get(&current).is_some_and(Option::is_some)
        };
        if !ready {
            return;
        }
        if let Some((target, path)) = &probe.delete_target {
            if self.removed_from_view.contains(target)
                && !self.order.contains(target)
                && !viewer.sequence.contains(target)
                && !path.exists()
            {
                let fullscreen = ctx.input(|input| input.viewport().fullscreen == Some(true));
                probe.deleted_slide(ctx, &photo.name, fullscreen);
            }
        } else if photo.video == crate::qa::video()
            && let Some(hwnd) = self.slideshow_window.hwnd()
        {
            probe.request_slide_delete(hwnd, current, &photo.path);
        }
    }

    pub(super) fn file_drag_enabled(&self) -> bool {
        self.enabled(Feature::DragFileTransfer) || self.external_file_drag_enabled()
    }

    fn external_file_drag_enabled(&self) -> bool {
        self.archive_view.is_none()
            && self.enabled(Feature::ExternalFileDrag)
            && (self.enabled(Feature::FileCopy) || self.enabled(Feature::FileMove))
    }

    pub(super) fn start_file_drag(&self, index: usize, ctx: &Context) {
        if self.file_actions.external_drag_finished {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let preview = self
            .large_thumbs
            .get(&index)
            .and_then(Option::as_ref)
            .or_else(|| self.thumbs.get(&index).and_then(Option::as_ref))
            .cloned();
        egui::DragAndDrop::set_payload(ctx, tree::DraggedFiles { paths, preview });
    }

    pub(super) fn update_external_file_drag(&mut self, ctx: &Context) {
        use crate::shell_drag::{self, Pointer};
        use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_MOVE};

        if self.file_actions.external_drag_finished
            && ctx.input(|input| input.pointer.primary_pressed())
        {
            self.file_actions.external_drag_finished = false;
        }
        for transfer in std::mem::take(&mut self.file_actions.external_drops) {
            if transfer.folder != self.folder_ticket {
                continue;
            }
            if transfer.operation.in_progress() {
                self.file_actions.external_drops.push(transfer);
            } else {
                self.check_external_moves(transfer.files.paths.clone(), ctx);
            }
        }
        if !self.file_actions.external_drops.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        let mut missing = BTreeSet::new();
        self.file_actions
            .external_drag_checks
            .retain(|task| match task.try_recv() {
                Ok((folder, paths)) => {
                    if self.folder_ticket == folder {
                        missing.extend(paths);
                    }
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
        if !missing.is_empty() {
            let indices = self
                .order
                .iter()
                .copied()
                .filter(|index| missing.contains(self.photos[*index].path.as_ref()))
                .collect();
            self.remove_quarantined_files(&indices, true, ctx);
        }

        if !self.external_file_drag_enabled()
            || !egui::DragAndDrop::has_payload_of_type::<tree::DraggedFiles>(ctx)
        {
            return;
        }
        let Some(hwnd) = self.slideshow_window.hwnd() else {
            return;
        };
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            return;
        }
        match shell_drag::pointer(hwnd) {
            Ok(Pointer::Inside) => ctx.request_repaint_after(Duration::from_millis(16)),
            Ok(Pointer::Outside) => {
                let Some(files) = egui::DragAndDrop::take_payload::<tree::DraggedFiles>(ctx) else {
                    return;
                };
                ctx.stop_dragging();
                let copy = self.enabled(Feature::FileCopy);
                let allow = match (copy, self.enabled(Feature::FileMove)) {
                    (true, true) => DROPEFFECT_COPY | DROPEFFECT_MOVE,
                    (true, false) => DROPEFFECT_COPY,
                    (_, true) => DROPEFFECT_MOVE,
                    (false, false) => return,
                };
                self.file_actions.external_drag_finished = true;
                let result = shell_drag::drag(hwnd, &files.paths, allow);
                ctx.stop_dragging();
                egui::DragAndDrop::clear_payload(ctx);
                match result {
                    Ok(operation) if allow != DROPEFFECT_COPY => {
                        // Explorer can report COPY or NONE after an optimized move.
                        // The paths that actually disappeared determine the list update.
                        if operation.in_progress() {
                            self.file_actions.external_drops.push(ExternalDrop {
                                folder: self.folder_ticket,
                                files,
                                operation,
                            });
                            ctx.request_repaint_after(Duration::from_millis(250));
                        } else {
                            self.check_external_moves(files.paths.clone(), ctx);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        self.file_actions.outcome = Some((
                            format!("別アプリへファイルを渡せませんでした ({error})"),
                            true,
                        ))
                    }
                }
                ctx.request_repaint();
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            Ok(Pointer::Released) | Err(_) => {}
        }
    }

    fn check_external_moves(&mut self, paths: Vec<PathBuf>, ctx: &Context) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let folder = self.folder_ticket;
        let ctx = ctx.clone();
        self.file_actions.external_drag_checks.push(receiver);
        std::thread::spawn(move || {
            // The Windows destination performs the move, including optimized Explorer drops.
            let missing = paths
                .into_iter()
                .filter(|path| matches!(path.try_exists(), Ok(false)))
                .collect();
            let _ = sender.send((folder, missing));
            ctx.request_repaint();
        });
    }

    pub(super) fn paint_file_drag(&self, ctx: &Context) -> bool {
        if !self.enabled(Feature::DragFileFeedback) {
            return false;
        }
        let Some(files) = egui::DragAndDrop::payload::<tree::DraggedFiles>(ctx) else {
            return false;
        };
        let Some(pointer) = ctx.input(|input| input.pointer.latest_pos()) else {
            return false;
        };
        let modifiers = ctx.input(|input| input.modifiers);
        let label = if modifiers.ctrl && self.enabled(Feature::FileCopy) {
            "コピー"
        } else if modifiers.shift && self.enabled(Feature::FileMove) {
            "移動"
        } else {
            "ファイル"
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("file-drag-preview"),
        ));
        let title = painter.layout_no_wrap(
            format!("{} 件", files.paths.len()),
            FontId::proportional(14.0),
            text_ink(),
        );
        let subtitle =
            painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.0), muted_text());
        let size = vec2(62.0 + title.size().x.max(subtitle.size().x), 50.0);
        let bounds = ctx.content_rect().shrink(5.0);
        let offset = vec2(
            if pointer.x + 17.0 + size.x <= bounds.right() {
                17.0
            } else {
                -17.0 - size.x
            },
            if pointer.y + 18.0 + size.y <= bounds.bottom() {
                18.0
            } else {
                -18.0 - size.y
            },
        );
        let position = (pointer + offset).clamp(bounds.min, (bounds.max - size).max(bounds.min));
        let card = Rect::from_min_size(position, size);
        painter.rect_filled(
            card.translate(vec2(0.0, 3.0)),
            9.0,
            Color32::from_black_alpha(90),
        );
        painter.rect_filled(card, 9.0, tile_fill());
        painter.rect_stroke(
            card,
            9.0,
            Stroke::new(1.0, accent_color()),
            StrokeKind::Inside,
        );
        let thumb = Rect::from_min_size(position + vec2(5.0, 5.0), vec2(40.0, 40.0));
        painter.rect_filled(thumb, 5.0, surface_fill());
        if let Some(texture) = &files.preview {
            let image = texture.size_vec2();
            let fit = (thumb.width() / image.x).min(thumb.height() / image.y);
            painter.image(
                texture.id(),
                Rect::from_center_size(thumb.center(), image * fit),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let icon = thumb.shrink(8.0);
            painter.rect_stroke(icon, 4.0, Stroke::new(1.5, text_ink()), StrokeKind::Inside);
            painter.circle_filled(icon.left_top() + vec2(7.0, 7.0), 2.0, accent_color());
            painter.add(egui::Shape::line(
                vec![
                    icon.left_bottom() + vec2(3.0, -5.0),
                    icon.center() + vec2(2.0, -1.0),
                    icon.right_bottom() + vec2(-3.0, -5.0),
                ],
                Stroke::new(1.5, text_ink()),
            ));
        }
        painter.galley(position + vec2(54.0, 7.0), title, text_ink());
        painter.galley(position + vec2(54.0, 27.0), subtitle, muted_text());
        true
    }

    pub(super) fn open_drop_transfer(&mut self, dropped: tree::FileDrop, ctx: &Context) {
        if self.enabled(Feature::DragFileTransfer) {
            self.queue_drop_transfer(dropped, ctx);
        }
    }

    pub(super) fn open_external_drop_transfer(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        ctx: &Context,
    ) {
        self.queue_drop_transfer(
            tree::FileDrop {
                files: Arc::new(tree::DraggedFiles {
                    paths,
                    preview: None,
                }),
                destination,
                copy: Some(true),
            },
            ctx,
        );
    }

    fn queue_drop_transfer(&mut self, dropped: tree::FileDrop, ctx: &Context) {
        if !self.file_action_ready()
            || dropped.files.paths.is_empty()
            || !(self.enabled(Feature::FileCopy) || self.enabled(Feature::FileMove))
        {
            return;
        }
        let copy = if self.enabled(Feature::FileCopy) && self.enabled(Feature::FileMove) {
            dropped.copy.unwrap_or(true)
        } else {
            self.enabled(Feature::FileCopy)
        };
        self.file_actions.drop_transfer = Some(DropTransfer {
            dropped,
            copy,
            collision: CollisionPolicy::KeepBoth,
        });
        ctx.request_repaint();
    }

    fn drop_transfer_ui(&mut self, ctx: &Context) {
        let can_copy = self.enabled(Feature::FileCopy);
        let can_move = self.enabled(Feature::FileMove);
        let conflicts = self.enabled(Feature::DragTransferConflicts);
        let Some(transfer) = self.file_actions.drop_transfer.as_mut() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        egui::Window::new("ドロップしたファイル")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(format!("{} 件", transfer.dropped.files.paths.len()));
                ui.label(transfer.dropped.destination.display().to_string());
                ui.horizontal(|ui| {
                    if can_copy {
                        ui.selectable_value(&mut transfer.copy, true, "コピー");
                    }
                    if can_move {
                        ui.selectable_value(&mut transfer.copy, false, "移動");
                    }
                });
                if conflicts {
                    egui::ComboBox::from_label("同名ファイルがある場合")
                        .selected_text(transfer.collision.label())
                        .show_ui(ui, |ui| {
                            for policy in [
                                CollisionPolicy::KeepBoth,
                                CollisionPolicy::Replace,
                                CollisionPolicy::Skip,
                            ] {
                                ui.selectable_value(
                                    &mut transfer.collision,
                                    policy,
                                    policy.label(),
                                );
                            }
                        });
                    if transfer.collision == CollisionPolicy::Replace {
                        ui.label("上書き前のファイルは操作履歴から復元できます。");
                    }
                }
                apply = ui
                    .button(if transfer.copy {
                        "コピーを実行"
                    } else {
                        "移動を実行"
                    })
                    .clicked();
            });
        if apply {
            self.prepare_drop_transfer(ctx);
        } else if !open {
            self.file_actions.drop_transfer = None;
        }
    }

    fn prepare_drop_transfer(&mut self, ctx: &Context) {
        if let Some(transfer) = self.file_actions.drop_transfer.take()
            && let Some(root) = self.state.clone()
        {
            let sources = transfer.dropped.files.paths.clone();
            let destination = transfer.dropped.destination;
            let request = if transfer.copy {
                Request::Copy {
                    sources,
                    destination,
                }
            } else {
                Request::Move {
                    sources,
                    destination,
                }
            };
            self.start_planning(ctx, true, move || {
                file_ops::plan_drop(request, &root, transfer.collision)
            });
        }
    }

    pub(super) fn viewer_delete_pending(&self) -> bool {
        self.file_actions
            .confirm_delete
            .as_ref()
            .is_some_and(|prompt| prompt.viewer)
            || self
                .file_actions
                .direct_delete
                .as_ref()
                .is_some_and(|delete| delete.viewer)
            || self.file_actions.reserved.as_ref().is_some_and(|request| {
                self.viewer.as_ref().is_some_and(|viewer| {
                    request
                        .moves
                        .contains_key(self.photos[viewer.sequence[viewer.position]].path.as_ref())
                })
            })
    }

    pub(super) fn reserved_plan_running(&self) -> bool {
        self.file_actions.reserved.is_some()
    }

    pub(super) fn notify_reserved_move(&mut self, message: String, error: bool, ctx: &Context) {
        self.show_delete_feedback(message, error, ctx);
    }

    pub(super) fn run_reserved_plan(&mut self, plan: Plan, ctx: &Context) {
        if !self.file_action_ready()
            || !self.enabled(Feature::ReservedMoves)
            || !self.enabled(Feature::FileMove)
            || self.comparison.is_some()
        {
            return;
        }
        let moves: BTreeMap<_, _> = plan
            .items
            .iter()
            .filter(|item| item.included)
            .map(|item| {
                (
                    item.source.clone(),
                    (item.destination.clone(), item.related),
                )
            })
            .collect();
        let video = self
            .video_player
            .as_ref()
            .is_some_and(|(index, _)| moves.contains_key(self.photos[*index].path.as_ref()));
        let player = if video {
            self.video_player.take().map(|(_, player)| player.stop())
        } else {
            None
        };
        self.file_actions.reserved = Some(ReservedExecution {
            folder: self.folder_ticket,
            moves,
        });
        self.launch_file_action(Request::Apply(plan), player, ctx);
    }

    pub(super) fn pending_delete_frame(&self) -> Option<&TextureHandle> {
        let operation = self.file_actions.direct_delete.as_ref()?;
        (operation.folder == self.folder_ticket && operation.viewer)
            .then_some(operation.frame.as_ref())
            .flatten()
    }

    pub(super) fn delete_displayed_file(&mut self, ctx: &Context) {
        if self.review.waiting_after_removal || self.review_projects.creating_project() {
            return;
        }
        self.clear_ready_delete_frame();
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        if viewer.delete_frame.is_some() {
            return;
        }
        let feature = if viewer.slideshow_mode {
            Feature::SlideshowDelete
        } else {
            Feature::Quarantine
        };
        if !self.enabled(feature) {
            if viewer.slideshow_mode {
                let message = format!(
                    "機能設定で「{}」をオンにすると削除できます",
                    feature.label()
                );
                self.show_delete_feedback(message, true, ctx);
            }
            return;
        }
        self.delete_immediately(vec![viewer.sequence[viewer.position]], true, ctx);
    }

    fn delete_immediately(&mut self, indices: Vec<usize>, viewer: bool, ctx: &Context) {
        if self.enabled(Feature::ConfirmDelete) {
            if !indices.is_empty() && self.file_action_ready() {
                self.file_actions.confirm_delete = Some(DeletePrompt {
                    folder: self.folder_ticket,
                    viewer,
                    indices,
                    target: self.delete_target(),
                });
                ctx.request_repaint();
            }
            return;
        }
        self.remove_immediately(indices, viewer, self.delete_target(), None, ctx);
    }

    fn delete_target(&self) -> RemovalTarget {
        if self.enabled(Feature::WindowsRecycleBin) && !self.review.active {
            RemovalTarget::RecycleBin
        } else {
            RemovalTarget::Quarantine
        }
    }

    pub(super) fn delete_target_label(&self) -> &'static str {
        self.delete_target().label()
    }

    pub(super) fn delete_confirmation_open(&self) -> bool {
        self.file_actions.confirm_delete.is_some()
    }

    pub(super) fn delete_confirmation_ui(&mut self, ctx: &Context) {
        let Some(prompt) = self.file_actions.confirm_delete.as_ref() else {
            return;
        };
        if prompt.folder != self.folder_ticket {
            self.file_actions.confirm_delete = None;
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("confirm-delete")).show(ctx, |ui| {
            ui.heading(format!("{}へ移動", prompt.target.label()));
            if let [index] = prompt.indices.as_slice() {
                ui.add(egui::Label::new(&self.photos[*index].name).wrap());
            } else {
                ui.label(format!("選んだ{}件のファイル", prompt.indices.len()));
            }
            ui.horizontal(|ui| {
                (
                    ui.button("キャンセル").clicked(),
                    ui.button("移動する").clicked(),
                )
            })
            .inner
        });
        let (cancel, accept) = modal.inner;
        if accept {
            if let Some(prompt) = self.file_actions.confirm_delete.take() {
                self.remove_immediately(prompt.indices, prompt.viewer, prompt.target, None, ctx);
            }
        } else if cancel || modal.should_close() {
            self.file_actions.confirm_delete = None;
            ctx.request_repaint();
        }
    }

    pub(super) fn move_displayed_for_review(&mut self, destination: PathBuf, ctx: &Context) {
        let Some(viewer) = &self.viewer else { return };
        let index = viewer.sequence[viewer.position];
        if self.photos[index].path.parent() == Some(destination.as_path()) {
            self.show_delete_feedback("このファイルは登録したフォルダにあります".into(), true, ctx);
            return;
        }
        self.remove_immediately(
            vec![index],
            true,
            RemovalTarget::ReviewDestination,
            Some(destination),
            ctx,
        );
    }

    pub(super) fn move_selection_from_stream_deck(&mut self, destination: PathBuf, ctx: &Context) {
        let indices = self
            .order
            .iter()
            .copied()
            .filter(|index| self.selected.contains(index))
            .collect();
        self.remove_immediately(
            indices,
            false,
            RemovalTarget::ReviewDestination,
            Some(destination),
            ctx,
        );
    }

    fn remove_immediately(
        &mut self,
        indices: Vec<usize>,
        viewer: bool,
        target: RemovalTarget,
        destination: Option<PathBuf>,
        ctx: &Context,
    ) {
        if indices.is_empty() {
            return;
        }
        if !viewer && !self.file_action_ready() {
            return;
        }
        if self.file_actions.running.is_some()
            || self.file_actions.planning.is_some()
            || self.file_actions.preview.is_some()
            || self.file_actions.pending.is_some()
        {
            if viewer {
                self.show_delete_feedback("別のファイル操作を実行中です".into(), true, ctx);
            }
            return;
        }
        let Some(root) = self.state.clone() else {
            self.show_delete_feedback(
                "ファイル操作の履歴を保存できる場所が見つかりません".into(),
                true,
                ctx,
            );
            return;
        };
        let sources: Vec<_> = indices
            .into_iter()
            .map(|index| (index, self.photos[index].path.to_path_buf()))
            .collect();
        let paths = sources.iter().map(|(_, path)| path.clone()).collect();
        let frame = viewer
            .then(|| {
                let index = sources[0].0;
                self.video_player
                    .as_ref()
                    .filter(|(current, _)| *current == index)
                    .and_then(|(_, player)| player.texture.as_ref())
                    .or_else(|| {
                        self.animation_for(index)
                            .and_then(|player| player.texture.as_ref())
                    })
                    .or_else(|| self.full.get(&index).and_then(Option::as_ref))
                    .or_else(|| self.thumbs.get(&index).and_then(Option::as_ref))
                    .cloned()
            })
            .flatten();
        let player = if viewer {
            self.video_player.take().map(|(_, player)| player.stop())
        } else {
            None
        };
        self.file_actions.direct_delete = Some(DirectDelete {
            folder: self.folder_ticket,
            viewer,
            sources,
            frame,
            target,
        });
        let request = match destination {
            Some(destination) => Request::Move {
                sources: paths,
                destination,
            },
            None if matches!(target, RemovalTarget::RecycleBin) => Request::Recycle(paths),
            None => Request::Quarantine {
                sources: paths,
                root,
                reason: String::new(),
                session: self.current_quarantine_session(),
            },
        };
        self.launch_file_action(request, player, ctx);
    }

    fn remove_quarantined_files(
        &mut self,
        indices: &BTreeSet<usize>,
        select_next: bool,
        ctx: &Context,
    ) {
        if indices.is_empty() {
            return;
        }
        self.review_projects.record_removed(indices);
        self.scroll_anchor.before_deletion(&self.order, indices);
        let replacement = if select_next
            && self.viewer.is_none()
            && self.comparison.is_none()
            && self.selected.iter().all(|index| indices.contains(index))
        {
            let focus = self
                .preview
                .filter(|index| indices.contains(index))
                .or_else(|| self.anchor.filter(|index| indices.contains(index)));
            self.order
                .iter()
                .position(|index| Some(*index) == focus)
                .or_else(|| self.order.iter().position(|index| indices.contains(index)))
                .and_then(|position| {
                    let next = self.order[position + 1..].iter();
                    let previous = self.order[..position].iter().rev();
                    next.chain(previous)
                        .copied()
                        .find(|index| !indices.contains(index))
                })
        } else {
            None
        };
        self.removed_from_view.extend(indices);
        self.order.retain(|item| !indices.contains(item));
        if self.collapse_photo_sets() {
            self.sort_and_filter();
        } else if self.grouping.active() {
            self.apply_group_order();
        }
        self.selected.retain(|item| !indices.contains(item));
        if self.anchor.is_some_and(|index| indices.contains(&index)) {
            self.anchor = None;
        }
        if self.preview.is_some_and(|index| indices.contains(&index)) {
            self.preview = self
                .order
                .iter()
                .copied()
                .find(|index| self.selected.contains(index));
            self.category_input.clear();
        }
        if let Some(next) = replacement {
            self.selected.insert(next);
            self.preview = Some(next);
            self.anchor = Some(next);
            self.category_input.clear();
        }
        self.photo_rows.clear_layout();
        for index in indices {
            self.photo_rows.forget_aspect(*index);
            self.thumbs.remove(index);
            self.large_thumbs.remove(index);
            self.full.remove(index);
        }
        let repeat = self.enabled(Feature::Repeat) && self.settings.repeat;
        if let Some(viewer) = &mut self.viewer {
            let removed_current = indices.contains(&viewer.sequence[viewer.position]);
            let removed_before = viewer.sequence[..viewer.position]
                .iter()
                .filter(|item| indices.contains(item))
                .count();
            viewer.sequence.retain(|item| !indices.contains(item));
            viewer.position -= removed_before;
            if viewer.sequence.is_empty() {
                self.close_viewer(ctx);
            } else if removed_current {
                if viewer.position == viewer.sequence.len() {
                    if repeat {
                        viewer.position = 0;
                    } else {
                        viewer.position -= 1;
                        viewer.playing = false;
                        viewer.finished = true;
                    }
                }
                viewer.deadline = None;
                viewer.pan = Vec2::ZERO;
                viewer.frame_at = Some(Instant::now() - SLIDE_FADE);
                self.video_player = None;
                self.animation_player = None;
            }
        }
        self.prioritize_view();
        ctx.request_repaint();
    }

    pub(super) fn open_default_app(&mut self, path: &Path) {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{PCWSTR, w};
        let filename: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(filename.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        }
        .0 as isize;
        if result <= 32 {
            self.file_actions.outcome = Some((
                format!("Windowsの既定のアプリで開けませんでした（{result}）"),
                true,
            ));
        }
    }

    pub(super) fn organize_commands(&mut self, ui: &mut Ui) {
        if !(self.enabled(Feature::FileMove)
            || self.enabled(Feature::Quarantine)
            || self.enabled(Feature::FileCopy)
            || self.enabled(Feature::FileClipboard)
            || self.enabled(Feature::FileRename)
            || self.enabled(Feature::FileTimestamps)
            || self.enabled(Feature::BatchRename)
            || self.enabled(Feature::CreateFolder)
            || self.enabled(Feature::RenameFolder)
            || self.enabled(Feature::UndoFileOps)
            || self.enabled(Feature::FileHistory))
        {
            return;
        }
        if self.enabled(Feature::FileTimestamps)
            && ui
                .add_enabled(
                    !self.selected.is_empty(),
                    egui::Button::new("更新日時を変更…"),
                )
                .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::FileTimestamps))
                .clicked()
        {
            self.open_timestamp_editor();
            ui.close();
        }
        if self.enabled(Feature::RenameFolder) {
            if let Some(source) = self
                .folder
                .clone()
                .filter(|path| path.file_name().is_some())
            {
                if ui.button("このフォルダの名前を変更…").clicked() {
                    let name = source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    self.file_actions.pending = Some(Request::RenameFolder { source, name });
                    self.file_actions.include_related = false;
                    ui.close();
                }
            }
        }
        if let Some(parent) = self
            .folder
            .clone()
            .filter(|_| self.enabled(Feature::CreateFolder))
        {
            if ui.button("新しいフォルダ…").clicked() {
                self.file_actions.pending = Some(Request::CreateFolder {
                    parent,
                    name: String::new(),
                });
                self.file_actions.include_related = false;
                ui.close();
            }
        }
        let paths = self.selected_paths();
        self.organize_file_commands(ui, &paths);
        if self.enabled(Feature::BatchRename)
            && ui
                .add_enabled(
                    paths.len() > 1 && self.file_action_ready(),
                    egui::Button::new("一括改名…"),
                )
                .clicked()
        {
            self.open_batch_rename(paths.clone());
            ui.close();
        }
        if self.enabled(Feature::FileClipboard) {
            if self.enabled(Feature::FileMove)
                && ui
                    .add_enabled(!paths.is_empty(), egui::Button::new("切り取り"))
                    .clicked()
            {
                self.set_file_clipboard(paths.clone(), true);
                ui.close();
            }
            if self.enabled(Feature::FileCopy)
                && ui
                    .add_enabled(!paths.is_empty(), egui::Button::new("コピー"))
                    .clicked()
            {
                self.set_file_clipboard(paths, false);
                ui.close();
            }
            if ui
                .add_enabled(
                    self.can_paste_files(),
                    egui::Button::new("ここに貼り付ける…"),
                )
                .clicked()
            {
                self.file_actions.pending = self.paste_request();
                self.file_actions.include_related = false;
                ui.close();
            }
        }
        if self.enabled(Feature::UndoFileOps)
            && ui
                .add_enabled(
                    self.file_actions.running.is_none() && self.file_actions.planning.is_none(),
                    egui::Button::new("直前のファイル操作を取り消す"),
                )
                .clicked()
        {
            self.run_file_action(Request::Undo, ui.ctx());
            ui.close();
        }
        if self.enabled(Feature::FileHistory) {
            if ui.button("操作履歴…").clicked() {
                self.open_file_history(false, ui.ctx());
                ui.close();
            }
            if self.enabled(Feature::QuarantineFilter) && ui.button("廃棄保管の履歴…").clicked()
            {
                self.open_file_history(true, ui.ctx());
                ui.close();
            }
        }
    }

    fn set_file_clipboard(&mut self, paths: Vec<PathBuf>, cut: bool) {
        if !paths.is_empty() {
            let published = self
                .slideshow_window
                .hwnd()
                .filter(|_| self.enabled(Feature::SystemFileClipboard))
                .and_then(|window| shell_clipboard::write(window, &paths, cut).ok());
            self.file_actions.clipboard = Some(FileClipboard {
                paths,
                cut,
                sequence: published.unwrap_or_else(shell_clipboard::sequence),
                published: published.is_some(),
            });
        }
    }

    fn can_paste_files(&self) -> bool {
        self.folder.is_some()
            && self.file_actions.running.is_none()
            && self.file_actions.planning.is_none()
            && (self.enabled(Feature::FileMove) || self.enabled(Feature::FileCopy))
            && (self.file_actions.clipboard.as_ref().is_some_and(|clip| {
                !self.enabled(Feature::SystemFileClipboard)
                    || clip.sequence == shell_clipboard::sequence()
            }) || self.enabled(Feature::SystemFileClipboard) && shell_clipboard::has_files())
    }

    fn paste_request(&self) -> Option<Request> {
        if !self.can_paste_files() {
            return None;
        }
        let destination = self.folder.clone()?;
        let shared = self.enabled(Feature::SystemFileClipboard);
        let local = self
            .file_actions
            .clipboard
            .as_ref()
            .filter(|clip| !shared || clip.sequence == shell_clipboard::sequence());
        let (paths, cut) = if let Some(local) = local {
            (local.paths.clone(), local.cut)
        } else if shared {
            shell_clipboard::read()?
        } else {
            return None;
        };
        match cut {
            true if self.enabled(Feature::FileMove) => Some(Request::Move {
                sources: paths,
                destination,
            }),
            false if self.enabled(Feature::FileCopy) => Some(Request::Copy {
                sources: paths,
                destination,
            }),
            _ => None,
        }
    }

    pub(super) fn uses_file_clipboard(&self) -> bool {
        self.enabled(Feature::Keyboard)
            && self.enabled(Feature::FileClipboard)
            && !self.keyboard_editing
            && !self.help_open
            && !self.settings_open
            && !self.export_dialog
            && self.viewer.is_none()
            && self.comparison.is_none()
            && self.file_actions.pending.is_none()
            && self.file_actions.preview.is_none()
    }

    pub(super) fn file_shortcut(&mut self, action: crate::shortcuts::Action, ctx: &Context) {
        use crate::shortcuts::Action::*;
        match action {
            Cut | Copy if self.uses_file_clipboard() => {
                let cut = action == Cut;
                if self.enabled(if cut {
                    Feature::FileMove
                } else {
                    Feature::FileCopy
                }) {
                    self.set_file_clipboard(self.selected_paths(), cut);
                }
            }
            Paste if self.uses_file_clipboard() => {
                self.file_actions.pending = self.paste_request();
                self.file_actions.include_related = false;
            }
            UndoFiles if self.enabled(Feature::UndoFileOps) && self.file_action_ready() => {
                self.run_file_action(Request::Undo, ctx);
            }
            History if self.enabled(Feature::FileHistory) => self.open_file_history(false, ctx),
            Rename
                if self.enabled(Feature::FileRename)
                    && self.selected.len() == 1
                    && self.file_action_ready() =>
            {
                if let Some(source) = self.selected_paths().pop() {
                    let name = source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    self.file_actions.pending = Some(Request::Rename { source, name });
                    self.file_actions.include_related = self.enabled(Feature::RelatedFiles);
                }
            }
            BatchRename
                if self.enabled(Feature::BatchRename)
                    && self.selected.len() > 1
                    && self.file_action_ready() =>
            {
                self.open_batch_rename(self.selected_paths());
            }
            Quarantine if self.enabled(Feature::Quarantine) => self.delete_immediately(
                self.order
                    .iter()
                    .copied()
                    .filter(|index| self.selected.contains(index))
                    .collect(),
                false,
                ctx,
            ),
            _ => {}
        }
    }

    fn choose_file_destination(&self, title: &str) -> Option<PathBuf> {
        let mut picker = rfd::FileDialog::new().set_title(title);
        if let Some(folder) = &self.folder {
            picker = picker.set_directory(folder);
        }
        picker.pick_folder()
    }

    fn organize_file_commands(&mut self, ui: &mut Ui, paths: &[PathBuf]) {
        for item in ContextItem::FILE_OPERATIONS {
            self.organize_file_command(ui, item, paths);
        }
    }

    pub(super) fn organize_file_command(
        &mut self,
        ui: &mut Ui,
        item: ContextItem,
        paths: &[PathBuf],
    ) {
        let feature = match item {
            ContextItem::Rename => Feature::FileRename,
            ContextItem::Move => Feature::FileMove,
            ContextItem::Copy => Feature::FileCopy,
            ContextItem::Quarantine if self.state.is_some() => Feature::Quarantine,
            _ => return,
        };
        if !self.enabled(feature) {
            return;
        }
        let available = self.file_actions.running.is_none()
            && self.file_actions.planning.is_none()
            && !paths.is_empty()
            && (item != ContextItem::Rename || paths.len() == 1);
        let response = ui.add_enabled(available, egui::Button::new(item.label()));
        let response = if item == ContextItem::Quarantine {
            response.on_hover_text("元のフォルダからXYViewの保管先へ移し、操作履歴から復元できます")
        } else {
            response
        };
        if !response.clicked() {
            return;
        }
        let request = match item {
            ContextItem::Rename => {
                let source = paths[0].clone();
                let name = source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                Some(Request::Rename { source, name })
            }
            ContextItem::Move => {
                self.choose_file_destination("ファイルの移動先を選ぶ")
                    .map(|destination| Request::Move {
                        sources: paths.to_owned(),
                        destination,
                    })
            }
            ContextItem::Copy => self
                .choose_file_destination("ファイルのコピー先を選ぶ")
                .map(|destination| Request::Copy {
                    sources: paths.to_owned(),
                    destination,
                }),
            ContextItem::Quarantine => self.state.clone().map(|root| Request::Quarantine {
                sources: paths.to_owned(),
                root,
                reason: String::new(),
                session: self.current_quarantine_session(),
            }),
            _ => None,
        };
        if let Some(request) = request {
            self.file_actions.pending = Some(request);
            self.file_actions.include_related =
                item == ContextItem::Quarantine && self.enabled(Feature::RelatedFiles);
        }
        ui.close();
    }

    fn run_file_action(&mut self, request: Request, ctx: &Context) {
        if let Request::Apply(plan) = &request
            && plan.quarantine.is_some()
            && self.file_actions.running.is_none()
        {
            let paths: BTreeSet<_> = plan
                .items
                .iter()
                .filter(|item| item.included)
                .map(|item| item.source.as_path())
                .collect();
            let sources = self
                .photos
                .iter()
                .enumerate()
                .filter_map(|(index, photo)| {
                    paths
                        .contains(photo.path.as_ref())
                        .then(|| (index, photo.path.to_path_buf()))
                })
                .collect();
            self.file_actions.direct_delete = Some(DirectDelete {
                folder: self.folder_ticket,
                viewer: false,
                sources,
                frame: None,
                target: RemovalTarget::Quarantine,
            });
        }
        self.launch_file_action(request, None, ctx);
    }

    fn launch_file_action(
        &mut self,
        request: Request,
        video: Option<std::thread::JoinHandle<()>>,
        ctx: &Context,
    ) {
        let Some(root) = self.state.clone() else {
            self.file_actions.outcome = Some((
                "ファイル操作の履歴を保存できる場所が見つかりません".into(),
                true,
            ));
            return;
        };
        if self.file_actions.running.is_some() {
            return;
        }
        let (send, receive) = mpsc::sync_channel(1);
        self.file_actions.running = Some(receive);
        self.file_actions.outcome = None;
        self.file_actions.delete_feedback_until = None;
        let ctx = ctx.clone();
        let options = file_ops::Options {
            cross_volume: self.enabled(Feature::CrossVolumeMove),
        };
        let intake_check = self.enabled(Feature::IntakeCheck);
        let catalog = (self.enabled(Feature::CatalogFolders)
            && self.enabled(Feature::CatalogFileFollow))
        .then(|| {
            let mut catalog = self.library.catalog.clone();
            if !self.enabled(Feature::CatalogExclusions) {
                catalog.excluded.clear();
            }
            catalog
        });
        std::thread::spawn(move || {
            if let Some(video) = video {
                let _ = video.join();
            }
            let reference = intake_check
                .then(|| crate::intake_check::ImportReference::from_request(&request))
                .flatten();
            let mut report = file_ops::execute_with_catalog(&root, request, options, catalog);
            report.import_reference = reference;
            let _ = send.send(report);
            ctx.request_repaint();
        });
    }

    fn prepare_file_action(
        &mut self,
        request: Request,
        include_related: bool,
        suffix: Option<String>,
        ctx: &Context,
    ) {
        let extensions = include_related.then(|| self.settings.related_extensions.clone());
        self.prepare_review(ctx, move || match suffix {
            Some(suffix) => {
                file_ops::plan_copy_with_suffix(request, extensions.as_deref(), &suffix)
            }
            None => file_ops::plan(request, extensions.as_deref()),
        });
    }

    pub(super) fn file_action_ready(&self) -> bool {
        self.file_actions.running.is_none()
            && self.file_actions.planning.is_none()
            && self.file_actions.preview.is_none()
            && self.file_actions.pending.is_none()
            && self.file_actions.confirm_delete.is_none()
            && self.file_actions.drop_transfer.is_none()
            && self.state.is_some()
    }

    pub(super) fn prepare_review(
        &mut self,
        ctx: &Context,
        prepare: impl FnOnce() -> std::io::Result<Plan> + Send + 'static,
    ) {
        self.start_planning(ctx, false, prepare);
    }

    fn start_planning(
        &mut self,
        ctx: &Context,
        apply_clear_drop: bool,
        prepare: impl FnOnce() -> std::io::Result<Plan> + Send + 'static,
    ) {
        let (send, receive) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.file_actions.planning = Some(Planning {
            result: receive,
            apply_clear_drop,
        });
        self.file_actions.outcome = None;
        std::thread::spawn(move || {
            let _ = send.send(prepare());
            ctx.request_repaint();
        });
    }

    pub(super) fn prepare_photo_set_action(
        &mut self,
        ctx: &Context,
        prepare: impl FnOnce() -> std::io::Result<Plan> + Send + 'static,
    ) {
        if !self.file_action_ready() {
            return;
        }
        self.file_actions.photo_set_ui = true;
        self.prepare_review(ctx, prepare);
    }

    pub(super) fn open_photo_set_history(&mut self, ctx: &Context) {
        self.photo_sets.dismiss();
        self.file_actions.photo_set_ui = true;
        self.open_file_history(false, ctx);
    }

    pub(super) fn photo_set_file_actions_visible(&self) -> bool {
        self.file_actions.photo_set_ui
            && (self.file_actions.planning.is_some()
                || self.file_actions.preview.is_some()
                || self.file_actions.running.is_some()
                || self.file_actions.outcome.is_some()
                || self.file_actions.history_open)
    }

    pub(super) fn file_actions_update(&mut self, ctx: &Context) {
        if let Some(pending) = &self.file_actions.history_read {
            match pending.try_recv() {
                Ok(result) => {
                    self.file_actions.history = Some(result);
                    self.file_actions.history_read = None;
                }
                Err(TryRecvError::Disconnected) => self.file_actions.history_read = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(planning) = &self.file_actions.planning {
            let completed = match planning.result.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(std::io::Error::other(
                    "ファイル操作の対象を確認できませんでした",
                ))),
            };
            if let Some(completed) = completed {
                let apply_clear_drop = planning.apply_clear_drop;
                self.file_actions.planning = None;
                match completed {
                    Ok(plan) if apply_clear_drop && !plan.requires_drop_preview() => {
                        self.run_file_action(Request::Apply(plan), ctx);
                    }
                    Ok(plan) => self.file_actions.preview = Some(plan),
                    Err(error) => self.file_actions.outcome = Some((error.to_string(), true)),
                }
            }
        }
        let Some(running) = &self.file_actions.running else {
            return;
        };
        let mut result = match running.try_recv() {
            Ok(report) => report,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Report {
                error: Some("ファイル操作を完了できませんでした".into()),
                ..Default::default()
            },
        };
        self.file_actions.running = None;
        if let Some(reference) = result.import_reference.take() {
            self.intake_check.last_import = Some(Arc::new(reference));
        }
        let reserved = self.file_actions.reserved.take();
        let handled_by_reservations = reserved.is_some() && self.reserved_moves.visible();
        let reserved_updated = reserved
            .as_ref()
            .is_some_and(|request| request.folder == self.folder_ticket);
        let reserved_completion = reserved.map(|reserved| {
            let sources: BTreeMap<_, _> = result
                .changes
                .iter()
                .filter_map(|change| {
                    reserved
                        .moves
                        .get(&change.source)
                        .filter(|(destination, _)| destination == &change.destination)
                        .map(|(_, related)| (change.source.as_path(), *related))
                })
                .collect();
            let completed = sources
                .iter()
                .filter(|(_, related)| !**related)
                .map(|(source, _)| source.to_path_buf())
                .collect::<Vec<_>>();
            if reserved_updated && !sources.is_empty() {
                let removed = self
                    .photos
                    .iter()
                    .enumerate()
                    .filter_map(|(index, photo)| {
                        sources.contains_key(photo.path.as_ref()).then_some(index)
                    })
                    .collect();
                self.remove_quarantined_files(&removed, true, ctx);
            }
            (completed, sources.len())
        });
        let direct_delete = self.file_actions.direct_delete.take();
        let already_updated = direct_delete
            .as_ref()
            .is_some_and(|delete| delete.folder == self.folder_ticket);
        let mut deleted = 0;
        if let Some(delete) = direct_delete.as_ref().filter(|_| already_updated) {
            let moved: BTreeSet<_> = result
                .changes
                .iter()
                .map(|change| change.source.as_path())
                .chain(result.recycled.iter().map(PathBuf::as_path))
                .collect();
            let removed = delete
                .sources
                .iter()
                .filter_map(|(index, path)| moved.contains(path.as_path()).then_some(*index))
                .collect::<BTreeSet<_>>();
            deleted = removed.len();
            self.remove_quarantined_files(&removed, !delete.viewer, ctx);
            if delete.viewer
                && let Some(viewer) = self.viewer.as_mut()
            {
                if deleted > 0 {
                    viewer.delete_frame.clone_from(&delete.frame);
                    if self.review.active {
                        let options = &self.settings.review_options;
                        self.review.waiting_after_removal =
                            if matches!(delete.target, RemovalTarget::ReviewDestination) {
                                !options.advance_move
                            } else {
                                !options.advance_quarantine
                            };
                    }
                }
            }
        }
        let count = result.changes.len()
            + result.copies.len()
            + result.created.len()
            + result.recycled.len();
        let window = self
            .slideshow_window
            .hwnd()
            .filter(|_| self.enabled(Feature::SystemFileClipboard));
        if let Some(clip) = self.file_actions.clipboard.as_mut().filter(|clip| clip.cut) {
            let moved: BTreeSet<_> = result
                .changes
                .iter()
                .map(|change| &change.source)
                .chain(&result.recycled)
                .collect();
            let before = clip.paths.len();
            clip.paths.retain(|path| !moved.contains(path));
            if clip.paths.len() < before
                && clip.published
                && clip.sequence == shell_clipboard::sequence()
            {
                if let Some(window) = window {
                    if clip.paths.is_empty() {
                        shell_clipboard::clear_if_current(window, clip.sequence);
                    } else if let Ok(sequence) =
                        shell_clipboard::rewrite_cut(window, clip.sequence, &clip.paths)
                    {
                        clip.sequence = sequence;
                    }
                }
            }
            if clip.paths.is_empty() {
                self.file_actions.clipboard = None;
            }
        }
        let mut folder_changed = false;
        let mut recent_changed = false;
        let mut library_changed = false;
        if !result.recycled.is_empty() {
            let recycled: BTreeSet<_> = result.recycled.iter().collect();
            let before = self.settings.recent_files.len();
            self.settings
                .recent_files
                .retain(|path| !recycled.contains(path));
            recent_changed = self.settings.recent_files.len() != before;
        }
        let recursive = self.enabled(Feature::Recursive) && self.settings.recursive;
        let reserved_destination_visible = reserved_updated
            && (self.collection_open()
                || self.folder.as_ref().is_some_and(|folder| {
                    result.changes.iter().any(|change| {
                        change.destination.parent() == Some(folder.as_path())
                            || recursive && change.destination.starts_with(folder)
                    })
                }));
        for change in result.changes {
            if change.folder {
                self.relocate_folder_paths(&change.source, &change.destination);
                folder_changed = true;
            } else {
                library_changed |= self.library.relocate(&change.source, &change.destination);
                if self.settings.recent_files.contains(&change.source) {
                    let quarantined = self.state.as_deref().is_some_and(|state| {
                        change
                            .destination
                            .starts_with(file_ops::quarantine_folder(state))
                    });
                    self.settings.recent_files.retain(|path| {
                        path != &change.source && (quarantined || path != &change.destination)
                    });
                    if !quarantined {
                        self.settings.remember_file(&change.destination);
                    }
                    recent_changed = true;
                }
            }
        }
        for (from, to) in result.copies {
            library_changed |= self.library.copy_marks(&from, &to);
        }
        for (path, registered) in result.catalog_files {
            library_changed |= self.library.catalog.set_registered_file(&path, registered);
        }
        let mut error = result.error;
        if count > 0 {
            if folder_changed || recent_changed {
                self.persist();
            }
            if (folder_changed || library_changed || self.write_marks_at.is_some())
                && let Err(save) = self.save_library()
            {
                self.write_marks_at = Some(Instant::now() + Duration::from_secs(1));
                error.get_or_insert_with(|| format!("評価・カテゴリの保存に失敗しました ({save})"));
            }
            if !already_updated
                && (!reserved_updated || reserved_destination_visible)
                && self.viewer.is_none()
                && self.comparison.is_none()
            {
                self.refresh(ctx);
            }
        }
        if let Some((completed, processed)) = reserved_completion {
            self.reserved_moves
                .finish(completed, processed, error.clone(), ctx);
        }
        let description = direct_delete.as_ref().map(|action| action.target.label());
        let message = match &error {
            Some(message) if count == 0 && description.is_some() => {
                format!(
                    "{}へ移動できませんでした。\n{message}",
                    description.unwrap_or_default()
                )
            }
            Some(message) if count == 0 => message.clone(),
            Some(message) => format!("{count} 件を処理しました。{message}"),
            None => format!("{count} 件を処理しました"),
        };
        if let Some(description) = description {
            let message = if deleted > 0 && error.is_none() {
                format!("{deleted} 件を{description}へ移動")
            } else {
                message
            };
            self.show_delete_feedback(message, error.is_some(), ctx);
        } else if !handled_by_reservations {
            self.file_actions.delete_feedback_until = None;
            self.file_actions.outcome = Some((message, error.is_some()));
        }
        if self.file_actions.history_open {
            self.load_file_history(ctx);
        }
    }

    fn show_delete_feedback(&mut self, message: String, error: bool, ctx: &Context) {
        let delay = Duration::from_secs(if error { 8 } else { 2 });
        self.file_actions.delete_feedback_until = Some(Instant::now() + delay);
        self.file_actions.outcome = Some((message, error));
        ctx.request_repaint();
    }

    pub(super) fn direct_delete_feedback(&mut self, ctx: &Context) {
        let Some(until) = self.file_actions.delete_feedback_until else {
            return;
        };
        let Some(remaining) = until.checked_duration_since(Instant::now()) else {
            self.file_actions.delete_feedback_until = None;
            self.file_actions.outcome = None;
            return;
        };
        if let Some((message, error)) = &self.file_actions.outcome {
            egui::Area::new(egui::Id::unique("file-delete-feedback"))
                .anchor(Align2::RIGHT_TOP, vec2(-16.0, 70.0))
                .order(egui::Order::Foreground)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width((ctx.content_rect().width() - 48.0).clamp(180.0, 480.0));
                        ui.label(RichText::new(message).color(if *error {
                            accent_color()
                        } else {
                            text_ink()
                        }));
                    });
                });
        }
        ctx.request_repaint_after(remaining);
    }

    fn relocate_folder_paths(&mut self, source: &Path, destination: &Path) {
        self.library.relocate_tree(source, destination);
        for path in self
            .history
            .iter_mut()
            .filter_map(|target| match target {
                BrowseTarget::Path(path) => Some(path),
                BrowseTarget::Archive(_) => None,
                BrowseTarget::Catalog(scope) => scope.folder_mut(),
                BrowseTarget::Album(_) | BrowseTarget::SmartAlbum(_) => None,
            })
            .chain(&mut self.settings.favorites)
            .chain(&mut self.settings.recent)
            .chain(&mut self.settings.recent_files)
            .chain(&mut self.settings.address_history)
            .chain(self.folder.iter_mut())
            .chain(self.list_path.iter_mut())
            .chain(self.catalog_ui.last_folder.iter_mut())
            .chain(self.catalog_ui.last_scope.folder_mut())
            .chain(
                self.catalog_scope
                    .as_mut()
                    .and_then(catalog_view::Scope::folder_mut),
            )
        {
            if let Ok(child) = path.strip_prefix(source) {
                *path = if child.as_os_str().is_empty() {
                    destination.to_owned()
                } else {
                    destination.join(child)
                };
            }
        }
        if let Some(parent) = source.parent() {
            self.tree.refresh(parent);
        }
    }

    pub(super) fn file_actions_ui(&mut self, ctx: &Context) {
        self.drop_transfer_ui(ctx);
        let mut open = true;
        let mut apply = false;
        let can_include_related = self.enabled(Feature::RelatedFiles);
        let can_suffix = self.enabled(Feature::CopySuffix);
        if let Some(request) = &mut self.file_actions.pending {
            egui::Window::new("ファイル操作")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    if can_include_related
                        && !matches!(
                            request,
                            Request::CreateFolder { .. } | Request::RenameFolder { .. }
                        )
                    {
                        ui.checkbox(
                            &mut self.file_actions.include_related,
                            "関連ファイルも対象にする",
                        );
                    }
                    let preview = can_include_related && self.file_actions.include_related;
                    let copy = matches!(request, Request::Copy { .. });
                    match request {
                        Request::Rename { name, source }
                        | Request::RenameFolder { name, source } => {
                            ui.label(source.display().to_string());
                            let response = ui.text_edit_singleline(name);
                            self.keyboard_editing |= response.has_focus();
                            apply = ui
                                .add_enabled(
                                    file_ops::valid_filename(name),
                                    egui::Button::new(if preview {
                                        "対象を確認"
                                    } else {
                                        "名前を変更"
                                    }),
                                )
                                .clicked();
                        }
                        Request::CreateFolder { parent, name } => {
                            ui.label(parent.display().to_string());
                            let response =
                                ui.add(egui::TextEdit::singleline(name).hint_text("フォルダ名"));
                            self.keyboard_editing |= response.has_focus();
                            apply = ui
                                .add_enabled(
                                    file_ops::valid_filename(name),
                                    egui::Button::new("作成する"),
                                )
                                .clicked();
                        }
                        Request::Move {
                            sources,
                            destination,
                        }
                        | Request::Copy {
                            sources,
                            destination,
                        } => {
                            let action = if copy { "コピー" } else { "移動" };
                            ui.label(format!(
                                "{} 件をこのフォルダへ{action}します",
                                sources.len()
                            ));
                            ui.label(destination.display().to_string());
                            if copy && can_suffix {
                                ui.checkbox(
                                    &mut self.settings.copy_keep_both,
                                    "同名なら接尾辞を付ける",
                                );
                                if self.settings.copy_keep_both {
                                    ui.horizontal(|ui| {
                                        ui.label("接尾辞");
                                        let entry = ui.add(
                                            egui::TextEdit::singleline(
                                                &mut self.settings.copy_suffix,
                                            )
                                            .desired_width(140.0)
                                            .hint_text(" ({n})"),
                                        );
                                        self.keyboard_editing |= entry.has_focus();
                                    });
                                }
                            }
                            let preview =
                                preview || copy && can_suffix && self.settings.copy_keep_both;
                            apply = ui
                                .button(if preview {
                                    "対象を確認".to_owned()
                                } else {
                                    format!("{action}する")
                                })
                                .clicked();
                        }
                        Request::Quarantine {
                            sources,
                            root,
                            reason,
                            ..
                        } => {
                            ui.label(format!(
                                "選んだ {} 件をXYViewの廃棄保管フォルダへ移動します。",
                                sources.len()
                            ));
                            quarantine_location(ui, root);
                            ui.label("元のフォルダから移動します。元に戻すには操作履歴を開いてください。");
                            let response = ui.add(
                                egui::TextEdit::singleline(reason)
                                    .hint_text("保管理由（任意）")
                                    .char_limit(240),
                            );
                            self.keyboard_editing |= response.has_focus();
                            apply = ui.button("対象を確認").clicked();
                        }
                        Request::Undo
                        | Request::UndoItem { .. }
                        | Request::RestoreQuarantineBatch(_)
                        | Request::RestoreQuarantineSelection { .. }
                        | Request::Recycle(_)
                        | Request::Recover
                        | Request::Apply(_) => {}
                    }
                });
        }
        if apply {
            if let Some(request) = self.file_actions.pending.take() {
                let include_related = can_include_related && self.file_actions.include_related;
                let suffix = (can_suffix
                    && self.settings.copy_keep_both
                    && matches!(&request, Request::Copy { .. }))
                .then(|| self.settings.copy_suffix.clone());
                if can_suffix && matches!(&request, Request::Copy { .. }) {
                    self.persist();
                }
                if include_related
                    || suffix.is_some()
                    || matches!(&request, Request::Quarantine { .. })
                {
                    self.prepare_file_action(request, include_related, suffix, ctx);
                } else {
                    self.run_file_action(request, ctx);
                }
            }
        } else if !open {
            self.file_actions.pending = None;
        }
        self.file_plan_ui(ctx);
        self.file_history_ui(ctx);
        if self.file_actions.delete_feedback_until.is_some()
            || self.file_actions.direct_delete.is_some()
        {
            return;
        }
        if (self.file_actions.running.is_some()
            || self.file_actions.outcome.is_some()
            || self.file_actions.planning.is_some())
            && !(self.reserved_plan_running() && self.reserved_moves.visible())
        {
            let mut show = true;
            egui::Window::new("ファイル操作の結果")
                .open(&mut show)
                .collapsible(false)
                .show(ctx, |ui| {
                    if let Some((message, error)) = &self.file_actions.outcome {
                        ui.label(RichText::new(message).color(if *error {
                            accent_color()
                        } else {
                            text_ink()
                        }));
                    } else {
                        ui.spinner();
                        ui.label(if self.file_actions.planning.is_some() {
                            "操作対象を確認中…"
                        } else {
                            "ファイル操作を実行中…"
                        });
                    }
                });
            if !show {
                self.file_actions.outcome = None;
            }
        }
    }

    fn file_plan_ui(&mut self, ctx: &Context) {
        let Some(plan) = &mut self.file_actions.preview else {
            return;
        };
        let replaced: BTreeSet<_> = plan
            .items
            .iter()
            .filter(|item| plan.replaces(item))
            .map(|item| item.destination.clone())
            .collect();
        let mut open = true;
        let mut apply = false;
        egui::Window::new("操作対象を確認")
            .open(&mut open)
            .default_width(580.0)
            .show(ctx, |ui| {
                if let Some((title, ..)) =
                    plan.import.as_ref().and_then(|out| out.metadata.as_ref())
                {
                    ui.label(format!("取り込み先のXMPに「{title}」を適用"));
                }
                egui::ScrollArea::vertical().max_height(380.0).show_rows(
                    ui,
                    48.0,
                    plan.items.len(),
                    |ui, rows| {
                        for item in &mut plan.items[rows] {
                            let name = item
                                .source
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy();
                            ui.horizontal(|ui| {
                                ui.add_enabled(
                                    item.related,
                                    egui::Checkbox::new(&mut item.included, ""),
                                );
                                ui.add(egui::Label::new(name).truncate())
                                    .on_hover_text(item.source.display().to_string());
                            });
                            ui.add(
                                egui::Label::new(format!("→ {}", item.destination.display()))
                                    .truncate(),
                            )
                            .on_hover_text(item.destination.display().to_string());
                        }
                    },
                );
                let count = plan.items.iter().filter(|item| item.included).count();
                let overwrite_count = plan
                    .items
                    .iter()
                    .filter(|item| item.included && replaced.contains(&item.destination))
                    .count();
                let label = if plan.quarantine.is_some() {
                    format!("{count} 件を廃棄保管へ移動")
                } else if plan.import.is_some() {
                    format!("{count} 件を取り込む")
                } else if overwrite_count > 0 {
                    format!("{count} 件を実行（うち {overwrite_count} 件を上書き）")
                } else {
                    format!("{count} 件を実行")
                };
                apply = ui
                    .add_enabled(count > 0, egui::Button::new(label))
                    .clicked();
            });
        if apply {
            if let Some(plan) = self.file_actions.preview.take() {
                if self.file_actions.photo_set_ui
                    && (self.viewer.is_some() || self.comparison.is_some())
                {
                    self.close_viewer(ctx);
                    self.prioritize_view();
                }
                self.run_file_action(Request::Apply(plan), ctx);
            }
        } else if !open {
            self.file_actions.preview = None;
        }
    }

    fn open_file_history(&mut self, quarantine_only: bool, ctx: &Context) {
        self.file_actions.history_open = true;
        self.file_actions.history_index = 0;
        self.file_actions.history_quarantine_only = quarantine_only;
        self.file_actions.history_query.clear();
        self.file_actions.history_filter = quarantine_history::Filter::default();
        self.file_actions.history_chosen.clear();
        self.load_file_history(ctx);
    }

    pub(super) fn file_history_visible(&self) -> bool {
        self.file_actions.history_open
            && self.enabled(Feature::FileHistory)
            && (self.viewer.is_none() && self.comparison.is_none()
                || self.photo_set_file_actions_visible())
    }

    pub(super) fn dismiss_file_history(&mut self) -> bool {
        self.file_history_visible() && std::mem::take(&mut self.file_actions.history_open)
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_quarantine_history(&mut self, ctx: &Context) {
        if !crate::qa::quarantine_history() || self.probe.is_none() {
            return;
        }
        if !self.file_actions.history_open {
            self.open_file_history(true, ctx);
            self.file_actions.history_filter.set_verification_values();
        }
        if let Some(Ok(history)) = &self.file_actions.history
            && let Ok(filter) = self.file_actions.history_filter.applied(true, true)
        {
            let matches: Vec<_> = history
                .batches
                .iter()
                .filter(|batch| filter.batch(batch))
                .collect();
            if let [batch] = matches.as_slice()
                && batch
                    .quarantine_session
                    .as_ref()
                    .is_some_and(|session| session.name == "納品確認")
                && batch.items.iter().filter(|item| filter.item(item)).count() == 2
                && let Some(probe) = &mut self.probe
            {
                probe.capture_stable_surface(ctx, "quarantine-history.png");
            }
        }
    }

    pub(super) fn quarantine_preferences(&mut self, ui: &mut Ui) {
        let target = if self.enabled(Feature::WindowsRecycleBin) {
            RemovalTarget::RecycleBin
        } else {
            RemovalTarget::Quarantine
        };
        ui.strong(format!("Deleteの送り先　{}", target.label()));
        if self.enabled(Feature::WindowsRecycleBin) && ui.button("Windowsのごみ箱を開く…").clicked()
        {
            self.open_default_app(Path::new("shell:RecycleBinFolder"));
        }
        ui.label("不要なファイルを元のフォルダからXYView専用の保管先へ移します。保管したファイルは自動削除されません。");
        if let Some(root) = &self.state {
            quarantine_location(ui, root);
        }
        if self.enabled(Feature::FileHistory) && ui.button("廃棄保管の履歴を開く…").clicked()
        {
            self.open_file_history(self.enabled(Feature::QuarantineFilter), ui.ctx());
        }
        ui.separator();
    }

    fn load_file_history(&mut self, ctx: &Context) {
        let Some(root) = self.state.clone() else {
            self.file_actions.history =
                Some(Err(std::io::Error::other("履歴の保存場所を取得できません")));
            return;
        };
        let (send, receive) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.file_actions.history_read = Some(receive);
        std::thread::spawn(move || {
            let _ = send.send(file_ops::inspect_history(&root));
            ctx.request_repaint();
        });
    }

    fn file_history_ui(&mut self, ctx: &Context) {
        if !self.file_actions.history_open || !self.enabled(Feature::FileHistory) {
            return;
        }
        let mut open = true;
        let mut reload = false;
        let mut execute = None;
        let mut alternate = None;
        let available =
            self.file_actions.running.is_none() && self.file_actions.history_read.is_none();
        let can_undo = available && self.enabled(Feature::UndoFileOps);
        let can_undo_item = can_undo && self.enabled(Feature::UndoHistoryItem);
        let can_alternate = can_undo_item && self.enabled(Feature::AlternateRestore);
        let alternate_selection = can_undo && self.enabled(Feature::AlternateRestore);
        let can_select_restore = self.enabled(Feature::QuarantineMultiRestore);
        let ranges = self.enabled(Feature::QuarantineRanges);
        let sessions = self.enabled(Feature::QuarantineSessions);
        let can_filter = self.enabled(Feature::QuarantineFilter);
        let root = self.state.as_deref();
        let file_actions = &mut self.file_actions;
        egui::Window::new("操作履歴")
            .open(&mut open)
            .default_width(670.0)
            .default_height(570.0)
            .show(ctx, |ui| {
                if can_filter && file_actions.history_quarantine_only {
                    if let Some(root) = root {
                        quarantine_location(ui, root);
                    }
                    ui.label("戻したい操作を選ぶと、元の場所に復元できます。");
                }
                if ui
                    .add_enabled(available, egui::Button::new("更新"))
                    .clicked()
                {
                    reload = true;
                }
                let Some(history) = &file_actions.history else {
                    ui.spinner();
                    return;
                };
                let history = match history {
                    Ok(history) => history,
                    Err(error) => {
                        ui.label(error.to_string());
                        return;
                    }
                };
                if let Some((from, to)) = &history.pending {
                    ui.label(RichText::new("中断した操作").color(accent_color()));
                    ui.label(format!("{} → {}", from.display(), to.display()));
                    if ui
                        .add_enabled(can_undo, egui::Button::new("中断した操作の処理を続ける"))
                        .clicked()
                    {
                        execute = Some(Request::Recover);
                    }
                    ui.separator();
                }
                if history.batches.is_empty() {
                    ui.label("ファイル操作の履歴はまだありません");
                    return;
                }
                if can_filter {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut file_actions.history_quarantine_only, "廃棄保管のみ");
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut file_actions.history_query)
                                .hint_text("日付・保管理由・ファイル名で検索"),
                        );
                        self.keyboard_editing |= response.has_focus();
                    });
                }
                let query = can_filter
                    .then(|| file_actions.history_query.trim().to_lowercase())
                    .unwrap_or_default();
                self.keyboard_editing |= file_actions
                    .history_filter
                    .edit(ui, history, ranges, sessions);
                let filter = match file_actions.history_filter.applied(ranges, sessions) {
                    Ok(filter) => filter,
                    Err(error) => {
                        ui.label(RichText::new(error).color(accent_color()));
                        return;
                    }
                };
                let batches: Vec<_> = history
                    .batches
                    .iter()
                    .enumerate()
                    .filter_map(|(index, batch)| {
                        if !filter.batch(batch) {
                            return None;
                        }
                        if can_filter
                            && file_actions.history_quarantine_only
                            && batch.quarantine_reason.is_none()
                        {
                            return None;
                        }
                        (query.is_empty()
                            || batch
                                .date
                                .as_ref()
                                .is_some_and(|date| date.contains(&query))
                            || batch
                                .quarantine_reason
                                .as_ref()
                                .is_some_and(|reason| reason.to_lowercase().contains(&query))
                            || batch.quarantine_session.as_ref().is_some_and(|session| {
                                session.name.to_lowercase().contains(&query)
                            })
                            || batch.items.iter().any(|item| {
                                item.source()
                                    .to_string_lossy()
                                    .to_lowercase()
                                    .contains(&query)
                            }))
                        .then_some(index)
                    })
                    .collect();
                let Some(&first) = batches.first() else {
                    ui.label("該当する履歴がありません");
                    return;
                };
                let previous_batch = file_actions.history_index;
                if batches.binary_search(&file_actions.history_index).is_err() {
                    file_actions.history_index = first;
                }
                egui::ScrollArea::vertical()
                    .id_salt("history-batches")
                    .max_height(150.0)
                    .show_rows(ui, 30.0, batches.len(), |ui, rows| {
                        for &index in &batches[rows] {
                            let batch = &history.batches[index];
                            let date = batch.date.as_deref().unwrap_or("日時の記録なし");
                            let count = if filter.uses_capacity() {
                                format!(
                                    "{} / {} 件",
                                    batch.items.iter().filter(|item| filter.item(item)).count(),
                                    batch.items.len()
                                )
                            } else {
                                format!("{} 件", batch.items.len())
                            };
                            ui.selectable_value(
                                &mut file_actions.history_index,
                                index,
                                match &batch.quarantine_session {
                                    Some(session) => format!("{date} · {count} · {}", session.name),
                                    None if batch.quarantine_reason.is_some() => {
                                        format!("{date} · {count} · 廃棄保管")
                                    }
                                    None => format!("{date} · {count}"),
                                },
                            );
                        }
                    });
                ui.separator();
                if previous_batch != file_actions.history_index {
                    file_actions.history_chosen.clear();
                }
                let batch = &history.batches[file_actions.history_index];
                let restorable =
                    file_actions.history_index == 0 || batch.quarantine_reason.is_some();
                let selectable = can_select_restore && batch.quarantine_reason.is_some();
                let items: Vec<_> = batch
                    .items
                    .iter()
                    .filter(|item| filter.item(item))
                    .collect();
                if !file_actions.history_chosen.is_empty() {
                    let visible: BTreeSet<_> =
                        items.iter().map(|item| item.destination()).collect();
                    file_actions
                        .history_chosen
                        .retain(|path| visible.contains(path.as_path()));
                }
                if restorable
                    && !filter.uses_capacity()
                    && ui
                        .add_enabled(can_undo, egui::Button::new("操作をまとめて戻す"))
                        .clicked()
                {
                    execute = if file_actions.history_index == 0 {
                        Some(Request::Undo)
                    } else {
                        batch
                            .items
                            .first()
                            .cloned()
                            .map(Request::RestoreQuarantineBatch)
                    };
                }
                if let Some(session) = &batch.quarantine_session {
                    ui.label(format!("レビュー案件　{}", session.name));
                }
                if let Some(reason) = batch
                    .quarantine_reason
                    .as_deref()
                    .filter(|reason| !reason.is_empty())
                {
                    ui.label(format!("保管理由　{reason}"));
                }
                if selectable {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("表示分を選択").clicked() {
                            file_actions
                                .history_chosen
                                .extend(items.iter().map(|item| item.destination().to_path_buf()));
                        }
                        if ui.button("選択解除").clicked() {
                            file_actions.history_chosen.clear();
                        }
                        let count = file_actions.history_chosen.len();
                        if ui
                            .add_enabled(
                                can_undo && count > 0,
                                egui::Button::new(format!("選択した{count}件を元へ")),
                            )
                            .clicked()
                        {
                            execute = Some(Request::RestoreQuarantineSelection {
                                items: items
                                    .iter()
                                    .copied()
                                    .filter(|item| {
                                        file_actions.history_chosen.contains(item.destination())
                                    })
                                    .cloned()
                                    .collect(),
                                alternate_folder: None,
                            });
                        }
                        if alternate_selection
                            && ui
                                .add_enabled(count > 0, egui::Button::new("選択分を別の場所へ…"))
                                .clicked()
                        {
                            alternate = Some(RestoreElsewhere::Selected(
                                items
                                    .iter()
                                    .copied()
                                    .filter(|item| {
                                        file_actions.history_chosen.contains(item.destination())
                                    })
                                    .cloned()
                                    .collect(),
                            ));
                        }
                    });
                }
                egui::ScrollArea::vertical()
                    .id_salt("history-items")
                    .max_height(260.0)
                    .show_rows(ui, 54.0, items.len(), |ui, rows| {
                        for &item in &items[rows] {
                            ui.horizontal(|ui| {
                                if selectable {
                                    let mut checked =
                                        file_actions.history_chosen.contains(item.destination());
                                    if ui
                                        .checkbox(&mut checked, "")
                                        .on_hover_text("一括復元の対象にする")
                                        .changed()
                                    {
                                        if checked {
                                            file_actions
                                                .history_chosen
                                                .insert(item.destination().to_path_buf());
                                        } else {
                                            file_actions.history_chosen.remove(item.destination());
                                        }
                                    }
                                }
                                if restorable
                                    && can_undo_item
                                    && ui.small_button("この1件を戻す").clicked()
                                {
                                    execute = Some(Request::UndoItem {
                                        item: item.clone(),
                                        alternate_folder: None,
                                    });
                                }
                                if restorable
                                    && can_alternate
                                    && ui.small_button("別の場所へ戻す…").clicked()
                                {
                                    alternate = Some(RestoreElsewhere::Item(item.clone()));
                                }
                                if batch.quarantine_reason.is_some()
                                    && (ranges || item.bytes().is_some())
                                {
                                    ui.label(
                                        RichText::new(quarantine_history::history_size(
                                            item.bytes(),
                                        ))
                                        .color(muted_text()),
                                    );
                                }
                                let filename = item
                                    .source()
                                    .file_name()
                                    .unwrap_or(item.source().as_os_str())
                                    .to_string_lossy();
                                ui.add(egui::Label::new(filename).truncate())
                                    .on_hover_text(item.source().display().to_string());
                            });
                            ui.add(
                                egui::Label::new(format!("元の場所　{}", item.source().display()))
                                    .truncate(),
                            )
                            .on_hover_text(item.source().display().to_string());
                            ui.add(
                                egui::Label::new(format!("→ {}", item.destination().display()))
                                    .truncate(),
                            )
                            .on_hover_text(item.destination().display().to_string());
                        }
                    });
            });
        self.file_actions.history_open = open;
        if let Some(alternate) = alternate {
            if let Some(folder) = self.choose_file_destination("ファイルの復元先を選ぶ")
            {
                execute = Some(match alternate {
                    RestoreElsewhere::Item(item) => Request::UndoItem {
                        item,
                        alternate_folder: Some(folder),
                    },
                    RestoreElsewhere::Selected(items) => Request::RestoreQuarantineSelection {
                        items,
                        alternate_folder: Some(folder),
                    },
                });
            }
        }
        if let Some(request) = execute {
            self.file_actions.history_chosen.clear();
            self.run_file_action(request, ctx);
        } else if reload {
            self.load_file_history(ctx);
        }
    }
}
