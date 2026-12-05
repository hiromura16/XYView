use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{Browser, Context, Feature, egui};
use crate::shortcuts::Action;

const VERSION: u8 = 1;
const MAX_REQUEST: u64 = 16_384;
const IO_TIMEOUT: Duration = Duration::from_millis(600);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Command {
    Status,
    Previous,
    Next,
    StartSlideshow,
    StopSlideshow,
    Rate { stars: u8 },
    Sort { destination: Option<PathBuf> },
    Delete,
}

#[derive(Deserialize)]
struct Request {
    token: String,
    #[serde(flatten)]
    command: Command,
}

#[derive(Serialize)]
struct Endpoint {
    version: u8,
    port: u16,
    token: String,
}

#[derive(Serialize)]
struct Reply {
    ok: bool,
    message: &'static str,
}

impl Reply {
    fn success(message: &'static str) -> Self {
        Self { ok: true, message }
    }

    fn error(message: &'static str) -> Self {
        Self { ok: false, message }
    }
}

struct Invocation {
    deadline: Instant,
    command: Command,
    reply: SyncSender<Reply>,
}

#[derive(Default)]
pub(super) struct Bridge {
    server: Option<Server>,
    enabled: bool,
    error: Option<String>,
}

impl Bridge {
    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn update(&mut self, enabled: bool, ctx: &Context) {
        if enabled == self.enabled {
            return;
        }
        self.enabled = enabled;
        self.error = None;
        if !enabled {
            self.server = None;
            return;
        }
        let result = std::env::var_os("LOCALAPPDATA")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("LOCALAPPDATAが見つかりません"))
            .and_then(|root| Server::start(&root.join("XYView").join("stream-deck"), ctx));
        match result {
            Ok(server) => self.server = Some(server),
            Err(error) => {
                self.error = Some(format!("Stream Deck連携を開始できませんでした ({error})"))
            }
        }
    }

    fn receive(&self) -> Option<Invocation> {
        self.server.as_ref()?.receiver.try_recv().ok()
    }
}

struct Server {
    address: SocketAddr,
    endpoint: PathBuf,
    receiver: Receiver<Invocation>,
    closing: Arc<AtomicBool>,
}

impl Server {
    fn start(directory: &Path, ctx: &Context) -> io::Result<Self> {
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let data = Endpoint {
            version: VERSION,
            port: address.port(),
            token,
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        let closing = Arc::new(AtomicBool::new(false));

        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file_mut(), &data)?;
        file.as_file_mut().flush()?;
        let endpoint = directory.join(format!("instance-{}.json", std::process::id()));

        let thread_closing = Arc::clone(&closing);
        let context = ctx.clone();
        let server = Self {
            address,
            endpoint,
            receiver,
            closing,
        };
        std::thread::Builder::new()
            .name("xyview-stream-deck".into())
            .spawn(move || {
                while let Ok((mut stream, _)) = listener.accept() {
                    if thread_closing.load(Ordering::Acquire) {
                        break;
                    }
                    if let Ok(reply) = receive_request(&mut stream, &data.token, &sender, &context)
                    {
                        let _ = serde_json::to_writer(&mut stream, &reply);
                        let _ = stream.write_all(b"\n");
                    }
                }
            })?;
        file.persist(&server.endpoint)
            .map_err(|error| error.error)?;
        Ok(server)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        let _ = fs::remove_file(&self.endpoint);
        let _ = TcpStream::connect_timeout(&self.address, IO_TIMEOUT);
    }
}

fn receive_request(
    stream: &mut TcpStream,
    token: &str,
    sender: &SyncSender<Invocation>,
    ctx: &Context,
) -> io::Result<Reply> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut payload = Vec::new();
    BufReader::new(stream.take(MAX_REQUEST)).read_until(b'\n', &mut payload)?;
    if payload.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid request size",
        ));
    }
    let request: Request = serde_json::from_slice(&payload)?;
    if request.token != token {
        return Ok(Reply::error("接続情報が更新されました"));
    }
    if matches!(request.command, Command::Status) {
        return Ok(Reply::success("接続済み"));
    }
    let (reply, receiver) = mpsc::sync_channel(1);
    let invocation = Invocation {
        deadline: Instant::now() + COMMAND_TIMEOUT,
        command: request.command,
        reply,
    };
    if sender.try_send(invocation).is_err() {
        return Ok(Reply::error("XYViewが処理中です"));
    }
    ctx.request_repaint();
    Ok(receiver
        .recv_timeout(COMMAND_TIMEOUT)
        .unwrap_or_else(|_| Reply::error("XYViewから応答がありません")))
}

