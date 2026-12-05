use std::env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/xyview.rc");
    println!("cargo:rerun-if-changed=assets/xyview.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    for variable in [
        "RC",
        "WindowsSdkDir",
        "WindowsSDKVersion",
        "ProgramFiles(x86)",
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
    }
    let resource = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("xyview.res");
    let compiler = env::var_os("RC")
        .or_else(sdk_resource_compiler)
        .unwrap_or_else(|| "rc.exe".into());
    let status = Command::new(compiler)
        .current_dir("assets")
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg("xyview.rc")
        .status()
        .expect("could not start the Windows SDK resource compiler (rc.exe)");
    assert!(
        status.success(),
        "Windows could not compile the XYView icon resource"
    );
    println!("cargo:rustc-link-arg-bin=xyview={}", resource.display());
}

fn sdk_resource_compiler() -> Option<OsString> {
    let root = env::var_os("WindowsSdkDir")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("ProgramFiles(x86)")
                .map(|folder| PathBuf::from(folder).join("Windows Kits/10"))
        })?;
    let bin = root.join("bin");
    let arch = match env::var("HOST").unwrap_or_default().split('-').next() {
        Some("aarch64") => "arm64",
        Some("i686") => "x86",
        _ => "x64",
    };
    let tool = |path: PathBuf| path.join(arch).join("rc.exe");
    if let Ok(version) = env::var("WindowsSDKVersion") {
        let selected = tool(bin.join(version.trim_end_matches(['\\', '/'])));
        if selected.is_file() {
            return Some(selected.into_os_string());
        }
    }
    std::fs::read_dir(&bin)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| tool(entry.path()))
        .filter(|path| path.is_file())
        .max()
        .map(PathBuf::into_os_string)
}
