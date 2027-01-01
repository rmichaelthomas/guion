//! What files, the clock and the network need from the operating system beyond the standard library,
//! with one form for Unix and one for Windows: symbolic links, file identity, space on disk and
//! local dates, and connecting to a TCP address.
use std::fs::{self, File, Metadata};
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The name an archive entry has for `relative`: its components joined with `/`, whatever the
/// host's separator is. `None` when a component is not UTF-8.
pub(crate) fn archive_name(relative: &Path) -> Option<String> {
    let mut name = String::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            continue;
        };
        if !name.is_empty() {
            name.push('/');
        }
        name.push_str(part.to_str()?);
    }
    Some(name)
}

/// Why this host cannot make a file with the archive entry path `parts`, or `None`. On Windows a
/// `:` opens an alternate data stream of another file, so the entry would vanish into it without
/// an error.
pub(crate) fn unusable_entry_name(parts: &[String]) -> Option<String> {
    stream_name(parts)
        .filter(|_| cfg!(windows))
        .map(|part| format!("holds `{part}`, and Windows does not allow `:` in a file name"))
}

fn stream_name(parts: &[String]) -> Option<&String> {
    parts.iter().find(|part| part.contains(':'))
}

/// Creates the symbolic link `link` holding `target` as given, never resolving or checking it.
#[cfg(unix)]
pub(crate) fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Creates the symbolic link `link` holding `target`. Windows has one kind of link for files and
/// one for directories, and only follows `\` in a stored target: the target's `/` become `\`, and
/// the link is a directory link when the target is a directory now. Windows lets an account make
/// links when it is an administrator or Developer Mode is on; otherwise this is a permission
/// error.
#[cfg(windows)]
pub(crate) fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    let stored = target.replace('/', "\\");
    let result = if names_directory(&stored, link) {
        std::os::windows::fs::symlink_dir(&stored, link)
    } else {
        std::os::windows::fs::symlink_file(&stored, link)
    };
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    result.map_err(|error| {
        if error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Windows lets this account make symbolic links only as an administrator or with Developer Mode on",
            )
        } else {
            error
        }
    })
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn create_symlink(_target: &str, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symbolic links are not supported on this platform",
    ))
}

#[cfg(windows)]
fn names_directory(target: &str, link: &Path) -> bool {
    let from = link.parent().unwrap_or_else(|| Path::new("."));
    fs::metadata(from.join(target)).is_ok_and(|metadata| metadata.is_dir())
}

/// Finishes the links an archive made, once every entry is out: on Windows a link made before the
/// directory it names is a file link, which cannot be entered, and is made again as a directory
/// link. Nothing to do elsewhere.
pub(crate) fn settle_links(links: &[(PathBuf, String)]) -> io::Result<()> {
    #[cfg(windows)]
    for (link, target) in links {
        use std::os::windows::fs::FileTypeExt;
        let is_file_link =
            fs::symlink_metadata(link).is_ok_and(|found| found.file_type().is_symlink_file());
        if is_file_link && names_directory(&target.replace('/', "\\"), link) {
            fs::remove_file(link)?;
            create_symlink(target, link)?;
        }
    }
    let _ = links;
    Ok(())
}

/// Removes a file or a link itself. Windows removes a link to a directory as a directory.
pub(crate) fn remove_file_or_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, MetadataExt};
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        let metadata = fs::symlink_metadata(path)?;
        let kind = metadata.file_type();
        // `is_symlink` also covers a junction, which is a directory too.
        if kind.is_symlink_dir()
            || (kind.is_symlink() && metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0)
        {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

/// The device and inode of an open file (on Windows the volume and file index).
pub(crate) fn file_identity(file: &File) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        file.metadata()
            .ok()
            .as_ref()
            .and_then(metadata_identity_unix)
    }
    #[cfg(windows)]
    {
        windows_information(file).ok().map(|found| found.identity)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        None
    }
}

/// The identity of the entry at `path` itself, whose `symlink_metadata` is `metadata`.
pub(crate) fn entry_identity(path: &Path, metadata: &Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        let _ = path;
        metadata_identity_unix(metadata)
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        entry_space(path).ok().map(|found| found.identity)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, metadata);
        None
    }
}

