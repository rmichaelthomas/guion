//! Symbolic links for tests on every system.

use std::io;
use std::path::Path;

/// Makes a symbolic link at `link` that leads to `target`, as `ln -s` does. Windows keeps links to
/// files and to directories apart, so there a target that is a directory gets a directory link.
pub fn symlink(target: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    let (target, link) = (target.as_ref(), link.as_ref());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let target = target.to_str().expect("a UTF-8 path").replace('/', "\\");
        if link.parent().expect("a parent").join(&target).is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
}
