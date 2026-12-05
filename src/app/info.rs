use super::*;
use crate::metadata::{Metadata, Tag};
use crate::photos::{PixelDepth, Properties, SourceFields};
use std::io;
use std::sync::mpsc;

fn basic_row(ui: &mut Ui, name: &str, value: impl Into<egui::WidgetText>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(name).color(muted_text()));
        ui.label(value);
    });
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Tab {
    #[default]
    Basic,
    Exif,
    Iptc,
    Xmp,
    Media,
    All,
    Favorites,
    Generation,
    Comments,
}

impl Tab {
    fn accepts(self, tag: &Tag) -> bool {
        match self {
            Self::Basic | Self::Generation | Self::Comments => false,
            Self::Exif => tag.family == "EXIF",
            Self::Iptc => tag.family == "IPTC",
            Self::Xmp => tag.family == "XMP",
            Self::Media => {
                matches!(
                    tag.family.as_str(),
                    "QuickTime"
                        | "Matroska"
                        | "RIFF"
                        | "MPEG"
                        | "Composite"
                        | "ASF"
                        | "Flash"
                        | "FLAC"
                        | "Vorbis"
                        | "Ogg"
                        | "AIFF"
                        | "Opus"
                ) || matches!(
                    tag.name.as_str(),
                    "Duration"
                        | "AudioFormat"
                        | "AudioEncoding"
                        | "AudioCodec"
                        | "SampleRate"
                        | "AudioSampleRate"
                        | "AudioChannels"
                        | "NumChannels"
                        | "AudioBitrate"
                )
            }
            Self::All | Self::Favorites => true,
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
struct Selection {
    folder: u64,
    path: Arc<Path>,
    sidecars: bool,
    generation: bool,
    generation_sidecars: bool,
}

type ReadResult = (
    Selection,
    io::Result<Metadata>,
    Option<crate::generation::Details>,
);

fn generation_details(
    ui: &mut Ui,
    path: &Path,
    details: &crate::generation::Details,
    export: bool,
    notice: &mut Option<(String, bool)>,
) {
    if details.empty() {
        ui.label("この画像に生成情報が見つかりません");
        return;
    }
    for (name, values) in &details.settings {
        ui.label(format!("{name}　{}", values.join(" / ")));
    }
    if !details.prompts.is_empty() {
        ui.collapsing("プロンプト", |ui| {
            for prompt in &details.prompts {
                ui.label(prompt);
            }
            if ui.small_button("プロンプトをコピー").clicked() {
                ui.ctx().copy_text(details.prompts.join("\n\n"));
            }
        });
    }
    if let Some(parameters) = &details.parameters {
        ui.collapsing("保存されている生成パラメーター", |ui| {
            ui.label(parameters);
        });
    }
    if export {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        for (label, suffix, data) in [
            ("ワークフローを保存…", "workflow", details.workflow.as_ref()),
            (
                "API用プロンプトを保存…",
                "prompt",
                details.api_prompt.as_ref(),
            ),
        ] {
            if let Some(data) = data
                && ui.small_button(label).clicked()
            {
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .set_file_name(format!("{stem}.{suffix}.json"));
                if let Some(folder) = path.parent() {
                    dialog = dialog.set_directory(folder);
                }
                if let Some(destination) = dialog.save_file() {
                    *notice = Some(match crate::generation::save_json(&destination, data) {
                        Ok(()) => ("JSONを保存しました".to_owned(), false),
                        Err(error) => (error.to_string(), true),
                    });
                }
            }
        }
    }
    if let Some((message, error)) = notice {
        ui.label(RichText::new(message.as_str()).color(if *error {
            accent_color()
        } else {
            muted_text()
        }));
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) tab: Tab,
    query: String,
    task: Option<Receiver<ReadResult>>,
    result: Option<ReadResult>,
    generation_notice: Option<(String, bool)>,
    basic: BasicRead,
    comments: CommentRead,
}

#[derive(Clone, Eq, PartialEq)]
struct CommentSelection {
    folder: u64,
    path: Arc<Path>,
    folder_comment: bool,
    jpeg_comment: bool,
}

type Comment = Option<io::Result<Option<String>>>;
type CommentResult = (CommentSelection, Comment, Comment);

#[derive(Default)]
struct CommentRead {
    task: Option<Receiver<CommentResult>>,
    result: Option<CommentResult>,
}

impl CommentRead {
    fn poll(&mut self, selected: CommentSelection, ctx: &Context) {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(result) => {
                    self.task = None;
                    if result.0 == selected {
                        self.result = Some(result);
                    }
                }
                Err(TryRecvError::Disconnected) => self.task = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.task.is_some()
            || self
                .result
                .as_ref()
                .is_some_and(|result| result.0 == selected)
        {
            return;
        }
        self.result = None;
        let (send, receive) = mpsc::sync_channel(1);
        self.task = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let folder = selected
                .folder_comment
                .then(|| crate::descriptions::read(&selected.path));
            let jpeg = selected.jpeg_comment.then(|| {
                crate::metadata::read_selected_tags(&selected.path, &["-File:Comment"], &|| true)
                    .map(|metadata| {
                        metadata
                            .tags
                            .into_iter()
                            .find(|tag| tag.family == "File" && tag.name == "Comment")
                            .map(|tag| tag.value)
                    })
            });
            let _ = send.send((selected, folder, jpeg));
            ctx.request_repaint();
        });
    }
}

#[derive(Default)]
struct BasicRead {
    pool: Option<Pool>,
    fields: SourceFields,
    requested: Option<photos::Key>,
    result: Option<Option<Properties>>,
}

impl BasicRead {
    fn read(
        &mut self,
        fields: SourceFields,
        job: Job,
        ctx: &Context,
    ) -> Option<Option<&Properties>> {
        if self.pool.is_none() || fields != self.fields {
            self.pool = Some(Pool::new(
                1,
                photos::PoolKind::SelectedProperties(fields),
                None,
                ctx,
            ));
            self.fields = fields;
            self.requested = None;
        }
        let pool = self.pool.as_ref().unwrap();
        if self.requested != Some(job.key) {
            self.requested = Some(job.key);
            self.result = None;
            pool.prioritize([job]);
        }
        while let Some(read) = pool.next() {
            if Some(read.key) == self.requested {
                self.result = Some(read.properties);
            }
        }
        self.result.as_ref().map(Option::as_ref)
    }

