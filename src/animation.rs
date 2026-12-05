use std::fs::File;
use std::io::{BufReader, Seek};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::{LoopCount, Orientation};
use image::{
    AnimationDecoder, DynamicImage, Frame, Frames, ImageDecoder, ImageFormat, ImageReader, Limits,
};

const MAX_PIXELS: u64 = 24_000_000;

pub fn is_candidate(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["gif", "png", "apng", "webp"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        })
}

struct Source<'a> {
    frames: Frames<'a>,
    repeats: LoopCount,
    orientation: Orientation,
}

fn open(path: &Path) -> Option<Source<'static>> {
    let reader = ImageReader::new(BufReader::new(File::open(path).ok()?))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let mut input = reader.into_inner();
    let mut limits = Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(288_000_000);
    match format {
        ImageFormat::Gif => {
            let repeats = match gif::DecodeOptions::new()
                .read_info(&mut input)
                .ok()?
                .repeat()
            {
                gif::Repeat::Infinite => LoopCount::Infinite,
                gif::Repeat::Finite(repeats) => {
                    LoopCount::Finite(NonZeroU32::new(u32::from(repeats) + 1)?)
                }
            };
            input.rewind().ok()?;
            let mut decoder = GifDecoder::new(input).ok()?;
            decoder.set_limits(limits).ok()?;
            within_budget(&decoder).then(|| Source {
                repeats,
                frames: decoder.into_frames(),
                orientation: Orientation::NoTransforms,
            })
        }
        ImageFormat::Png => {
            let mut decoder = PngDecoder::with_limits(input, limits).ok()?;
            if !within_budget(&decoder) || !decoder.is_apng().ok()? {
                return None;
            }
            let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
            Some(source(decoder.apng().ok()?, orientation))
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(input).ok()?;
            if !decoder.has_animation() || !within_budget(&decoder) {
                return None;
            }
            let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
            Some(source(decoder, orientation))
        }
        _ => None,
    }
}

fn within_budget(decoder: &impl ImageDecoder) -> bool {
    let (width, height) = decoder.dimensions();
    width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

fn source<'a>(decoder: impl AnimationDecoder<'a>, orientation: Orientation) -> Source<'a> {
    Source {
        repeats: decoder.loop_count(),
        frames: decoder.into_frames(),
        orientation,
    }
}

struct Surface {
    rgba: ColorImage,
    native_size: bool,
    delay: Duration,
}

struct Request {
    path: Arc<Path>,
    edge: u32,
    output: SyncSender<Surface>,
    cancelled: Arc<AtomicBool>,
}

pub struct Worker {
    input: Sender<Request>,
}

impl Worker {
    pub fn new(ctx: &Context) -> Self {
        let ctx = ctx.clone();
        let (input, jobs) = mpsc::channel::<Request>();
        std::thread::spawn(move || {
            while let Ok(job) = jobs.recv() {
                let job = jobs.try_iter().last().unwrap_or(job);
                stream(&job, &ctx);
                drop(job);
                ctx.request_repaint();
            }
        });
        Self { input }
    }

    pub fn start(&self, path: Arc<Path>, ctx: &Context) -> Playback {
        let (output, frames) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let edge = ctx.input(|input| input.max_texture_side.clamp(1, 4096)) as u32;
        let _ = self.input.send(Request {
            path,
            edge,
            output,
            cancelled: cancelled.clone(),
        });
        Playback {
            frames,
            cancelled,
            texture: None,
            native_size: false,
            next: None,
            paused_at: None,
            paused: false,
            finished: false,
            #[cfg(feature = "qa")]
            presented: 0,
        }
    }
}

