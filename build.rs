//! Embeds the icon and manifest resource into the executable.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/rustfence.rc");
    println!("cargo:rerun-if-changed=assets/rustfence.ico");
    println!("cargo:rerun-if-changed=assets/rustfence.manifest");
    println!("cargo:rerun-if-changed=build.rs");

    embed_installer_payload();
    check_embedded_version();
    if build_with_windows_sdk() {
        return;
    }
    // Fallback for toolchains that ship windres (or MSVC environments).
    let res = embed_resource::compile("assets/rustfence.rc", embed_resource::NONE);
    res.manifest_optional().ok();
}

/// For the setup binary (`--features installer`): write a small file in OUT_DIR that points
/// `include_bytes!` at the built app binaries and the docs, so the installer carries them
/// without keeping a second copy in git. The app binaries must be built first.
fn embed_installer_payload() {
    if std::env::var_os("CARGO_FEATURE_INSTALLER").is_none() {
        return;
    }
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    // OUT_DIR is <target>/<profile>/build/<pkg>/<hash>/out; the profile dir is the parent
    // of the nearest `build` folder above it.
    let profile_dir = out_dir
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(|p| p.parent())
        .expect("profile directory above OUT_DIR/build")
        .to_path_buf();
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let files = [
        ("APP_BYTES", profile_dir.join("rustfence.exe")),
        ("CLI_BYTES", profile_dir.join("rustfence-cli.exe")),
        ("README_BYTES", manifest_dir.join("README.md")),
        ("LICENSE_BYTES", manifest_dir.join("LICENSE")),
    ];
    let mut code = String::new();
    for (name, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        assert!(
            path.is_file(),
            "installer payload missing: {}\nBuild the app first: cargo build --release --bins",
            path.display()
        );
        let literal = path
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        code.push_str(&format!(
            "pub static {name}: &[u8] = include_bytes!(\"{literal}\");\n"
        ));
    }
    std::fs::write(out_dir.join("payload.rs"), code).expect("write payload.rs");
}

/// The manifest and resource file carry the Windows version as literal text. Fail the build
/// when any of those literals drift from Cargo.toml, the single source of truth.
fn check_embedded_version() {
    let version = env!("CARGO_PKG_VERSION");
    let parts: Vec<&str> = version.split('.').collect();
    assert!(
        parts.len() == 3 && parts.iter().all(|p| p.parse::<u32>().is_ok()),
        "Cargo.toml version must be numeric YYYY.MONTH.PATCH: {version}"
    );
    let numeric = format!("{},{},{},0", parts[0], parts[1], parts[2]);
    let manifest = std::fs::read_to_string("assets/rustfence.manifest")
        .expect("read assets/rustfence.manifest");
    let expected = format!("version=\"{version}.0\"");
    assert!(
        manifest.contains(&expected),
        "assets/rustfence.manifest must contain {expected} to match Cargo.toml"
    );
    let rc = std::fs::read_to_string("assets/rustfence.rc").expect("read assets/rustfence.rc");
    for expected in [
        format!("FILEVERSION {numeric}"),
        format!("PRODUCTVERSION {numeric}"),
        format!("VALUE \"FileVersion\", \"{version}\""),
        format!("VALUE \"ProductVersion\", \"{version}\""),
    ] {
        assert!(
            rc.contains(&expected),
            "assets/rustfence.rc must contain {expected} to match Cargo.toml"
        );
    }
}

/// Compile the `.rc` with the Windows SDK `rc.exe` and convert it with `cvtres.exe`
/// into a COFF object that the linker can include. Works with the GNU toolchain,
/// which has no `windres`.
fn build_with_windows_sdk() -> bool {
    let Some(rc) = find_rc() else {
        return false;
    };
    let Some(cvtres) = find_cvtres() else {
        return false;
    };
    let out_dir = match std::env::var("OUT_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return false,
    };
    let res_file = out_dir.join("rustfence.res");
    let obj_file = out_dir.join("rustfence_res.obj");

    let rc_status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg("assets/rustfence.rc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status();
    if !matches!(rc_status, Ok(s) if s.success()) {
        return false;
    }
    let machine = if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        "ARM64"
    } else {
        "X64"
    };
    let cvt_status = Command::new(&cvtres)
        .arg("/NOLOGO")
        .arg(format!("/MACHINE:{machine}"))
        .arg(format!("/OUT:{}", obj_file.display()))
        .arg(&res_file)
        .status();
    if !matches!(cvt_status, Ok(s) if s.success()) || !obj_file.exists() {
        return false;
    }
    println!("cargo:rustc-link-arg-bins={}", obj_file.display());
    true
}

fn find_rc() -> Option<PathBuf> {
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("x64").join("rc.exe").exists())
        .collect();
    versions.sort();
    versions.pop().map(|p| p.join("x64").join("rc.exe"))
}

fn find_cvtres() -> Option<PathBuf> {
    for root in [
        r"C:\Program Files (x86)\Microsoft Visual Studio\2022",
        r"C:\Program Files\Microsoft Visual Studio\2022",
        r"C:\Program Files (x86)\Microsoft Visual Studio\2019",
        r"C:\Program Files\Microsoft Visual Studio\2019",
    ] {
        let Ok(editions) = std::fs::read_dir(root) else {
            continue;
        };
        let mut msvc_dirs: Vec<PathBuf> = Vec::new();
        for edition in editions.filter_map(|e| e.ok()) {
            let tools = edition.path().join("VC").join("Tools").join("MSVC");
            if let Ok(vers) = std::fs::read_dir(&tools) {
                msvc_dirs.extend(vers.filter_map(|e| e.ok()).map(|e| e.path()));
            }
        }
        msvc_dirs.sort();
        for dir in msvc_dirs.into_iter().rev() {
            for host in ["Hostx64", "Hostx86"] {
                let candidate = dir.join("bin").join(host).join("x64").join("cvtres.exe");
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}
