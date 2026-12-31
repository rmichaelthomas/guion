//! Reads what a Windows executable or DLL (a PE image) says it needs: its processor, the stack
//! its first thread reserves, and the DLLs it imports. `guion package` on Windows uses it to
//! list and check the native dependencies of a package, as `otool` and `readelf` do elsewhere.

#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    pub machine: u16,
    /// The address space the system sets aside for the main thread's stack; 0 for a DLL.
    #[cfg_attr(not(test), allow(dead_code))]
    pub stack_reserve: u64,
    /// DLL names as written in the import and delay-import tables, sorted, without repeats.
    pub imports: Vec<String>,
}

impl Image {
    pub fn architecture(&self) -> Option<&'static str> {
        match self.machine {
            0x014C => Some("x86"),
            0x8664 => Some("x86_64"),
            0xAA64 => Some("aarch64"),
            _ => None,
        }
    }
}

struct Section {
    address: u32,
    size: u32,
    offset: u32,
}

/// Whether the file is a PE image: `MZ`, and a `PE\0\0` signature where the header points.
pub fn is_image(bytes: &[u8]) -> bool {
    header_offset(bytes).is_some()
}

fn header_offset(bytes: &[u8]) -> Option<usize> {
    if bytes.get(..2)? != b"MZ" {
        return None;
    }
    let offset = usize::try_from(u32_at(bytes, 0x3C)?).ok()?;
    (bytes.get(offset..offset.checked_add(4)?)? == b"PE\0\0").then_some(offset)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// `None` when the bytes are not a PE image or a table in it points outside the file.
pub fn parse(bytes: &[u8]) -> Option<Image> {
    let header = header_offset(bytes)?;
    let machine = u16_at(bytes, header + 4)?;
    let section_count = usize::from(u16_at(bytes, header + 6)?);
    let optional_size = usize::from(u16_at(bytes, header + 20)?);
    let is_dll = u16_at(bytes, header + 22)? & 0x2000 != 0;
    let optional = header + 24;
    let wide = match u16_at(bytes, optional)? {
        0x10B => false,
        0x20B => true,
        _ => return None,
    };
    let (image_base, stack_reserve, directories) = if wide {
        (
            u64_at(bytes, optional + 24)?,
            u64_at(bytes, optional + 72)?,
            optional + 112,
        )
    } else {
        (
            u64::from(u32_at(bytes, optional + 28)?),
            u64::from(u32_at(bytes, optional + 72)?),
            optional + 96,
        )
    };
    let directory_count = u32_at(bytes, directories - 4)?;
    let sections = (0..section_count)
        .map(|index| {
            let at = optional + optional_size + index * 40;
            let virtual_size = u32_at(bytes, at + 8)?;
            let raw_size = u32_at(bytes, at + 16)?;
            Some(Section {
                address: u32_at(bytes, at + 12)?,
                size: if virtual_size == 0 {
                    raw_size
                } else {
                    virtual_size.min(raw_size)
                },
                offset: u32_at(bytes, at + 20)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let directory = |index: u32| -> Option<u32> {
        if index >= directory_count {
            return Some(0);
        }
        u32_at(bytes, directories + index as usize * 8)
    };
    let mut imports = std::collections::BTreeSet::new();
    // Import table: 20-byte entries, the name's address at 12, ended by an entry of zeros.
    let table = directory(1)?;
    if table != 0 {
        let mut at = file_offset(&sections, table)?;
        loop {
            let name = u32_at(bytes, at + 12)?;
            if name == 0 {
                break;
            }
            imports.insert(text_at(bytes, file_offset(&sections, name)?)?);
            at += 20;
        }
    }
    // Delay-import table: 32-byte entries, the name's address at 4. Bit 0 of the attributes says
    // the addresses are relative to the image; old linkers wrote absolute ones.
    let table = directory(13)?;
    if table != 0 {
        let mut at = file_offset(&sections, table)?;
        loop {
            let name = u32_at(bytes, at + 4)?;
            if name == 0 {
                break;
            }
            let name = if u32_at(bytes, at)? & 1 == 1 {
                name
            } else {
                u32::try_from(u64::from(name).checked_sub(image_base)?).ok()?
            };
            imports.insert(text_at(bytes, file_offset(&sections, name)?)?);
            at += 32;
        }
    }
    Some(Image {
        machine,
        stack_reserve: if is_dll { 0 } else { stack_reserve },
        imports: imports.into_iter().collect(),
    })
}

fn file_offset(sections: &[Section], address: u32) -> Option<usize> {
    sections.iter().find_map(|section| {
        let inside = address.checked_sub(section.address)?;
        (inside < section.size)
            .then(|| section.offset.checked_add(inside))
            .flatten()
            .and_then(|offset| usize::try_from(offset).ok())
    })
}

fn text_at(bytes: &[u8], at: usize) -> Option<String> {
    let rest = bytes.get(at..)?;
    let end = rest.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&rest[..end]).ok().map(str::to_owned)
}

/// A small image for tests: one section, with the given imports and delay imports.
#[cfg(test)]
pub fn test_image(machine: u16, imports: &[&str], delayed: &[&str]) -> Vec<u8> {
    const SECTION_ADDRESS: u32 = 0x1000;
    const SECTION_OFFSET: u32 = 0x200;
    let mut section = Vec::new();
    let mut names = Vec::new();
    for name in imports.iter().chain(delayed) {
        names.push(SECTION_ADDRESS + section.len() as u32);
        section.extend_from_slice(name.as_bytes());
        section.push(0);
    }
    let import_table = SECTION_ADDRESS + section.len() as u32;
    for name in &names[..imports.len()] {
        section.extend_from_slice(&[0; 12]);
        section.extend_from_slice(&name.to_le_bytes());
        section.extend_from_slice(&[0; 4]);
    }
    section.extend_from_slice(&[0; 20]);
    let delay_table = SECTION_ADDRESS + section.len() as u32;
    for name in &names[imports.len()..] {
        section.extend_from_slice(&1u32.to_le_bytes());
        section.extend_from_slice(&name.to_le_bytes());
        section.extend_from_slice(&[0; 24]);
    }
    section.extend_from_slice(&[0; 32]);

    let mut bytes = vec![0u8; SECTION_OFFSET as usize];
    let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
    put(0, b"MZ");
    put(0x3C, &0x40u32.to_le_bytes());
    put(0x40, b"PE\0\0");
    put(0x44, &machine.to_le_bytes());
    put(0x46, &1u16.to_le_bytes());
    put(0x54, &240u16.to_le_bytes());
    let optional = 0x58;
    put(optional, &0x20Bu16.to_le_bytes());
    put(optional + 72, &(64u64 << 20).to_le_bytes());
    put(optional + 108, &16u32.to_le_bytes());
    put(optional + 112 + 8, &import_table.to_le_bytes());
    if !delayed.is_empty() {
        put(optional + 112 + 13 * 8, &delay_table.to_le_bytes());
    }
    let header = optional + 240;
    put(header + 8, &(section.len() as u32).to_le_bytes());
    put(header + 12, &SECTION_ADDRESS.to_le_bytes());
    put(header + 16, &(section.len() as u32).to_le_bytes());
    put(header + 20, &SECTION_OFFSET.to_le_bytes());
    bytes.extend_from_slice(&section);
    bytes
}

#[cfg(test)]
mod tests {
    use super::{is_image, parse, test_image};

    #[test]
    fn reads_the_processor_the_stack_and_every_imported_dll() {
        let bytes = test_image(0x8664, &["KERNEL32.dll", "helper.dll"], &["late.dll"]);
        let image = parse(&bytes).unwrap();
        assert_eq!(image.architecture(), Some("x86_64"));
        assert_eq!(image.stack_reserve, 64 << 20);
        assert_eq!(image.imports, ["KERNEL32.dll", "helper.dll", "late.dll"]);
    }

    #[test]
    fn a_cut_image_is_refused_and_other_files_are_not_images() {
        let bytes = test_image(0xAA64, &["KERNEL32.dll"], &[]);
        assert!(parse(&bytes).is_some());
        // The last 36 bytes are padding after the table's closing entry.
        for length in 0..bytes.len() - 36 {
            assert_eq!(parse(&bytes[..length]), None, "{length}");
        }
        assert!(!is_image(b"MZ, a text file that begins with two letters"));
        assert!(!is_image(b"\x7fELF"));
        assert!(!is_image(b""));
    }

    /// The compiler and the interpreter are deeply recursive, and the 1 MiB that Windows gives
    /// a main thread by default was not enough for `guion doc --all`. `build.rs` asks for more.
    #[cfg(windows)]
    #[test]
    fn the_test_binary_reserves_a_large_main_stack() {
        // `cargo test` sets the path of the real binary only for integration tests; this one is
        // linked with the same argument (`rustc-link-arg`), so its own header shows it works.
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(parse(&bytes).unwrap().stack_reserve, 64 << 20);
    }
}