    fn stop(&mut self) {
        if self.requested.take().is_some() {
            if let Some(pool) = &self.pool {
                pool.discard_thumbnail_jobs();
            }
            self.result = None;
        }
    }
}

impl Panel {
    pub(super) fn invalidate(&mut self) {
        self.basic.stop();
        self.task = None;
        self.result = None;
        self.generation_notice = None;
        self.comments = CommentRead::default();
    }
    #[cfg(feature = "qa")]
    pub(super) fn exif_ready(&self) -> bool {
        self.result.as_ref().is_some_and(|(_, result, _)| {
            result.as_ref().is_ok_and(|metadata| {
                metadata
                    .tags
                    .iter()
                    .any(|tag| tag.family == "EXIF" && tag.name == "Model")
            })
        })
    }

    fn read(&mut self, selected: &Selection, ctx: &Context) {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(result) => {
                    self.task = None;
                    if result.0 == *selected {
                        self.result = Some(result);
                        self.generation_notice = None;
                    }
                }
                Err(TryRecvError::Disconnected) => self.task = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.task.is_none()
            && !self
                .result
                .as_ref()
                .is_some_and(|(path, _, _)| path == selected)
        {
            let (send, receive) = mpsc::sync_channel(1);
            let requested = selected.clone();
            let ctx = ctx.clone();
            self.task = Some(receive);
            std::thread::spawn(move || {
                let result = crate::generation::read(
                    &requested.path,
                    requested.sidecars,
                    requested.generation_sidecars,
                );
                let details = requested
                    .generation
                    .then(|| {
                        result
                            .as_ref()
                            .ok()
                            .map(crate::generation::Details::from_metadata)
                    })
                    .flatten();
                let _ = send.send((requested, result, details));
                ctx.request_repaint();
            });
        }
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_file_comments(&mut self, ctx: &Context) {
        if !crate::qa::file_comments() || self.probe.is_none() || self.order.is_empty() {
            return;
        }
        if self.metadata_panel.tab != Tab::Comments || self.preview.is_none() {
            self.metadata_panel.tab = Tab::Comments;
            self.pick(0, egui::Modifiers::NONE);
        }
        if let Some((_, Some(Ok(Some(_))), Some(Ok(Some(_))))) =
            &self.metadata_panel.comments.result
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "file-comments.png");
        }
    }

