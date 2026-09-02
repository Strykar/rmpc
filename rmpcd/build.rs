#![allow(clippy::unwrap_used)]
use std::{
    env,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

use walkdir::WalkDir;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    collect_lua_type_defs();
}

// This writes Rust source, so paths need escaping: Display would emit
// include_bytes!("D:\a\rmpc\...") and every separator becomes an escape.
#[allow(clippy::unnecessary_debug_formatting)]
fn collect_lua_type_defs() {
    let input = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src").join("lua").join("types");
    let dest_path = Path::new(&env::var_os("OUT_DIR").unwrap()).join("lua_type_defs.rs");

    let walk = WalkDir::new(&input);
    let mut output = String::new();

    output.push_str("const TYPE_DEFS: &[(&[&str], &str, &[u8])] = &[\n");

    for entry in walk {
        let entry = entry.unwrap();
        if entry.metadata().unwrap().is_dir() {
            continue;
        }

        if entry.path().extension().is_none_or(|ext| ext != "lua") {
            continue;
        }

        let _ = write!(output, "(&[");
        for c in entry.path().strip_prefix(&input).unwrap().parent().unwrap().components() {
            let _ = write!(output, "{:?}, ", c.as_os_str());
        }
        let _ = write!(output, "], ");
        let _ = write!(output, "{:?}, ", entry.file_name());
        let _ = writeln!(output, "include_bytes!({:?})),", entry.path());
    }

    let _ = writeln!(output, "];");

    fs::write(dest_path, output).unwrap();
    println!("cargo::rerun-if-changed=src/lua/types");
}
