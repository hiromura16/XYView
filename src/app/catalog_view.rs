use super::*;

#[derive(Clone, Default, Eq, PartialEq)]
pub(super) enum Scope {
    #[default]
    All,
    Folder(PathBuf),
}

impl Scope {
    pub(super) fn folder_mut(&mut self) -> Option<&mut PathBuf> {
        match self {
            Self::All => None,
            Self::Folder(folder) => Some(folder),
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    outcome: Option<(String, bool)>,
    pub(super) last_folder: Option<PathBuf>,
    pub(super) last_scope: Scope,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_catalog(&mut self, ctx: &Context) {
        if !crate::qa::catalog()
            || self.probe.is_none()
            || self.catalog_scope.is_some()
            || self.changes.is_some()
        {
            return;
        }
        let Some(folder) = &self.folder else { return };
        let first = folder.join("写真A");
        let second = folder.join("写真B");
        self.library.catalog.roots.insert(first.clone(), true);
        self.library.catalog.roots.insert(second.clone(), true);
        self.library.catalog.excluded.insert(second.join("除外"));
        self.navigation_page = NavigationPage::Catalog;
        let scope = if crate::qa::catalog_scope() {
            Scope::Folder(first)
        } else {
            Scope::All
        };
        if let Some(probe) = &mut self.probe {
            probe.begin_catalog_scan();
        }
        self.open_catalog_scope(scope, ctx);
    }

    pub(super) fn open_catalog_scope(&mut self, scope: Scope, ctx: &Context) {
        if self.catalog_scope.as_ref() != Some(&scope) {
            self.load_catalog(scope, ctx);
            if let Some(scope) = self.catalog_scope.clone() {
                self.remember_target(BrowseTarget::Catalog(scope));
            }
        }
    }

    pub(super) fn return_to_folder(&mut self, ctx: &Context) -> bool {
        let Some(folder) = self.catalog_ui.last_folder.clone() else {
            return false;
        };
        self.remember_target(BrowseTarget::Path(folder.clone()));
        self.load_folder_with_rule(folder, None, None, false, ctx);
        true
    }

    pub(super) fn load_catalog(&mut self, mut scope: Scope, ctx: &Context) {
        let sources = &self.library.catalog;
        let mut registry = match &scope {
            Scope::Folder(folder) if self.enabled(Feature::CatalogScopePanel) => {
                if let Some(&recursive) = sources.roots.get(folder) {
                    crate::settings::CatalogRegistry {
                        roots: std::collections::BTreeMap::from([(folder.clone(), recursive)]),
                        excluded: sources.excluded.clone(),
                        ..Default::default()
                    }
                } else {
                    scope = Scope::All;
                    sources.clone()
                }
            }
            _ => {
                scope = Scope::All;
                sources.clone()
            }
        };
        if !self.enabled(Feature::CatalogExclusions) {
            registry.excluded.clear();
        }
        self.reset_location(ctx);
        self.address = match &scope {
            Scope::All => "カタログ".to_owned(),
            Scope::Folder(folder) => format!("カタログ / {}", path_label(folder)),
        };
        self.catalog_ui.last_scope = scope.clone();
        self.catalog_scope = Some(scope);
        self.list_sort = SortBy::Name;
        self.changes = Some(self.scanner.open_catalog(
            registry,
            self.enabled(Feature::HiddenEntries),
            self.browser_extra_files(),
            ctx.clone(),
        ));
    }

    pub(super) fn catalog_panel(&mut self, ui: &mut Ui) {
        let exclusions = self.enabled(Feature::CatalogExclusions);
        let export = self.enabled(Feature::CatalogExport);
        let scoped = self.enabled(Feature::CatalogScopePanel);
        let mut changed = false;
        let mut open = None;
        let mut add_root = false;
        let mut add_exclusion = false;
        let mut export_registry = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.library.catalog.has_sources(),
                    egui::Button::new(if scoped {
                        "すべての登録"
                    } else {
                        "カタログを表示"
                    })
                    .selected(self.catalog_scope == Some(Scope::All)),
                )
                .clicked()
            {
                open = Some(Scope::All);
            }
            let menu =
                icons::Icon::More.button(ui, "カタログの登録を管理", vec2(24.0, 24.0), true, false);
            egui::Popup::menu(&menu).show(|ui| {
                add_root = ui.button("対象フォルダを追加…").clicked();
                add_exclusion = exclusions && ui.button("除外フォルダを追加…").clicked();
                export_registry = export
                    && ui
                        .add_enabled(
                            self.library.catalog.has_sources(),
                            egui::Button::new("登録情報を書き出す…"),
                        )
                        .clicked();
                if add_root || add_exclusion || export_registry {
                    ui.close();
                }
            });
        });
        if add_root
            && let Some(folder) = self.pick_catalog_folder("登録するフォルダを選ぶ")
            && let std::collections::btree_map::Entry::Vacant(entry) =
                self.library.catalog.roots.entry(folder)
        {
            entry.insert(true);
            changed = true;
        }
        if add_exclusion
            && let Some(folder) = self.pick_catalog_folder("カタログから除外するフォルダを選ぶ")
        {
            changed |= self.library.catalog.excluded.insert(folder);
        }
        if export_registry
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name("カタログ登録情報.json")
                .add_filter("カタログ登録情報", &["json"])
                .save_file()
        {
            self.catalog_ui.outcome = Some(match self.library.export_catalog(&path) {
                Ok(()) => ("カタログの登録情報を保存しました".to_owned(), false),
                Err(error) => (error.to_string(), true),
            });
        }
        let mut remove_root = None;
        let mut remove_exclusion = None;
        let mut remove_file = None;
        egui::ScrollArea::vertical()
            .id_salt("catalog-sources")
            .show(ui, |ui| {
                for (folder, recursive) in &mut self.library.catalog.roots {
                    ui.push_id(folder, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("対象フォルダの登録を解除")
                                .clicked()
                            {
                                remove_root = Some(folder.clone());
                            }
                            if scoped {
                                let active = matches!(&self.catalog_scope, Some(Scope::Folder(current)) if current == folder);
                                if ui.add(egui::Button::new(path_label(folder))
                                    .truncate().selected(active).frame(active))
                                    .on_hover_text(folder.display().to_string()).clicked()
                                {
                                    open = Some(Scope::Folder(folder.clone()));
                                }
                            } else {
                                show_path(ui, folder);
                            }
                        });
                        changed |= ui.checkbox(recursive, "配下も対象").changed();
                        ui.separator();
                    });
                }
                if exclusions && !self.library.catalog.excluded.is_empty() {
                    ui.strong("除外するフォルダ");
                    for folder in &self.library.catalog.excluded {
                        ui.push_id(folder, |ui| {
                            ui.horizontal(|ui| {
                                if ui.small_button("×").on_hover_text("除外を解除").clicked()
                                {
                                    remove_exclusion = Some(folder.clone());
                                }
                                show_path(ui, folder);
                            });
                        });
                    }
                }
                if !self.library.catalog.files.is_empty() {
                    let files = &self.library.catalog.files;
                    ui.collapsing(format!("個別登録 {} 件", files.len()), |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("catalog-registered-files")
                            .max_height(170.0)
                            .show_rows(ui, 23.0, files.len(), |ui, rows| {
                                for file in files.iter().skip(rows.start).take(rows.len()) {
                                    ui.push_id(file, |ui| {
                                        ui.horizontal(|ui| {
                                            if ui
                                                .small_button("×")
                                                .on_hover_text("個別登録を解除")
                                                .clicked()
                                            {
                                                remove_file = Some(file.clone());
                                            }
                                            show_path(ui, file);
                                        });
                                    });
                                }
                            });
                    });
                }
            });
        if let Some(folder) = remove_root {
            changed |= self.library.catalog.roots.remove(&folder).is_some();
        }
        if let Some(folder) = remove_exclusion {
            changed |= self.library.catalog.excluded.remove(&folder);
        }
        if let Some(file) = remove_file {
            changed |= self.library.catalog.set_registered_file(&file, false);
        }
        if let Some((message, error)) = &self.catalog_ui.outcome {
            ui.label(RichText::new(message).color(if *error {
                accent_color()
            } else {
                muted_text()
            }));
        }
        if changed {
            self.marks_changed();
        }
        if let Some(scope) = open.filter(|scope| self.catalog_scope.as_ref() != Some(scope)) {
            self.open_catalog_scope(scope, ui.ctx());
        } else if changed && self.catalog_scope.is_some() {
            self.refresh(ui.ctx());
        }
    }

    fn pick_catalog_folder(&self, title: &str) -> Option<PathBuf> {
        let mut picker = rfd::FileDialog::new().set_title(title);
        if let Some(folder) = &self.folder {
            picker = picker.set_directory(folder);
        }
        picker.pick_folder()
    }
}