    pub(super) fn stop_basic_properties(&mut self) {
        self.metadata_panel.basic.stop();
    }

    pub(super) fn viewer_capture_information<'a>(
        &'a mut self,
        ctx: &Context,
        index: usize,
    ) -> impl Iterator<Item = &'a str> {
        let active = Selection {
            folder: self.folder_ticket,
            path: Arc::clone(&self.photos[index].path),
            sidecars: false,
            generation: false,
            generation_sidecars: false,
        };
        self.metadata_panel.read(&active, ctx);
        let tags = self
            .metadata_panel
            .result
            .as_ref()
            .filter(|(cached, _, _)| *cached == active)
            .and_then(|(_, result, _)| result.as_ref().ok())
            .map(|metadata| metadata.tags.as_slice())
            .unwrap_or_default();
        ["DateTimeOriginal", "Model", "LensModel"]
            .into_iter()
            .filter_map(|tag| {
                tags.iter()
                    .find(|item| item.family == "EXIF" && item.name == tag)
                    .map(|item| item.value.trim())
                    .filter(|value| !value.is_empty())
            })
    }

    pub(super) fn basic_file_info(&mut self, ui: &mut Ui, index: usize) {
        let photo = &self.photos[index];
        let path = &photo.path;
        ui.add(egui::Label::new(&photo.name).truncate());
        let extension = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_uppercase();
        let fields = SourceFields {
            dimensions: photo.is_visual() && !photo.pdf && self.enabled(Feature::BasicDimensions),
            depth: photo.is_still() && !photo.pdf && self.enabled(Feature::BasicPixelDepth),
        };
        let dates = self.enabled(Feature::BasicFileDates);
        let location = path.display().to_string();
        if fields == SourceFields::default() && !dates {
            self.stop_basic_properties();
            if let Some(Some(bytes)) = self.file_info.get(&index) {
                ui.label(format!(
                    "{extension} · {}",
                    super::panels::detail_size(*bytes)
                ));
            } else {
                ui.label(extension);
            }
        } else {
            let job = Job {
                info_only: true,
                ..self.job(index)
            };
            let properties = self.metadata_panel.basic.read(fields, job, ui.ctx());
            match properties {
                Some(Some(properties)) => {
                    ui.label(format!(
                        "{extension} · {}",
                        super::panels::detail_size(properties.bytes)
                    ))
                    .on_hover_text(format!("{} バイト", properties.bytes));
                    if fields.dimensions {
                        if let Some((width, height)) = properties.dimensions {
                            basic_row(ui, "ピクセル寸法", format!("{width} × {height} px"));
                        } else {
                            basic_row(ui, "ピクセル寸法", "取得できません");
                        }
                    }
                    if fields.depth {
                        let depth = match properties.depth {
                            Some(PixelDepth::Pixel(bits)) => format!("{bits} bit / px"),
                            Some(PixelDepth::RawSample(bits)) => {
                                format!("{bits} bit / RAWサンプル")
                            }
                            None => "取得できません".into(),
                        };
                        basic_row(ui, "色深度", depth);
                    }
                    if dates {
                        basic_row(
                            ui,
                            "作成日時",
                            properties.created.as_deref().unwrap_or("取得できません"),
                        );
                        basic_row(
                            ui,
                            "更新日時",
                            properties.modified.as_deref().unwrap_or("取得できません"),
                        );
                    }
                    #[cfg(feature = "qa")]
                    if let Some(mode) = crate::qa::basic_properties()
                        && properties
                            .dimensions
                            .is_some_and(|(width, height)| width > 192 && height > 192)
                        && matches!(
                            (mode.as_str(), properties.depth),
                            ("raw", Some(PixelDepth::RawSample(14)))
                                | ("jpeg", Some(PixelDepth::Pixel(24)))
                        )
                        && self.histogram_ready()
                        && let Some(probe) = &mut self.probe
                    {
                        probe.capture_stable_surface(ui.ctx(), "basic-properties.png");
                    }
                }
                Some(None) => {
                    ui.label(extension);
                    ui.label(RichText::new("ファイル情報を読み込めません").color(muted_text()));
                }
                None => {
                    ui.label(extension);
                    ui.spinner();
                }
            }
        }
        ui.add(
            egui::Label::new(RichText::new(&location).size(12.0).color(muted_text())).truncate(),
        )
        .on_hover_text(location);
    }

    pub(super) fn info_tabs(&mut self, ui: &mut Ui, video: bool, audio: bool) {
        let available = [
            (Tab::Basic, "基本", true),
            (
                Tab::Comments,
                "コメント",
                self.enabled(Feature::FolderDescriptions) || self.enabled(Feature::JpegComments),
            ),
            (Tab::Exif, "EXIF", self.enabled(Feature::ExifInfo)),
            (Tab::Iptc, "IPTC", self.enabled(Feature::IptcInfo)),
            (Tab::Xmp, "XMP", self.enabled(Feature::XmpInfo)),
            (
                Tab::Media,
                if audio { "音声" } else { "動画" },
                (video || audio) && self.enabled(Feature::MediaInfo),
            ),
            (
                Tab::All,
                "すべてのタグ",
                self.enabled(Feature::DetailedTags),
            ),
            (
                Tab::Favorites,
                "よく見るタグ",
                self.enabled(Feature::TagFavorites),
            ),
            (
                Tab::Generation,
                "生成情報",
                self.enabled(Feature::GenerationInfo),
            ),
        ];
        if !available
            .iter()
            .any(|&(tab, _, active)| active && tab == self.metadata_panel.tab)
        {
            self.metadata_panel.tab = Tab::Basic;
        }
        if available.iter().filter(|(_, _, active)| *active).count() <= 1 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (tab, label, _) in available.into_iter().filter(|entry| entry.2) {
                ui.selectable_value(&mut self.metadata_panel.tab, tab, label);
            }
        });
    }

    pub(super) fn show_metadata(&mut self, ui: &mut Ui, path: &Arc<Path>) {
        if self.metadata_panel.tab == Tab::Comments {
            self.show_comments(ui, path);
            return;
        }
        let active = Selection {
            folder: self.folder_ticket,
            path: Arc::clone(path),
            sidecars: self.enabled(Feature::SidecarInfo),
            generation: self.metadata_panel.tab == Tab::Generation,
            generation_sidecars: self.metadata_panel.tab == Tab::Generation
                && self.enabled(Feature::GenerationSidecars),
        };
        let filter = self.enabled(Feature::TagSearch);
        let pins = self.enabled(Feature::TagFavorites);
        let exif = self.enabled(Feature::ExifInfo);
        let iptc = self.enabled(Feature::IptcInfo);
        let xmp = self.enabled(Feature::XmpInfo);
        let location = self.enabled(Feature::GpsInfo);
        let open_map = self.enabled(Feature::GpsMap);
        let export_workflow = self.enabled(Feature::WorkflowExport);
        self.metadata_panel.read(&active, ui.ctx());
        let panel = &mut self.metadata_panel;
        if filter && panel.tab != Tab::Generation {
            let search = ui.add(
                egui::TextEdit::singleline(&mut panel.query)
                    .desired_width(f32::INFINITY)
                    .hint_text("タグ名・値で絞り込む"),
            );
            self.keyboard_editing |= search.has_focus();
        }
        let Some((_, result, details)) = panel
            .result
            .as_ref()
            .filter(|(cached, _, _)| *cached == active)
        else {
            ui.spinner();
            return;
        };
        let metadata = match result {
            Ok(metadata) => metadata,
            Err(error) => {
                ui.label(RichText::new(error.to_string()).color(accent_color()));
                return;
            }
        };
        if panel.tab == Tab::Generation
            && let Some(details) = details
        {
            generation_details(
                ui,
                path,
                details,
                export_workflow,
                &mut panel.generation_notice,
            );
            #[cfg(feature = "qa")]
            if crate::qa::generation()
                && details.workflow.is_some()
                && details.api_prompt.is_some()
                && details
                    .settings
                    .get("シード")
                    .is_some_and(|values| values.iter().any(|value| value == "1812"))
                && let Some(probe) = &mut self.probe
            {
                probe.capture_stable_surface(ui.ctx(), "generation.png");
            }
            return;
        }
        if location
            && matches!(panel.tab, Tab::Exif | Tab::Xmp | Tab::All)
            && let Some((latitude, longitude)) = metadata.location()
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("緯度 {latitude:.6} · 経度 {longitude:.6}"));
                if open_map && ui.small_button("地図を開く").on_hover_text("OpenStreetMapをブラウザーで開く").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(format!("https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}#map=16/{latitude:.6}/{longitude:.6}")));
                }
            });
        }
        let mut pin = None;
        let mut found = false;
        let query = if filter {
            panel.query.trim().to_lowercase()
        } else {
            String::new()
        };
        for tag in &metadata.tags {
            if matches!(
                (tag.family.as_str(), exif, iptc, xmp),
                ("EXIF", false, _, _) | ("IPTC", _, false, _) | ("XMP", _, _, false)
            ) {
                continue;
            }
            if !panel.tab.accepts(tag)
                || panel.tab == Tab::Favorites && !self.settings.favorite_tags.contains(&tag.key)
                || !query.is_empty()
                    && !tag.key.to_lowercase().contains(&query)
                    && !tag.label().to_lowercase().contains(&query)
                    && !tag.value.to_lowercase().contains(&query)
            {
                continue;
            }
            found = true;
            ui.horizontal_wrapped(|ui| {
                if pins {
                    let active = self.settings.favorite_tags.contains(&tag.key);
                    if ui
                        .small_button(if active { "★" } else { "☆" })
                        .on_hover_text("よく見るタグを切り替える")
                        .clicked()
                    {
                        pin = Some(tag.key.clone());
                    }
                }
                ui.strong(tag.label()).on_hover_text(tag.key.as_str());
                if let Some(source) = &tag.source {
                    ui.label(RichText::new(source).color(muted_text()).small());
                }
            });
            if tag.value.chars().nth(440).is_some() {
                let excerpt: String = tag.value.chars().take(440).collect();
                ui.add(
                    egui::Label::new(format!("{excerpt}…"))
                        .wrap()
                        .selectable(true),
                );
                if ui.small_button("値をすべてコピー").clicked() {
                    ui.ctx().copy_text(tag.value.clone());
                }
            } else {
                ui.add(egui::Label::new(tag.value.as_str()).wrap().selectable(true));
            }
            ui.add_space(3.0);
        }
        if !found {
            ui.label(if query.is_empty() {
                "このファイルに表示できるタグがありません"
            } else {
                "検索に一致するタグがありません"
            });
        }
        if !metadata.messages.is_empty() {
            ui.collapsing("読み込みの通知", |ui| {
                for message in &metadata.messages {
                    ui.label(message);
                }
            });
        }
        #[cfg(feature = "qa")]
        if crate::qa::extra_files()
            && panel.tab == Tab::Media
            && metadata.tags.iter().any(|tag| tag.name == "Duration")
            && metadata
                .tags
                .iter()
                .any(|tag| matches!(tag.name.as_str(), "AudioEncoding" | "Encoding"))
            && self
                .order
                .iter()
                .any(|&index| self.photos[index].extra == Some(crate::catalog::ExtraFile::Sidecar))
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ui.ctx(), "extra-files.png");
        }
        if let Some(tag) = pin {
            if !self.settings.favorite_tags.remove(&tag) {
                self.settings.favorite_tags.insert(tag);
            }
            self.persist();
        }
    }

    fn show_comments(&mut self, ui: &mut Ui, path: &Arc<Path>) {
        use crate::metadata_write::Storage;
        let active = CommentSelection {
            folder: self.folder_ticket,
            path: Arc::clone(path),
            folder_comment: self.enabled(Feature::FolderDescriptions)
                && Storage::FolderDescription.supports(path),
            jpeg_comment: self.enabled(Feature::JpegComments)
                && Storage::JpegComment.supports(path),
        };
        if !active.folder_comment && !active.jpeg_comment {
            ui.weak("この形式で表示できるコメントはありません。");
            return;
        }
        self.metadata_panel.comments.poll(active.clone(), ui.ctx());
        let Some((_, folder, jpeg)) = self
            .metadata_panel
            .comments
            .result
            .as_ref()
            .filter(|result| result.0 == active)
        else {
            ui.spinner();
            return;
        };
        for (caption, comment) in [("フォルダのコメント", folder), ("JPEG内のコメント", jpeg)]
        {
            let Some(comment) = comment else { continue };
            ui.strong(caption);
            match comment {
                Ok(Some(comment)) => {
                    ui.label(comment);
                }
                Ok(None) => {
                    ui.weak("コメントなし");
                }
                Err(error) => {
                    ui.label(RichText::new(error.to_string()).color(accent_color()));
                }
            }
        }
    }
}
