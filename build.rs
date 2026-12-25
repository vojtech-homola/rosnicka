use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/rosnicka.rc");
    println!("cargo:rerun-if-changed=src/icon.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || !cfg!(windows) {
        return;
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    write_icon(&out_dir);
    let resource = out_dir.join("rosnicka.rc");
    let out = out_dir.join("rosnicka.res");
    let contents = format!(
        include_str!("assets/rosnicka.rc"),
        version = env!("CARGO_PKG_VERSION"),
        major = env!("CARGO_PKG_VERSION_MAJOR"),
        minor = env!("CARGO_PKG_VERSION_MINOR"),
        patch = env!("CARGO_PKG_VERSION_PATCH"),
    );
    std::fs::write(&resource, contents).expect("Failed to write Rosnicka version resources");
    let mut candidates = vec![];
    if let Some(sdk) = env::var_os("WindowsSdkDir") {
        let bin = PathBuf::from(sdk).join("bin");
        add_candidates(&bin, &mut candidates);
    }
    if let Some(program_files) = env::var_os("ProgramFiles(x86)") {
        add_candidates(
            &PathBuf::from(program_files).join("Windows Kits/10/bin"),
            &mut candidates,
        );
    }
    let compiler = candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("rc.exe"));
    let status = Command::new(compiler)
        .current_dir(&out_dir)
        .arg("/nologo")
        .arg(format!("/fo{}", out.display()))
        .arg(resource)
        .status()
        .expect("Windows SDK resource compiler (rc.exe) is required");
    assert!(
        status.success(),
        "Failed to compile Rosnicka executable resources"
    );
    println!("cargo:rustc-link-arg-bin=rosnicka={}", out.display());
}
fn add_candidates(bin: &std::path::Path, candidates: &mut Vec<PathBuf>) {
    let mut versions: Vec<_> = std::fs::read_dir(bin)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    versions.sort();
    versions.reverse();
    candidates.extend(versions.into_iter().map(|p| p.join("x64/rc.exe")));
}

#[path = "src/icon.rs"]
mod icon;
fn write_icon(out: &std::path::Path) {
    // ICO directory and a bottom-up BGRA DIB with a transparent mask.
    let mut file = vec![0, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    for n in [
        40u32 + 64 * 64 * 4 + 64 * 8,
        22,
        40,
        64,
        128,
        0x200001,
        0,
        0,
        0,
        0,
        0,
        0,
    ] {
        file.extend(n.to_le_bytes());
    }
    for line in icon::pixels(64).as_chunks::<256>().0.iter().rev() {
        for p in line.as_chunks::<4>().0 {
            file.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    file.extend([0; 512]);
    std::fs::write(out.join("rosnicka.ico"), file).unwrap();
}