fn show_path(ui: &mut Ui, path: &Path) {
    ui.add(egui::Label::new(path_label(path)).truncate())
        .on_hover_text(path.display().to_string());
}

fn path_label(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(app: &mut Browser, ctx: &Context) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.changes.is_none());
        assert!(app.problem.is_none(), "{:?}", app.problem);
        app.order
            .iter()
            .map(|&index| app.photos[index].name.clone())
            .collect()
    }

    #[test]
    fn panel_switches_sources_without_losing_the_category_filter_or_previous_folder() {
        let work = tempfile::tempdir().unwrap();
        let local = work.path().join("local");
        let first = work.path().join("first");
        let second = work.path().join("second");
        let excluded = first.join("hidden");
        let nested = second.join("nested");
        let state = work.path().join("state");
        for folder in [&local, &first, &second, &excluded, &nested, &state] {
            std::fs::create_dir(folder).unwrap();
        }
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        app.settings.disabled.insert(Feature::Navigation);
        app.library
            .catalog
            .roots
            .extend([(first.clone(), true), (second.clone(), false)]);
        app.library.catalog.excluded.insert(excluded.clone());
        for (directory, names) in [
            (&local, &["local.jpg", "unmarked.jpg"][..]),
            (&first, &["01.jpg", "filtered.jpg"][..]),
            (&second, &["02.jpg"][..]),
            (&excluded, &["excluded.jpg"][..]),
            (&nested, &["nested.jpg"][..]),
        ] {
            for &name in names {
                let path = directory.join(name);
                std::fs::write(&path, b"image").unwrap();
                if !matches!(name, "unmarked.jpg" | "filtered.jpg") {
                    app.library.update(
                        &path,
                        Marks {
                            categories: BTreeSet::from(["仕事".to_owned()]),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        app.category_filter = Some(CategoryChoice::Named("仕事".to_owned()));
        app.open_location(local.clone(), None, &ctx);
        assert_eq!(settled(&mut app, &ctx), ["local.jpg"]);
        app.select_navigation_page(NavigationPage::Catalog, &ctx);
        assert_eq!(settled(&mut app, &ctx), ["01.jpg", "02.jpg"]);
        app.open_catalog_scope(Scope::Folder(first.clone()), &ctx);
        assert_eq!(settled(&mut app, &ctx), ["01.jpg"]);
        let ticket = app.folder_ticket;
        app.open_catalog_scope(Scope::Folder(first.clone()), &ctx);
        app.select_navigation_page(NavigationPage::Categories, &ctx);
        assert_eq!(app.folder_ticket, ticket);
        app.select_navigation_page(NavigationPage::Folders, &ctx);
        assert_eq!(app.folder.as_ref(), Some(&local));
        assert_eq!(settled(&mut app, &ctx), ["local.jpg"]);
        app.select_navigation_page(NavigationPage::Catalog, &ctx);
        assert_eq!(settled(&mut app, &ctx), ["01.jpg"]);
        app.library.catalog.roots.remove(&first);
        app.refresh(&ctx);
        assert_eq!(settled(&mut app, &ctx), ["02.jpg"]);
        app.select_navigation_page(NavigationPage::Folders, &ctx);
        assert_eq!(settled(&mut app, &ctx), ["local.jpg"]);
        app.update_features(&ctx, &[(Feature::CatalogScopePanel, false)]);
        app.select_navigation_page(NavigationPage::Catalog, &ctx);
        assert_eq!(settled(&mut app, &ctx), ["local.jpg"]);
        app.open_catalog_scope(Scope::All, &ctx);
        assert_eq!(settled(&mut app, &ctx), ["02.jpg"]);
    }
}