#[cfg(unix)]
fn metadata_identity_unix(metadata: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

/// What a disk-usage walk needs to know about one entry.
#[cfg(any(unix, windows))]
pub(crate) struct EntrySpace {
    /// The device (volume) and inode (file index).
    pub(crate) identity: (u64, u64),
    /// How many names the file has.
    pub(crate) names: u64,
    /// The bytes allocated to it on disk.
    pub(crate) allocated: u64,
    /// A directory itself, not a link to one.
    pub(crate) is_directory: bool,
}

/// The space the entry at `path` takes, without following a link.
#[cfg(unix)]
pub(crate) fn entry_space(path: &Path) -> io::Result<EntrySpace> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path)?;
    Ok(EntrySpace {
        identity: (metadata.dev(), metadata.ino()),
        names: metadata.nlink(),
        allocated: metadata.blocks().saturating_mul(512),
        is_directory: metadata.file_type().is_dir(),
    })
}

/// The space the entry at `path` takes, without following a link. The entry is opened for its
/// attributes only, which works on a directory and on a file another program holds open.
#[cfg(windows)]
pub(crate) fn entry_space(path: &Path) -> io::Result<EntrySpace> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut found = windows_information(&file)?;
    found.is_directory = fs::symlink_metadata(path)?.file_type().is_dir();
    Ok(found)
}

#[cfg(windows)]
fn windows_information(file: &File) -> io::Result<EntrySpace> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileStandardInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_STANDARD_INFO,
    };
    let handle = file.as_raw_handle() as _;
    // SAFETY: both structures are plain data the calls fill in, and the handle is open.
    unsafe {
        let mut about: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(handle, &mut about) == 0 {
            return Err(io::Error::last_os_error());
        }
        // `AllocationSize` is what the file takes on the volume: less than its length for a
        // sparse or compressed file.
        let mut standard: FILE_STANDARD_INFO = std::mem::zeroed();
        if GetFileInformationByHandleEx(
            handle,
            FileStandardInfo,
            std::ptr::addr_of_mut!(standard).cast(),
            std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(EntrySpace {
            identity: (
                u64::from(about.dwVolumeSerialNumber),
                (u64::from(about.nFileIndexHigh) << 32) | u64::from(about.nFileIndexLow),
            ),
            names: u64::from(about.nNumberOfLinks),
            allocated: u64::try_from(standard.AllocationSize).unwrap_or(0),
            is_directory: standard.Directory != 0,
        })
    }
}

/// Bytes available to an unprivileged user on the volume holding `path`.
#[cfg(unix)]
pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid NUL-terminated string and `stat` a valid out-pointer.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// Bytes available to this user (a quota counts) on the volume holding `path`.
#[cfg(windows)]
pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // The call takes a directory.
    let folder = if fs::metadata(path)?.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let wide: Vec<u16> = folder
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    // SAFETY: `wide` is NUL-terminated and `available` a valid out-pointer; the other two
    // results are not asked for.
    let done = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

/// 100-nanosecond steps from 1601-01-01, as Windows counts time, for a Unix time in milliseconds.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_file_time(unix_time_ms: i64) -> Option<u64> {
    const UNIX_EPOCH_MS: i64 = 11_644_473_600_000;
    let milliseconds = u64::try_from(unix_time_ms.checked_add(UNIX_EPOCH_MS)?).ok()?;
    milliseconds.checked_mul(10_000)
}

/// The date at `unix_time_ms` in the time zone Windows is set to, by the daylight-saving rules
/// of that date's year.
#[cfg(windows)]
pub(crate) fn windows_local_date(unix_time_ms: i64) -> Result<(i32, i32, i32), String> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx,
    };
    let ticks = windows_file_time(unix_time_ms)
        .ok_or_else(|| "timestamp is outside the host local-time range".to_string())?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: plain structures the calls read and fill; a null zone means the current one.
    let local = unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&file_time, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        {
            return Err(format!(
                "host could not convert the timestamp to local time: {}",
                io::Error::last_os_error()
            ));
        }
        local
    };
    Ok((
        i32::from(local.wYear),
        i32::from(local.wMonth),
        i32::from(local.wDay),
    ))
}

