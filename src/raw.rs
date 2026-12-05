#[cfg(windows)]
mod native {
    use image::{DynamicImage, ImageBuffer, ImageDecoder, ImageReader, Rgb, Rgba, RgbaImage};
    use libloading::Library;
    use std::ffi::{c_int, c_uint, c_void};
    use std::io::Cursor;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::NonNull;
    use std::sync::OnceLock;

    type Handle = *mut c_void;
    type Action = unsafe extern "C" fn(Handle) -> c_int;
    type Output = unsafe extern "C" fn(Handle, *mut c_int) -> *mut Processed;
    type Progress = unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_int) -> c_int;
    type SetProgress = unsafe extern "C" fn(Handle, Option<Progress>, *mut c_void);

    #[repr(C)]
    struct Processed {
        kind: c_int,
        height: u16,
        width: u16,
        colors: u16,
        bits: u16,
        size: c_uint,
        data: [u8; 1],
    }

    struct Api {
        _library: Library,
        init: unsafe extern "C" fn(c_uint) -> Handle,
        close: unsafe extern "C" fn(Handle),
        open: unsafe extern "C" fn(Handle, *const u16) -> c_int,
        unpack_thumb: Action,
        unpack: Action,
        process: Action,
        thumb: Output,
        image: Output,
        clear: unsafe extern "C" fn(*mut Processed),
        width: Action,
        height: Action,
        demosaic: unsafe extern "C" fn(Handle, c_int),
        set_progress: Option<SetProgress>,
    }

    impl Api {
        fn load(path: &Path) -> Option<Self> {
            let library = unsafe { Library::new(path) }.ok()?;
            macro_rules! symbol {
                ($name:literal) => {
                    *unsafe { library.get(concat!("libraw_", $name, "\0").as_bytes()) }.ok()?
                };
            }
            Some(Self {
                init: symbol!("init"),
                close: symbol!("close"),
                open: symbol!("open_wfile"),
                unpack_thumb: symbol!("unpack_thumb"),
                unpack: symbol!("unpack"),
                process: symbol!("dcraw_process"),
                thumb: symbol!("dcraw_make_mem_thumb"),
                image: symbol!("dcraw_make_mem_image"),
                clear: symbol!("dcraw_clear_mem"),
                width: symbol!("get_raw_width"),
                height: symbol!("get_raw_height"),
                demosaic: symbol!("set_demosaic"),
                set_progress: unsafe { library.get(b"libraw_set_progress_handler\0") }
                    .ok()
                    .map(|symbol| *symbol),
                _library: library,
            })
        }
    }

    struct Session<'a> {
        api: &'a Api,
        raw: NonNull<c_void>,
    }

    impl<'a> Session<'a> {
        fn open(api: &'a Api, path: &Path) -> Option<Self> {
            let filename: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let session = Self {
                api,
                raw: NonNull::new(unsafe { (api.init)(0) })?,
            };
            (unsafe { (api.open)(session.raw.as_ptr(), filename.as_ptr()) } == 0).then_some(session)
        }

        fn embedded(&self, edge: u32) -> Option<RgbaImage> {
            if unsafe { (self.api.unpack_thumb)(self.raw.as_ptr()) } != 0 {
                return None;
            }
            self.output(self.api.thumb, edge)
        }

        fn with_progress<T>(
            &self,
            wanted: &(dyn Fn() -> bool + Sync),
            action: impl FnOnce() -> T,
        ) -> T {
            struct Registration {
                handle: Handle,
                set: SetProgress,
            }
            impl Drop for Registration {
                fn drop(&mut self) {
                    unsafe { (self.set)(self.handle, None, std::ptr::null_mut()) };
                }
            }
            unsafe extern "C" fn wants_frame(
                data: *mut c_void,
                _: c_uint,
                _: c_int,
                _: c_int,
            ) -> c_int {
                // LibRaw calls this during the synchronous operation, while the reference lives.
                let wanted = unsafe { &*data.cast::<&(dyn Fn() -> bool + Sync)>() };
                let needed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(*wanted))
                    .unwrap_or(false);
                c_int::from(!needed)
            }
            let _registration = self.api.set_progress.map(|set| {
                let handle = self.raw.as_ptr();
                unsafe {
                    set(
                        handle,
                        Some(wants_frame),
                        std::ptr::from_ref(&wanted).cast_mut().cast(),
                    )
                };
                Registration { handle, set }
            });
            action()
        }

        fn develop(&self, edge: u32, fast: bool) -> Option<RgbaImage> {
            let handle = self.raw.as_ptr();
            unsafe {
                let width = i64::from((self.api.width)(handle));
                let height = i64::from((self.api.height)(handle));
                // Bound working memory for native demosaicing by the input sensor size.
                if width <= 0 || height <= 0 || width * height > 80_000_000 {
                    return None;
                }
                if fast {
                    (self.api.demosaic)(handle, 0);
                }
                if (self.api.unpack)(handle) != 0 || (self.api.process)(handle) != 0 {
                    return None;
                }
            }
            self.output(self.api.image, edge)
        }

        fn output(&self, get: Output, edge: u32) -> Option<RgbaImage> {
            let mut error = 0;
            let data = NonNull::new(unsafe { get(self.raw.as_ptr(), &mut error) })?;
            let image = NativeImage {
                data,
                clear: self.api.clear,
            };
            if error == 0 { image.scaled(edge) } else { None }
        }
    }

    impl Drop for Session<'_> {
        fn drop(&mut self) {
            unsafe { (self.api.close)(self.raw.as_ptr()) };
        }
    }

    struct NativeImage {
        data: NonNull<Processed>,
        clear: unsafe extern "C" fn(*mut Processed),
    }

    impl NativeImage {
        fn scaled(&self, edge: u32) -> Option<RgbaImage> {
            // The C API keeps this flexible array alive until libraw_dcraw_clear_mem.
            let meta = unsafe { self.data.as_ref() };
            let count = usize::try_from(meta.size).ok()?;
            let data = unsafe { std::slice::from_raw_parts(meta.data.as_ptr(), count) };
            match meta.kind {
                1 => {
                    let mut reader =
                        ImageReader::with_format(Cursor::new(data), image::ImageFormat::Jpeg);
                    let mut limits = image::Limits::default();
                    limits.max_image_width = Some(12_000);
                    limits.max_image_height = Some(12_000);
                    limits.max_alloc = Some(160 * 1024 * 1024);
                    reader.limits(limits);
                    let mut decoder = reader.into_decoder().ok()?;
                    let orientation = decoder.orientation().ok();
                    let mut picture = DynamicImage::from_decoder(decoder)
                        .ok()?
                        .thumbnail(edge, edge);
                    if let Some(orientation) = orientation {
                        picture.apply_orientation(orientation);
                    }
                    Some(picture.into_rgba8())
                }
                2 if meta.colors == 3 && meta.bits == 8 => {
                    let (width, height) = (u32::from(meta.width), u32::from(meta.height));
                    if width == 0 || height == 0 {
                        return None;
                    }
                    let rgb = ImageBuffer::<Rgb<u8>, _>::from_raw(width, height, data)?;
                    let largest = width.max(height);
                    if largest > edge {
                        let scaled = image::imageops::thumbnail(
                            &rgb,
                            (width * edge / largest).max(1),
                            (height * edge / largest).max(1),
                        );
                        return Some(RgbaImage::from_fn(
                            scaled.width(),
                            scaled.height(),
                            |x, y| {
                                let [r, g, b] = scaled.get_pixel(x, y).0;
                                Rgba([r, g, b, 255])
                            },
                        ));
                    }
                    Some(RgbaImage::from_fn(width, height, |x, y| {
                        let [r, g, b] = rgb.get_pixel(x, y).0;
                        Rgba([r, g, b, 255])
                    }))
                }
                _ => None,
            }
        }
    }

    impl Drop for NativeImage {
        fn drop(&mut self) {
            unsafe { (self.clear)(self.data.as_ptr()) };
        }
    }

    fn runtime() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| Api::load(&std::env::current_exe().ok()?.with_file_name("libraw.dll")))
            .as_ref()
    }

    pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
        let api = runtime()?;
        let session = Session::open(api, path)?;
        let handle = session.raw.as_ptr();
        let width = unsafe { (api.width)(handle) }.try_into().ok()?;
        let height = unsafe { (api.height)(handle) }.try_into().ok()?;
        (width != 0 && height != 0).then_some((width, height))
    }

    pub fn read(path: &Path, edge: u32, thumbnail: bool) -> Option<RgbaImage> {
        let api = runtime()?;
        let session = Session::open(api, path)?;
        if thumbnail {
            session
                .embedded(edge)
                .or_else(|| session.develop(edge, true))
        } else {
            session
                .develop(edge, false)
                .or_else(|| Session::open(api, path)?.embedded(edge))
        }
    }

    pub fn develop_original(path: &Path, edge: u32) -> Option<RgbaImage> {
        develop_original_when_wanted(path, edge, &|| true)
    }

    pub fn develop_original_when_wanted(
        path: &Path,
        edge: u32,
        wanted: &(dyn Fn() -> bool + Sync),
    ) -> Option<RgbaImage> {
        if !wanted() {
            return None;
        }
        let session = Session::open(runtime()?, path)?;
        session.with_progress(wanted, || {
            wanted().then(|| session.develop(edge, false)).flatten()
        })
    }

    pub fn thumbnail(
        path: &Path,
        edge: u32,
        prefer_embedded: bool,
        wanted: &(dyn Fn() -> bool + Sync),
    ) -> Option<RgbaImage> {
        if !wanted() {
            return None;
        }
        let session = Session::open(runtime()?, path)?;
        session.with_progress(wanted, || {
            if prefer_embedded
                && wanted()
                && let Some(image) = session.embedded(edge)
            {
                return Some(image);
            }
            wanted().then(|| session.develop(edge, true)).flatten()
        })
    }

    #[cfg(test)]
    #[test]
    fn real_camera_files_can_be_thumbnailed_and_developed() {
        let (Some(dll), Some(fixtures)) = (
            std::env::var_os("XYVIEW_RAW_TEST_DLL"),
            std::env::var_os("XYVIEW_RAW_TEST_DIR"),
        ) else {
            return;
        };
        let api = Api::load(Path::new(&dll)).expect("LibRaw runtime");
        let mut tested = 0;
        for item in std::fs::read_dir(fixtures).unwrap() {
            let path = item.unwrap().path();
            if !crate::catalog::is_raw(&path) {
                continue;
            }
            let session = Session::open(&api, &path).expect("identify RAW");
            let thumb = session
                .embedded(192)
                .or_else(|| session.develop(192, true))
                .expect("thumbnail");
            assert!(thumb.width().max(thumb.height()) <= 192);
            let session = Session::open(&api, &path).unwrap();
            let developed = session.develop(1280, false).expect("develop RAW");
            assert_eq!(developed.width().max(developed.height()), 1280);
            assert!(developed.pixels().any(|pixel| pixel.0[..3] != [0, 0, 0]));
            tested += 1;
        }
        assert!(tested >= 1);
        eprintln!("Validated {tested} camera RAW files");
    }

    #[cfg(test)]
    #[test]
    fn native_progress_handler_aborts_an_obsolete_raw_decode() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (Some(dll), Some(fixtures)) = (
            std::env::var_os("XYVIEW_RAW_TEST_DLL"),
            std::env::var_os("XYVIEW_RAW_TEST_DIR"),
        ) else {
            return;
        };
        let api = Api::load(Path::new(&dll)).expect("LibRaw runtime");
        assert!(api.set_progress.is_some());
        let path = Path::new(&fixtures).join("Sony-a7III.ARW");
        let session = Session::open(&api, &path).unwrap();
        let callbacks = AtomicUsize::new(0);
        let image = session.with_progress(
            &|| {
                callbacks.fetch_add(1, Ordering::Relaxed);
                false
            },
            || session.develop(192, true),
        );
        assert!(image.is_none());
        assert!(callbacks.load(Ordering::Relaxed) > 0);
    }
}

#[cfg(windows)]
pub use native::{develop_original, develop_original_when_wanted, dimensions, read, thumbnail};

#[cfg(not(windows))]
pub fn develop_original(_path: &std::path::Path, _edge: u32) -> Option<image::RgbaImage> {
    None
}

#[cfg(not(windows))]
pub fn develop_original_when_wanted(
    _path: &std::path::Path,
    _edge: u32,
    _wanted: &(dyn Fn() -> bool + Sync),
) -> Option<image::RgbaImage> {
    None
}

#[cfg(not(windows))]
pub fn thumbnail(
    _path: &std::path::Path,
    _edge: u32,
    _prefer_embedded: bool,
    _wanted: &(dyn Fn() -> bool + Sync),
) -> Option<image::RgbaImage> {
    None
}

#[cfg(not(windows))]
pub fn dimensions(_path: &std::path::Path) -> Option<(u32, u32)> {
    None
}

#[cfg(not(windows))]
pub fn read(_path: &std::path::Path, _edge: u32, _thumbnail: bool) -> Option<image::RgbaImage> {
    None
}
