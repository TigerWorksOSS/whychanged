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

fn main() {
    println!("cargo:rerun-if-changed=locales");
    let source = messages(Path::new("locales/en.json"));
    let draft = catalogs("locales/draft");
    let reviewed = catalogs("locales/reviewed");
    let registry: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_str(&json(Path::new("locales/languages.json"))).unwrap();
    assert!(registry.contains_key("en"), "English must be registered");
    let mut output = String::from("static LANGUAGES: &[Language] = &[\n");
    let mut codes: Vec<_> = registry
        .keys()
        .chain(reviewed.keys())
        .chain(draft.keys())
        .collect();
    codes.sort_by_key(|code| (code.as_str() != "en", code.to_ascii_lowercase()));
    codes.dedup();
    for code in codes {
        let metadata = registry.get(code);
        let name = metadata.and_then(|info| info.get("name")).unwrap_or(code);
        let rtl = metadata
            .and_then(|info| info.get("direction"))
            .is_some_and(|dir| dir == "rtl");
        let mut merged = if code == "en" {
            source.clone()
        } else {
            Catalog::new()
        };
        for layer in [&draft, &reviewed] {
            merged.extend(
                layer
                    .get(code)
                    .into_iter()
                    .flatten()
                    .filter(|(_, value)| !value.is_empty())
                    .map(|(key, value)| (key.clone(), value.clone())),
            );
        }
        let has_draft = draft.get(code).is_some_and(|catalog| {
            catalog.keys().any(|key| {
                !reviewed.get(code).is_some_and(|reviewed| {
                    reviewed.get(key).is_some_and(|value| !value.is_empty())
                })
            })
        });
        output.push_str(&format!("Language {{ code: {code:?}, name: {name:?}, rtl: {rtl}, has_draft: {has_draft}, messages: &[\n"));
        for (key, value) in merged {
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
