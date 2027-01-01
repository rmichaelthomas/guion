//! The parts of an application package that differ between systems: what its files are called,
//! the launchers, and how a finished package is put in its place.

use std::path::{Component, Path};

/// The Guion runtime inside a package.
pub const RUNTIME_FILE: &str = if cfg!(windows) { "guion.exe" } else { "guion" };

/// The file people run.
pub const LAUNCHER_FILE: &str = if cfg!(windows) { "run.cmd" } else { "run" };

/// A path as text with `/` between its parts on every system, so that a report, a digest or a
/// message made on Windows reads the same as one made elsewhere. A part that is not valid Unicode
/// is shown with replacement characters. Windows takes `/` too, except in the `\\?\` form of a
/// path, which is left as it is.
pub fn slash_path(path: &Path) -> String {
    if cfg!(windows) && !path.as_os_str().as_encoded_bytes().starts_with(br"\\?\") {
        path.to_string_lossy().replace('\\', "/")
    } else {
        path.to_string_lossy().into_owned()
    }
}

/// Whether two package paths would meet: one is the other, or lies below it. Windows file names
/// have no case, so there `Run.cmd` is `run.cmd`.
pub fn paths_meet(left: &Path, right: &Path) -> bool {
    paths_meet_with(left, right, cfg!(windows))
}

fn paths_meet_with(left: &Path, right: &Path, ignore_case: bool) -> bool {
    left.components()
        .zip(right.components())
        .all(|(left, right)| match (left, right) {
            (Component::Normal(left), Component::Normal(right)) if ignore_case => {
                left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
            }
            _ => left == right,
        })
}

/// The launcher of a package on Windows.
///
/// `%~dp0` is read in a subroutine because at the top level it can be wrong when the script was
/// started through `PATH` with quotes around its name. A folder is passed as `folder\.`, since a
/// folder that ends in `\` would otherwise escape the closing quote. Delayed expansion is off so
/// that `!` in a path or an argument stays as it is.
pub const WINDOWS_LAUNCHER: &str = "@echo off\r
setlocal EnableExtensions DisableDelayedExpansion\r
call :locate\r
if not \"%GUION_VERIFY_PACKAGE%\"==\"1\" goto launch\r
\"%GUION_LAUNCH_DIR%guion.exe\" verify-package \"%GUION_LAUNCH_DIR%.\" >nul\r
if errorlevel 1 exit /b 1\r
:launch\r
set \"GUION_LAUNCH_ROOT=%CD%\"\r
if defined GUION_FILE_ROOT set \"GUION_LAUNCH_ROOT=%GUION_FILE_ROOT%\"\r
\"%GUION_LAUNCH_DIR%guion.exe\" run --file-root \"%GUION_LAUNCH_ROOT%\\.\" \"%GUION_LAUNCH_DIR%app.gub\" -- %*\r
exit /b %ERRORLEVEL%\r
:locate\r
set \"GUION_LAUNCH_DIR=%~dp0\"\r
exit /b 0\r
";

/// The mark by which `guion install` knows a command it may replace.
pub const MANAGED_MARK: &str = "managed by guion";

/// The name `guion install` gives the command of the application `id`.
pub fn command_file(id: &str) -> String {
    if cfg!(windows) {
        format!("{id}.cmd")
    } else {
        id.to_owned()
    }
}

/// The command `guion install` writes: it hands over to the launcher of the installed package.
pub fn command_text(id: &str, version: &str) -> String {
    if cfg!(windows) {
        windows_command_text(id, version)
    } else {
        format!(
            "#!/bin/sh\n# {MANAGED_MARK}\nset -eu\nHERE=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\nexec \"$HERE/../share/guion/apps/{id}/{version}/run\" \"$@\"\n"
        )
    }
}