impl Browser {
    pub(super) fn update_stream_deck(&mut self, ctx: &Context) {
        self.stream_deck
            .update(self.enabled(Feature::StreamDeck), ctx);
        if let Some(invocation) = self.stream_deck.receive() {
            let result = if Instant::now() < invocation.deadline {
                self.stream_deck_command(invocation.command, ctx)
            } else {
                Reply::error("操作の有効時間が過ぎました")
            };
            let _ = invocation.reply.send(result);
        }
    }

    fn stream_deck_command(&mut self, command: Command, ctx: &Context) -> Reply {
        if self.settings_open
            || self.help_open
            || self.export_dialog
            || self.comparison.is_some()
            || self.editing_photo()
            || self.reserved_moves.visible()
            || self.photo_sets.visible()
            || self.jpeg_transform.visible()
            || self.embedded_preview.visible()
            || self.file_history_visible()
            || self.review_projects.creating_project()
            || self.viewer_delete_pending()
            || self.delete_confirmation_open()
        {
            return Reply::error("XYViewの編集中の画面や確認を閉じてください");
        }

        let viewer = self.viewer.as_ref();
        let slideshow = viewer.is_some_and(|viewer| viewer.slideshow_mode);
        let index = viewer.and_then(|viewer| viewer.sequence.get(viewer.position).copied());
        match command {
            Command::Status => Reply::success("接続済み"),
            Command::Previous | Command::Next => {
                let next = matches!(command, Command::Next);
                if index.is_some() {
                    self.step(if next { 1 } else { -1 }, false);
                } else {
                    if self.order.is_empty() {
                        return Reply::error("一覧にファイルがありません");
                    }
                    let current = self.preview.and_then(|index| {
                        self.order.iter().position(|&candidate| candidate == index)
                    });
                    let position = match current {
                        Some(position) if next => (position + 1).min(self.order.len() - 1),
                        Some(position) => position.saturating_sub(1),
                        None if next => 0,
                        None => self.order.len() - 1,
                    };
                    self.pick(position, egui::Modifiers::NONE);
                }
                Reply::success(if next { "次へ" } else { "前へ" })
            }
            Command::StartSlideshow => {
                if !self.enabled(Feature::Slideshow) || self.review.active {
                    return Reply::error("現在の画面ではスライドショーを開始できません");
                }
                if !viewer.is_some_and(|viewer| viewer.slideshow_mode && viewer.playing) {
                    self.start_slideshow(ctx);
                }
                if self
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.slideshow_mode)
                    || self.waiting_slideshow.is_some()
                {
                    Reply::success("再生")
                } else {
                    Reply::error("再生できるファイルがありません")
                }
            }
            Command::StopSlideshow => {
                self.waiting_slideshow = None;
                if slideshow {
                    self.close_viewer(ctx);
                    self.prioritize_view();
                }
                Reply::success("停止")
            }
            Command::Rate { stars } => {
                let Some(action) = [
                    Action::Unrated,
                    Action::Star1,
                    Action::Star2,
                    Action::Star3,
                    Action::Star4,
                    Action::Star5,
                ]
                .get(usize::from(stars))
                .copied() else {
                    return Reply::error("評価は0〜5です");
                };
                if !self.enabled(Feature::Rating)
                    || (index.is_none() && self.selected.is_empty() && self.preview.is_none())
                {
                    return Reply::error("星評価がオフか、対象がありません");
                }
                self.shortcut_marks(action, index);
                Reply::success("評価")
            }
            Command::Sort { destination } => {
                let Some(destination) = destination
                    .or_else(|| self.settings.review_options.destination.clone())
                    .filter(|path| path.is_absolute())
                else {
                    return Reply::error("仕分け先フォルダを設定してください");
                };
                if !self.enabled(Feature::FileMove)
                    || !self.file_action_ready()
                    || (index.is_none() && self.selected.is_empty())
                    || self.review.waiting_after_removal
                {
                    return Reply::error("仕分けできる対象がないか、別の操作を実行中です");
                }
                if index.is_some_and(|index| {
                    self.photos[index].path.parent() == Some(destination.as_path())
                }) {
                    return Reply::error("すでに指定のフォルダにあります");
                }
                if index.is_some() {
                    self.move_displayed_for_review(destination, ctx);
                } else {
                    self.move_selection_from_stream_deck(destination, ctx);
                }
                Reply::success("仕分けを受付")
            }
            Command::Delete => {
                let feature = if slideshow {
                    Feature::SlideshowDelete
                } else {
                    Feature::Quarantine
                };
                if !self.enabled(feature)
                    || !self.file_action_ready()
                    || (index.is_none() && self.selected.is_empty())
                    || self.review.waiting_after_removal
                {
                    return Reply::error("削除できる対象がないか、削除がオフです");
                }
                if index.is_some() {
                    self.delete_displayed_file(ctx);
                } else {
                    self.file_shortcut(Action::Quarantine, ctx);
                }
                Reply::success(if self.delete_confirmation_open() {
                    "XYViewで確認"
                } else {
                    "削除を受付"
                })
            }
        }
    }
}
