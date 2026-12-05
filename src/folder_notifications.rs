use eframe::egui::Context;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::PCWSTR;

pub enum Event {
    Ready,
    Modified,
    Failed(String),
}

pub struct Notifications {
    pub events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Notifications {
    pub fn start(folder: PathBuf, recursive: bool, ctx: Context) -> Self {
        let (send, events) = mpsc::sync_channel(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let watching = Arc::clone(&cancel);
        std::thread::spawn(move || {
            if let Err(error) = observe(folder, recursive, &watching, &send, &ctx) {
                let _ = send.try_send(Event::Failed(error));
                ctx.request_repaint();
            }
        });
        Self { events, cancel }
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // The handle belongs to this thread and is released only after its wait returns.
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

fn observe(
    folder: PathBuf,
    recursive: bool,
    cancel: &AtomicBool,
    events: &SyncSender<Event>,
    ctx: &Context,
) -> Result<(), String> {
    let folder = folder.canonicalize().map_err(|error| error.to_string())?;
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags =
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    let handle = Handle(
        unsafe { FindFirstChangeNotificationW(PCWSTR(path.as_ptr()), recursive, flags) }
            .map_err(|error| error.to_string())?,
    );
    let _ = events.try_send(Event::Ready);
    ctx.request_repaint();
    while !cancel.load(Ordering::Relaxed) {
        match unsafe { WaitForSingleObject(handle.0, 150) } {
            WAIT_OBJECT_0 => {
                unsafe { FindNextChangeNotification(handle.0) }
                    .map_err(|error| error.to_string())?;
                if events.try_send(Event::Modified).is_ok() {
                    ctx.request_repaint();
                }
            }
            WAIT_TIMEOUT => {}
            _ => return Err(std::io::Error::last_os_error().to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn observes_new_files_after_registering() {
        let dir = tempfile::tempdir().unwrap();
        let notification = Notifications::start(dir.path().to_owned(), false, Context::default());
        assert!(matches!(
            notification
                .events
                .recv_timeout(Duration::from_secs(4))
                .unwrap(),
            Event::Ready
        ));
        std::fs::write(dir.path().join("追加.png"), b"temporary").unwrap();
        assert!(matches!(
            notification
                .events
                .recv_timeout(Duration::from_secs(4))
                .unwrap(),
            Event::Modified
        ));
    }
}