/// A batch file that names another without `call` does not come back, so the exit status is the
/// launcher's, and `call`, which would expand `%` in the arguments again, is not needed.
fn windows_command_text(id: &str, version: &str) -> String {
    format!(
        "@echo off\r\nrem {MANAGED_MARK}\r\nsetlocal EnableExtensions DisableDelayedExpansion\r\ncall :locate\r\n\"%GUION_LAUNCH_DIR%..\\share\\guion\\apps\\{id}\\{version}\\run.cmd\" %*\r\n:locate\r\nset \"GUION_LAUNCH_DIR=%~dp0\"\r\nexit /b 0\r\n"
    )
}

/// Moves a finished folder to a name that must be free; `AlreadyExists` when it is not. One call
/// both checks and moves, so two packagers cannot both succeed.
///
/// Windows refuses to move a folder while another program has a file in it open, and a virus
/// scanner opens a new executable as soon as it is written. That passes, so it is tried again for
/// about three seconds.
#[cfg(windows)]
pub fn move_new_directory(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;

    // The resolved form of a path (`\\?\C:\...`) has no length limit.
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let path = std::fs::canonicalize(parent)?.join(name);
        let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
        if wide.contains(&0) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        wide.push(0);
        Ok(wide)
    };
    let (source, target) = (wide(from)?, wide(to)?);
    let mut wait = std::time::Duration::from_millis(25);
    loop {
        // SAFETY: both strings end in a zero and live until the call returns. No flag is given,
        // so an existing target makes the call fail.
        if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if std::fs::symlink_metadata(to).is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        let passing = matches!(
            error.raw_os_error(),
            Some(ACCESS_DENIED | SHARING_VIOLATION)
        );
        if !passing || wait > std::time::Duration::from_secs(1) {
            return Err(error);
        }
        std::thread::sleep(wait);
        wait *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_paths_meet_when_one_holds_the_other() {
        let meet = |left: &str, right: &str, ignore_case| {
            paths_meet_with(Path::new(left), Path::new(right), ignore_case)
        };
        assert!(meet("licenses/mine.txt", "licenses", false));
        assert!(meet("licenses", "licenses/rust", false));
        assert!(!meet("licenses2", "licenses", false));
        assert!(!meet("Run.CMD", "run.cmd", false));
        assert!(meet("Run.CMD", "run.cmd", true));
        assert!(!meet("data/run.cmd", "run.cmd", true));
    }

    #[test]
    fn windows_launchers_are_plain_batch_files() {
        let command = windows_command_text("my-app", "1.2.0");
        for text in [WINDOWS_LAUNCHER, &command] {
            // cmd.exe reads a batch file in the code page of its console, and finds labels
            // reliably only when every line ends in CR LF.
            assert!(text.is_ascii(), "{text}");
            assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
            assert!(text.starts_with("@echo off\r\n") && text.ends_with("\r\n"));
            assert!(text.contains("\r\n:locate\r\nset \"GUION_LAUNCH_DIR=%~dp0\"\r\n"));
        }
        assert!(command.contains("\r\nrem managed by guion\r\n"));
        assert!(command.contains(r"\share\guion\apps\my-app\1.2.0\run.cmd"));
        assert!(WINDOWS_LAUNCHER.contains(r#""%GUION_LAUNCH_ROOT%\.""#));
    }

    #[test]
    fn relative_paths_are_written_with_forward_slashes() {
        let path: std::path::PathBuf = ["data", "names", "a.txt"].iter().collect();
        assert_eq!(slash_path(&path), "data/names/a.txt");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_moves_only_to_a_free_name() {
        let root = std::env::temp_dir().join(format!("guion-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("stage")).unwrap();
        std::fs::write(root.join("stage/a.txt"), "a").unwrap();
        std::fs::create_dir(root.join("taken")).unwrap();
        let error = move_new_directory(&root.join("stage"), &root.join("taken")).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        move_new_directory(&root.join("stage"), &root.join("free")).unwrap();
        assert!(root.join("free/a.txt").is_file() && !root.join("stage").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
