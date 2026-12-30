//! stamp <exe> <asInvoker|requireAdministrator> <description>
//! Adds the Windows manifest and version information. The Rust GNU toolchain
//! has no resource compiler, so this uses the Windows resource API directly.

#[cfg(not(windows))]
fn main() {
    eprintln!("stamp only works on Windows");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    use windows_sys::Win32::System::LibraryLoader::*;
    let a: Vec<String> = std::env::args().collect();
    let [_, exe, level, description] = &a[..] else { panic!("use: stamp <exe> <level> <description>") };
    let name = std::path::Path::new(exe).file_name().unwrap().to_str().unwrap();
    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<assemblyIdentity type="win32" name="SkylineBiz.SBHA" version="{0}.0"/>
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="{level}" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
<supportedOS Id="{{35138b9a-5d96-4fbd-8e2d-a2440225f93a}}"/><supportedOS Id="{{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}}"/>
<supportedOS Id="{{1f676c76-80e1-4239-95bb-83d0f6d0da78}}"/><supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
</application></compatibility></assembly>"#,
        env!("CARGO_PKG_VERSION")
    );
    let version = version_info(name, description);
    let wide: Vec<u16> = exe.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = BeginUpdateResourceW(wide.as_ptr(), 1);
        assert!(h != 0, "cannot open {exe}: {}", std::io::Error::last_os_error());
        for (kind, data) in [(24usize, manifest.as_bytes()), (16, &version[..])] {
            assert!(UpdateResourceW(h, kind as *const u16, 1 as *const u16, 1033, data.as_ptr().cast(), data.len() as u32) != 0);
        }
        assert!(EndUpdateResourceW(h, 0) != 0, "cannot write {exe}: {}", std::io::Error::last_os_error());
    }
    println!("stamped {name} ({level})");
}

/// One VERSIONINFO block: length, value length, type, key, value, children.
#[cfg(windows)]
fn block(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let pad = |b: &mut Vec<u8>| b.resize(b.len().div_ceil(4) * 4, 0);
    let mut b = vec![0u8; 6];
    b.extend(key.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes));
    pad(&mut b);
    b.extend(value);
    for c in children {
        pad(&mut b);
        b.extend(c);
    }
    let len = b.len() as u16;
    let vlen = if text { value.len() / 2 } else { value.len() } as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b[2..4].copy_from_slice(&vlen.to_le_bytes());
    b[4..6].copy_from_slice(&(text as u16).to_le_bytes());
    b
}

#[cfg(windows)]
fn version_info(file: &str, description: &str) -> Vec<u8> {
    let v: Vec<u32> = env!("CARGO_PKG_VERSION").split('.').map(|n| n.parse().unwrap()).collect();
    let (hi, lo) = (v[0] << 16 | v[1], v[2] << 16);
    let fixed: Vec<u8> = [0xFEEF04BDu32, 0x10000, hi, lo, hi, lo, 0x3F, 0, 0x40004, 1, 0, 0, 0].iter().flat_map(|n| n.to_le_bytes()).collect();
    let s = |k: &str, t: &str| block(k, &t.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect::<Vec<_>>(), true, &[]);
    let strings = [
        s("CompanyName", "SkylineBiz Private Limited"),
        s("FileDescription", description),
        s("FileVersion", env!("CARGO_PKG_VERSION")),
        s("InternalName", file),
        s("LegalCopyright", "Apache-2.0, SkylineBiz Private Limited"),
        s("OriginalFilename", file),
        s("ProductName", "SkylineBiz Health Agent"),
        s("ProductVersion", env!("CARGO_PKG_VERSION")),
    ];
    let table = block("040904B0", &[], true, &strings);
    let sfi = block("StringFileInfo", &[], true, &[table]);
    let var = block("VarFileInfo", &[], true, &[block("Translation", &[0x09, 0x04, 0xB0, 0x04], false, &[])]);
    block("VS_VERSION_INFO", &fixed, false, &[sfi, var])
}
