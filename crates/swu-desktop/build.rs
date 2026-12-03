use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=ui/app.slint");
    println!("cargo:rerun-if-changed=ui/components.slint");
    println!("cargo:rerun-if-changed=ui/about_slint.slint");

    slint_build::compile("ui/app.slint").expect("compile Slint desktop UI");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        embed_windows_version_resource();
    }
}

fn find_rc_exe(arch: &str) -> Option<PathBuf> {
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let sdk_arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => return None,
    };
    if let (Ok(sdk_dir), Ok(sdk_ver)) = (env::var("WindowsSdkDir"), env::var("WindowsSdkVersion")) {
        let candidate = PathBuf::from(sdk_dir)
            .join("bin")
            .join(sdk_ver.trim_end_matches(['\\', '/']))
            .join(sdk_arch)
            .join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let pf86 = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let kits_bin = pf86.join("Windows Kits").join("10").join("bin");
    let entries = fs::read_dir(&kits_bin).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    versions.reverse();
    for ver_dir in versions {
        let candidate = ver_dir.join(sdk_arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn embed_windows_version_resource() {
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".to_owned());
    let Some(rc_exe) = find_rc_exe(&arch) else {
        if cfg!(windows) {
            panic!("Windows SDK rc.exe not found for embedding SWUCheckin version metadata");
        }
        return;
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR set"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".to_owned());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".to_owned());
    let patch = env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".to_owned());

    let rc_content = format!(
        r#"#pragma code_page(65001)
1 VERSIONINFO
FILEVERSION {major}, {minor}, {patch}, 0
PRODUCTVERSION {major}, {minor}, {patch}, 0
FILEFLAGSMASK 0x3f
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
{{
    BLOCK "StringFileInfo"
    {{
        BLOCK "040904b0"
        {{
            VALUE "CompanyName", "MatchAll"
            VALUE "FileDescription", "SWU Checkin"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "SWUCheckin"
            VALUE "OriginalFilename", "SWUCheckin.exe"
            VALUE "ProductName", "SWU Checkin"
            VALUE "ProductVersion", "{version}"
        }}
    }}
    BLOCK "VarFileInfo"
    {{
        VALUE "Translation", 0x0409, 0x04b0
    }}
}}
"#
    );

    let rc_path = out_dir.join("swu_version.rc");
    let res_path = out_dir.join("swu_version.res");
    fs::write(&rc_path, rc_content).expect("write version resource script");

    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg(format!("/fo{}", res_path.display()))
        .arg(&rc_path)
        .status()
        .expect("run Windows resource compiler rc.exe");
    assert!(
        status.success(),
        "rc.exe failed to compile version resource"
    );
    if Path::new(&res_path).is_file() {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}
