use serde_json::Value;
use std::{collections::BTreeMap, env, fs, path::PathBuf};

fn flatten(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(object) => {
            for (k, v) in object {
                flatten(&format!("{prefix}.{k}"), v, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        _ => {}
    }
}

// Embed the same translations as the desktop client, with no runtime web assets.
fn catalog() {
    let dir = PathBuf::from("../../packages/web/src/locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rerun-if-changed=assets/native.json");
    let native: BTreeMap<String, [String; 5]> =
        serde_json::from_slice(&fs::read("assets/native.json").expect("native translations"))
            .expect("native labels require five translations");
    let mut locales = Vec::new();
    for lang in ["en", "ru", "de", "pt", "zh"] {
        let mut strings = BTreeMap::new();
        for entry in fs::read_dir(dir.join(lang)).expect("web locale directory") {
            let path = entry.expect("translation file").path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let value: Value = serde_json::from_slice(&fs::read(&path).expect("translation file"))
                .expect("locale JSON");
            flatten(
                path.file_stem().unwrap().to_str().unwrap(),
                &value,
                &mut strings,
            );
        }
        locales.push(strings);
    }
    for (key, values) in native {
        for (locale, label) in locales.iter_mut().zip(values) {
            locale.insert(format!("native.{key}"), label);
        }
    }
    // Slavic plurals include forms absent from the English catalog.
    let mut keys = locales[0].clone();
    for (key, value) in &locales[1] {
        if key.ends_with("_few") || key.ends_with("_many") {
            keys.insert(key.clone(), value.clone());
        }
    }
    let mut output = String::from("&[\n");
    for (key, fallback) in &keys {
        let labels: Vec<_> = locales
            .iter()
            .map(|locale| locale.get(key).unwrap_or(fallback))
            .collect();
        output.push_str(&format!("({key:?},{labels:?}),\n"));
    }
    output.push(']');
    let destination = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("catalog.rs");
    fs::write(destination, output).expect("write catalog");
}

fn main() {
    catalog();
    #[cfg(windows)]
    {
        let icon = "../../packages/desktop/build/icon.ico";
        println!("cargo:rerun-if-changed={icon}");
        if let Err(error) = winresource::WindowsResource::new().set_icon(icon).compile() {
            panic!("could not embed Windows application resources: {error}");
        }
    }
}