fn stream(job: &Request, ctx: &Context) -> Option<()> {
    if job.cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let animation = open(&job.path)?;
    let repeats = match animation.repeats {
        LoopCount::Infinite => None,
        LoopCount::Finite(count) => Some(u64::from(count.get())),
    };
    let mut current = animation;
    for iteration in 1_u64.. {
        if job.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let first = current.frames.next()?.ok()?;
        let second = current.frames.next()?.ok()?;
        for frame in [Ok(first), Ok(second)].into_iter().chain(current.frames) {
            if job.cancelled.load(Ordering::Relaxed) {
                return None;
            }
            let surface = prepare(frame.ok()?, current.orientation, job.edge);
            job.output.send(surface).ok()?;
            ctx.request_repaint();
        }
        if repeats == Some(iteration) {
            break;
        }
        current = open(&job.path)?;
    }
    Some(())
}

fn prepare(frame: Frame, orientation: Orientation, edge: u32) -> Surface {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    let ms = if numerator == 0 {
        100.0
    } else {
        (f64::from(numerator) / f64::from(denominator)).max(10.0)
    };
    let mut pixels = DynamicImage::ImageRgba8(frame.into_buffer());
    pixels.apply_orientation(orientation);
    let native_size = pixels.width().max(pixels.height()) <= edge;
    if !native_size {
        pixels = pixels.thumbnail(edge, edge);
    }
    let pixels = pixels.into_rgba8();
    Surface {
        rgba: ColorImage::from_rgba_unmultiplied(
            [pixels.width() as usize, pixels.height() as usize],
            pixels.as_raw(),
        ),
        native_size,
        delay: Duration::from_secs_f64(ms / 1000.0),
    }
}

pub struct Playback {
    frames: Receiver<Surface>,
    cancelled: Arc<AtomicBool>,
    pub texture: Option<TextureHandle>,
    pub native_size: bool,
    next: Option<Instant>,
    paused_at: Option<Instant>,
    pub paused: bool,
    pub finished: bool,
    #[cfg(feature = "qa")]
    pub presented: usize,
}

impl Playback {
    pub fn update(&mut self, ctx: &Context, suspended: bool) {
        self.advance(ctx, Instant::now(), suspended);
    }

    fn advance(&mut self, ctx: &Context, now: Instant, suspended: bool) {
        if self.finished {
            return;
        }
        if self.texture.is_some() && (self.paused || suspended) {
            self.paused_at.get_or_insert(now);
            return;
        }
        if let Some(paused) = self.paused_at.take()
            && let Some(next) = &mut self.next
        {
            *next += now - paused;
        }
        if let Some(deadline) = self.next
            && deadline > now
        {
            ctx.request_repaint_after(deadline - now);
            return;
        }
        let surface = match self.frames.try_recv() {
            Ok(surface) => surface,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.finished = true;
                return;
            }
        };
        self.native_size = surface.native_size;
        if let Some(texture) = &mut self.texture {
            texture.set(surface.rgba, TextureOptions::LINEAR);
        } else {
            self.texture =
                Some(ctx.load_texture("animation", surface.rgba, TextureOptions::LINEAR));
        }
        let available = self
            .next
            .filter(|deadline| now - *deadline <= Duration::from_millis(20))
            .unwrap_or(now);
        let next = (available + surface.delay).max(now + Duration::from_millis(5));
        self.next = Some(next);
        ctx.request_repaint_after(next - now);
        #[cfg(feature = "qa")]
        {
            self.presented += 1;
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Rgba, RgbaImage};

    fn sample(color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(180, 120, |x, y| {
            if (8..172).contains(&x) && (8..112).contains(&y) {
                Rgba(color)
            } else {
                Rgba([27, 29, 31, 255])
            }
        })
    }

    fn write_gif(path: &Path, repeat: Option<Repeat>, pixels: &[RgbaImage]) {
        let mut encoder = GifEncoder::new(File::create(path).unwrap());
        if let Some(repeat) = repeat {
            encoder.set_repeat(repeat).unwrap();
        }
        encoder
            .encode_frames(
                pixels.iter().cloned().map(|pixels| {
                    Frame::from_parts(pixels, 0, 0, Delay::from_numer_denom_ms(300, 1))
                }),
            )
            .unwrap();
    }