/// `TcpStream::connect_timeout`, except on Windows, where two things differ from other systems.
///
/// A refused connection is tried again there, which takes about two seconds; an address of this
/// machine answers at once, so for those the retries are turned off and a refusal is reported as
/// a refusal, not as a timeout. And an IPv6 socket does not reach an IPv4 address written as
/// `::ffff:127.0.0.1`, so such an address is used in its IPv4 form.
#[cfg(not(windows))]
pub(crate) fn connect(address: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    TcpStream::connect_timeout(&address, timeout)
}

#[cfg(windows)]
pub(crate) fn connect(address: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    let address = SocketAddr::new(address.ip().to_canonical(), address.port());
    if address.ip().is_loopback() {
        connect_loopback(address, timeout)
    } else {
        TcpStream::connect_timeout(&address, timeout)
    }
}

/// What `TcpStream::connect_timeout` does (connect without blocking, then wait), with one option
/// set on the socket before it connects.
#[cfg(windows)]
fn connect_loopback(address: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    use std::os::windows::io::{AsRawSocket, FromRawSocket};
    use windows_sys::Win32::Networking::WinSock::{
        connect, getsockopt, select, WSAGetLastError, WSAIoctl, WSASocketW, WSAStartup, AF_INET,
        AF_INET6, FD_SET, INVALID_SOCKET, IPPROTO_TCP, SIO_TCP_INITIAL_RTO, SOCKADDR, SOCKADDR_IN,
        SOCKADDR_IN6, SOCKET, SOCK_STREAM, SOL_SOCKET, SO_ERROR, TCP_INITIAL_RTO_PARAMETERS,
        TIMEVAL, WSADATA, WSAEWOULDBLOCK, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED,
    };
    /// `TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS`: Windows 10 version 2004 and later.
    const NO_RETRIES: u8 = 0xFE;

    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        // SAFETY: `data` is a WSADATA the call fills in. A failure shows in the next call.
        unsafe {
            let mut data: WSADATA = std::mem::zeroed();
            WSAStartup(0x0202, &mut data);
        }
    });
    // SAFETY: no call here takes a pointer except the socket call's null protocol description.
    let last_error = || io::Error::from_raw_os_error(unsafe { WSAGetLastError() });
    let family = if address.is_ipv4() { AF_INET } else { AF_INET6 };
    // SAFETY: as above.
    let socket = unsafe {
        WSASocketW(
            i32::from(family),
            SOCK_STREAM,
            IPPROTO_TCP,
            std::ptr::null(),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if socket == INVALID_SOCKET {
        return Err(last_error());
    }
    // SAFETY: the socket was just made and nothing else owns it; the stream closes it.
    let stream = unsafe { TcpStream::from_raw_socket(socket as _) };
    let handle = stream.as_raw_socket() as SOCKET;
    let retries = TCP_INITIAL_RTO_PARAMETERS {
        Rtt: u16::from(NO_RETRIES),
        MaxSynRetransmissions: NO_RETRIES,
    };
    let mut returned = 0u32;
    // SAFETY: the input is a TCP_INITIAL_RTO_PARAMETERS of the size given and there is no output.
    // An older Windows refuses the option, and connecting then works as it does there.
    unsafe {
        WSAIoctl(
            handle,
            SIO_TCP_INITIAL_RTO,
            std::ptr::from_ref(&retries).cast(),
            std::mem::size_of_val(&retries) as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            None,
        );
    }
    stream.set_nonblocking(true)?;
    let connected = match address {
        SocketAddr::V4(address) => {
            // SAFETY: a SOCKADDR_IN is valid when all zero.
            let mut raw: SOCKADDR_IN = unsafe { std::mem::zeroed() };
            raw.sin_family = AF_INET;
            raw.sin_port = address.port().to_be();
            raw.sin_addr.S_un.S_addr = u32::from_ne_bytes(address.ip().octets());
            // SAFETY: `raw` is an address of the size given and lives through the call.
            unsafe {
                connect(
                    handle,
                    std::ptr::from_ref(&raw).cast::<SOCKADDR>(),
                    std::mem::size_of_val(&raw) as i32,
                )
            }
        }
        SocketAddr::V6(address) => {
            // SAFETY: a SOCKADDR_IN6 is valid when all zero.
            let mut raw: SOCKADDR_IN6 = unsafe { std::mem::zeroed() };
            raw.sin6_family = AF_INET6;
            raw.sin6_port = address.port().to_be();
            raw.sin6_addr.u.Byte = address.ip().octets();
            // SAFETY: as for IPv4.
            unsafe {
                connect(
                    handle,
                    std::ptr::from_ref(&raw).cast::<SOCKADDR>(),
                    std::mem::size_of_val(&raw) as i32,
                )
            }
        }
    };
    if connected != 0 {
        let error = last_error();
        if error.raw_os_error() != Some(WSAEWOULDBLOCK) {
            return Err(error);
        }
        let mut only = FD_SET {
            fd_count: 1,
            fd_array: [0; 64],
        };
        only.fd_array[0] = handle;
        let (mut writable, mut failed) = (only, only);
        let wait = TIMEVAL {
            tv_sec: i32::try_from(timeout.as_secs()).unwrap_or(i32::MAX),
            // At least a microsecond: zero would only look, not wait.
            tv_usec: (timeout.subsec_micros() as i32).max(1),
        };
        // SAFETY: the sets hold one open socket each and live through the call.
        match unsafe { select(1, std::ptr::null_mut(), &mut writable, &mut failed, &wait) } {
            0 => return Err(io::ErrorKind::TimedOut.into()),
            count if count < 0 => return Err(last_error()),
            _ => {}
        }
        let mut code = 0i32;
        let mut size = std::mem::size_of_val(&code) as i32;
        // SAFETY: SO_ERROR is an i32, and `size` says how much room there is.
        let asked = unsafe {
            getsockopt(
                handle,
                SOL_SOCKET,
                SO_ERROR,
                std::ptr::from_mut(&mut code).cast(),
                &mut size,
            )
        };
        if asked != 0 {
            return Err(last_error());
        }
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        if failed.fd_count > 0 {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
    }
    stream.set_nonblocking(false)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_names_use_forward_slashes() {
        let path: PathBuf = ["sub", "deeper", "c.bin"].iter().collect();
        assert_eq!(archive_name(&path).as_deref(), Some("sub/deeper/c.bin"));
        assert_eq!(archive_name(Path::new("a.txt")).as_deref(), Some("a.txt"));
        assert_eq!(archive_name(Path::new("")).as_deref(), Some(""));
    }

    #[test]
    fn a_colon_in_an_entry_name_is_found_in_any_component() {
        let parts = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            stream_name(&parts(&["sub", "a.txt:hidden"])).map(String::as_str),
            Some("a.txt:hidden")
        );
        assert_eq!(stream_name(&parts(&["sub", "a.txt"])), None);
        assert_eq!(
            unusable_entry_name(&parts(&["C:evil.txt"])).is_some(),
            cfg!(windows)
        );
    }

    #[test]
    fn unix_times_become_windows_file_times() {
        assert_eq!(windows_file_time(0), Some(116_444_736_000_000_000));
        assert_eq!(windows_file_time(-11_644_473_600_000), Some(0));
        assert_eq!(windows_file_time(-11_644_473_600_001), None);
        assert_eq!(windows_file_time(i64::MAX), None);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_file_and_its_other_name_are_one_and_another_file_is_not() {
        let dir = std::env::temp_dir().join(format!("guion-platform-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a"), vec![1u8; 100_000]).unwrap();
        fs::write(dir.join("b"), "b").unwrap();
        fs::hard_link(dir.join("a"), dir.join("c")).unwrap();
        let space = |name: &str| entry_space(&dir.join(name)).unwrap();
        assert_eq!(space("a").identity, space("c").identity);
        assert_ne!(space("a").identity, space("b").identity);
        assert_eq!(space("a").names, 2);
        assert!(space("a").allocated >= 100_000);
        assert!(entry_space(&dir).unwrap().is_directory);
        let open = File::open(dir.join("a")).unwrap();
        let metadata = fs::symlink_metadata(dir.join("a")).unwrap();
        assert!(file_identity(&open).is_some());
        assert_eq!(
            file_identity(&open),
            entry_identity(&dir.join("a"), &metadata)
        );
        assert!(free_space(&dir).unwrap() > 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
