use std::{collections::BTreeMap, env, fs, path::Path};

type Catalog = BTreeMap<String, String>;

fn json(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn messages(path: &Path) -> Catalog {
    serde_json::from_str(&json(path)).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn catalogs(directory: &str) -> BTreeMap<String, Catalog> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        // Cargo may omit empty directories from the packaged crate.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(error) => panic!("{directory}: {error}"),
    };
    entries
        .map(Result::unwrap)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| {
            (
                path.file_stem().unwrap().to_str().unwrap().to_owned(),
                messages(&path),
            )
        })
        .collect()
}

// Catalogs are embedded here, including when Cargo runs outside CI.
// Match the Cc and Bidi_Control checks in scripts/check-locales.py.
fn validate_display_text(code: &str, key: &str, text: &str) {
    for ch in text.chars() {
        let bidi = matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        assert!(
            !ch.is_control() && !bidi,
            "{code:?}:{key:?}: prohibited control U+{:04X}",
            ch as u32
        );
    }
}

fn main() {
    println!("cargo:rerun-if-changed=locales");
    let source = messages(Path::new("locales/en.json"));
    let reviewed = catalogs("locales/reviewed");
    let registry: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_str(&json(Path::new("locales/languages.json"))).unwrap();
    assert!(registry.contains_key("en"), "English must be registered");
    let mut output = String::from("static LANGUAGES: &[Language] = &[\n");
    let mut codes: Vec<_> = registry.keys().chain(reviewed.keys()).collect();
    codes.sort_by_key(|code| (code.as_str() != "en", code.to_ascii_lowercase()));
    codes.dedup();
    for code in codes {
        let metadata = registry.get(code);
        let name = metadata.and_then(|info| info.get("name")).unwrap_or(code);
        validate_display_text(code, "name", name);
        let rtl = metadata
            .and_then(|info| info.get("direction"))
            .is_some_and(|dir| dir == "rtl");
        let messages = if code == "en" {
            Some(&source)
        } else {
            reviewed.get(code)
        };
        output.push_str(&format!(
            "Language {{ code: {code:?}, name: {name:?}, rtl: {rtl}, messages: &[\n"
        ));
        for (key, value) in messages.into_iter().flatten() {
            validate_display_text(code, key, value);
            output.push_str(&format!("({key:?}, {value:?}),\n"));
        }
        output.push_str("]},\n");
    }
    output.push_str("];\n");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("languages.rs"),
        output,
    )
    .unwrap();
}
