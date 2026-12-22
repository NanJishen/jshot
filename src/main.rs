#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[cfg(any(windows, test))]
mod dib;
mod document;
#[cfg(any(windows, test))]
mod input;
#[cfg(any(windows, test))]
mod livetext;
#[cfg(any(windows, test))]
mod ocr;
#[cfg(any(windows, test))]
mod ocr_prep;
#[cfg(any(windows, test))]
mod qr;
#[cfg(any(windows, test))]
mod settings;
#[cfg(any(windows, test))]
mod sha256;
#[cfg(any(windows, test))]
mod softmatch;
#[cfg(any(windows, test))]
mod stitch;
mod stroke;
#[cfg(any(windows, test))]
mod translate;
#[cfg(windows)]
mod windows;

fn main() {
    #[cfg(windows)]
    if let Err(error) = windows::run() {
        windows::show_error(&format!("极限截图 无法启动。\n\n{error}"));
        std::process::exit(1);
    }
    #[cfg(not(windows))]
    eprintln!("The JShot MVP currently supports Windows only.");
}

#[cfg(test)]
mod release_tests {
    use std::{fs, path::Path};

    /// A file's text with `\n` line endings: a Windows checkout may turn them into `\r\n`, which
    /// would break the checks that look across two lines.
    fn read(path: &str) -> String {
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
            .unwrap()
            .replace("\r\n", "\n")
    }

    /// A release is tagged `vX.Y.Z`; the executable's resources and the changelog must say the
    /// same version as `Cargo.toml`, or the published build would report the wrong one.
    #[test]
    fn the_version_is_the_same_everywhere() {
        let version = env!("CARGO_PKG_VERSION");
        let numbers = version.replace('.', ",");
        let rc = read("assets/jshot.rc");
        assert!(
            rc.contains(&format!("FILEVERSION {numbers},0")),
            "FILEVERSION in jshot.rc"
        );
        assert!(
            rc.contains(&format!("PRODUCTVERSION {numbers},0")),
            "PRODUCTVERSION in jshot.rc"
        );
        assert!(
            rc.contains(&format!("\"FileVersion\", \"{version}\\0\"")),
            "FileVersion"
        );
        assert!(
            rc.contains(&format!("\"ProductVersion\", \"{version}\\0\"")),
            "ProductVersion"
        );
        assert!(
            read("assets/jshot.manifest")
                .contains(&format!("assemblyIdentity version=\"{version}.0\"")),
            "assembly version in jshot.manifest"
        );
        assert!(
            read("CHANGELOG.md").contains(&format!("## [{version}]")),
            "CHANGELOG.md has no section for {version}"
        );
        let lock = read("Cargo.lock");
        assert!(
            lock.contains(&format!("name = \"jshot\"\nversion = \"{version}\"")),
            "Cargo.lock"
        );
    }
}
