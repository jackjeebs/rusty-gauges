fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=icon.ico");

        let icon_ico_path = format!("{}/icon.ico", env!("CARGO_MANIFEST_DIR"));
        let ico = std::fs::read(&icon_ico_path).unwrap_or_else(|e| {
            panic!("failed to read icon.ico at {icon_ico_path}: {e}")
        });

        if ico.len() < 6 {
            panic!(
                "malformed icon.ico at {icon_ico_path}: too short ({} bytes, need at least 6 for header)",
                ico.len()
            );
        }
        let reserved = u16::from_le_bytes([ico[0], ico[1]]);
        if reserved != 0 {
            panic!(
                "malformed icon.ico at {icon_ico_path}: reserved field is {reserved}, expected 0"
            );
        }
        let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
        if icon_type != 1 {
            panic!(
                "malformed icon.ico at {icon_ico_path}: type is {icon_type}, expected 1"
            );
        }
        let count = u16::from_le_bytes([ico[4], ico[5]]);
        if count < 1 {
            panic!(
                "malformed icon.ico at {icon_ico_path}: entry count is {count}, expected at least 1"
            );
        }
        if ico.len() < 6 + 16 * count as usize {
            panic!(
                "malformed icon.ico at {icon_ico_path}: too short ({} bytes, need at least {} for header + {} entries)",
                ico.len(),
                6 + 16 * count as usize,
                count
            );
        }
        for i in 0..count as usize {
            let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
            let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
            let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
            if size == 0 {
                panic!(
                    "malformed icon.ico at {icon_ico_path}: entry {i} has zero size"
                );
            }
            match offset.checked_add(size) {
                Some(end) if end > ico.len() => panic!(
                    "malformed icon.ico at {icon_ico_path}: entry {i} offset {offset} + size {size} exceeds file length {}",
                    ico.len()
                ),
                Some(_) => {}
                None => panic!(
                    "malformed icon.ico at {icon_ico_path}: entry {i} offset {offset} + size {size} overflows"
                ),
            }
        }

        let mut res = winresource::WindowsResource::new();
        res.set_icon(&icon_ico_path);
        res.set("FileDescription", "Rusty Gauges");
        res.set("ProductName", "Rusty Gauges");
        res.set("InternalName", "RustyGauges");
        res.compile().expect("failed to embed executable icon");
    }
}