    #[test]
    fn animation_decodes_gif_apng_and_webp_using_each_formats_repeat_count() {
        let temporary = tempfile::tempdir().unwrap();
        let folder = temporary.path();
        let colors = [[219, 54, 48, 255], [36, 185, 215, 255]];
        let samples = colors.map(sample);
        let gif = folder.join("アニメ.gif");
        write_gif(&gif, None, &samples);
        let repeat_gif = folder.join("repeat.gif");
        write_gif(&repeat_gif, Some(Repeat::Finite(1)), &samples);
        let infinite_gif = folder.join("infinite.gif");
        write_gif(&infinite_gif, Some(Repeat::Infinite), &samples);
        assert!(matches!(
            open(&infinite_gif).unwrap().repeats,
            LoopCount::Infinite
        ));

        let apng = folder.join("アニメ.apng");
        let mut encoder = png::Encoder::new(File::create(&apng).unwrap(), 180, 120);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(2, 1).unwrap();
        encoder.set_frame_delay(3, 10).unwrap();
        let mut writer = encoder.write_header().unwrap();
        for sample in &samples {
            writer.write_image_data(sample.as_raw()).unwrap();
        }
        writer.finish().unwrap();

        let webp = folder.join("アニメ.webp");
        let mut config = webp::WebPConfig::new().unwrap();
        config.lossless = 1;
        let mut encoder = webp::AnimEncoder::new(180, 120, &config);
        encoder.set_loop_count(1);
        for (index, sample) in samples.iter().enumerate() {
            encoder.add_frame(webp::AnimFrame::from_rgba(
                sample.as_raw(),
                180,
                120,
                (index as i32) * 300,
            ));
        }
        std::fs::write(&webp, &*encoder.encode()).unwrap();

        let ctx = Context::default();
        let worker = Worker::new(&ctx);
        for (path, frame_count) in [(&gif, 2), (&repeat_gif, 4), (&apng, 2), (&webp, 2)] {
            let player = worker.start(Arc::from(path.as_path()), &ctx);
            for index in 0..frame_count {
                let frame = player.frames.recv_timeout(Duration::from_secs(3)).unwrap();
                assert_eq!(frame.rgba[(90, 60)].to_array(), colors[index % 2]);
                assert_eq!(frame.delay, Duration::from_millis(300));
            }
            assert!(matches!(
                player.frames.recv_timeout(Duration::from_secs(3)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
        }

        if let Some(directory) = std::env::var_os("XYVIEW_TEST_ANIMATION_FIXTURES") {
            let directory = std::path::PathBuf::from(directory);
            std::fs::create_dir_all(&directory).unwrap();
            for path in [&gif, &apng, &webp] {
                std::fs::copy(path, directory.join(path.file_name().unwrap())).unwrap();
            }
        }
    }

    #[test]
    fn animation_pause_preserves_remaining_delay_and_still_images_leave_no_player_texture() {
        let tmp = tempfile::tempdir().unwrap();
        let gif = tmp.path().join("animation.gif");
        let static_png = tmp.path().join("still.png");
        let red = sample([219, 54, 48, 255]);
        red.save(&static_png).unwrap();
        write_gif(
            &gif,
            Some(Repeat::Infinite),
            &[red, sample([36, 185, 215, 255])],
        );
        let ctx = Context::default();
        let worker = Worker::new(&ctx);
        let mut player = worker.start(Arc::from(gif.as_path()), &ctx);
        let expected = Instant::now();
        while player.texture.is_none() {
            assert!(expected.elapsed() < Duration::from_secs(3));
            player.advance(&ctx, expected, false);
            std::thread::yield_now();
        }
        let first = player.next.unwrap();
        assert_eq!(first - expected, Duration::from_millis(300));
        player.advance(&ctx, expected + Duration::from_millis(100), true);
        player.advance(&ctx, expected + Duration::from_millis(900), true);
        assert_eq!(player.next, Some(first));
        player.advance(&ctx, expected + Duration::from_secs(1), false);
        assert_eq!(player.next, Some(expected + Duration::from_millis(1200)));
        drop(player);
        let still = worker.start(Arc::from(static_png.as_path()), &ctx);
        assert!(matches!(
            still.frames.recv_timeout(Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(still.texture.is_none());
    }
}
