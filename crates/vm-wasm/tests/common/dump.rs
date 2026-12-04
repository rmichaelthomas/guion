//! With `GUION_VM_SIZE_DUMP` set to a directory, a test keeps the artifact and the request it sent
//! to the browser VM there, so `scripts/verify-vm-size.sh` can replay them against other builds of
//! the module. Nothing is written when the variable is unset.

#![allow(dead_code)]

pub fn dump_case(name: &str, artifact: &[u8], request: &str) {
    let Some(dir) = std::env::var_os("GUION_VM_SIZE_DUMP") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("dump directory");
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // The same name can come from different artifacts or requests; a hash keeps each case apart.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in artifact.iter().chain(request.as_bytes()) {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let name = format!("{name}-{:08x}", hash >> 32);
    std::fs::write(dir.join(format!("{name}.gub")), artifact).expect("dump artifact");
    std::fs::write(dir.join(format!("{name}.request.json")), request).expect("dump request");
}
