// Traduções da interface. Os arquivos são TOML simples (chave = "texto"), fáceis de abrir num editor.
// Embutidos no programa e copiados para ~/.local/share/gaveta/languages/ se ainda não existirem.
// Ordem de cada frase: arquivo do usuário → texto embutido do idioma → inglês do usuário → inglês embutido.
// Idioma vazio nas preferências = idioma do sistema. Sem tradução, cai no inglês.
use gtk::{gio, glib, prelude::*};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::RwLock};

const EMBEDDED: &[(&str, &str)] = &[
    ("en", include_str!("../languages/en.toml")),
    ("pt-BR", include_str!("../languages/pt-BR.toml")),
    ("pt-PT", include_str!("../languages/pt-PT.toml")),
    ("es", include_str!("../languages/es.toml")),
    ("fr", include_str!("../languages/fr.toml")),
    ("de", include_str!("../languages/de.toml")),
    ("it", include_str!("../languages/it.toml")),
    ("nl", include_str!("../languages/nl.toml")),
    ("pl", include_str!("../languages/pl.toml")),
    ("ru", include_str!("../languages/ru.toml")),
    ("uk", include_str!("../languages/uk.toml")),
    ("tr", include_str!("../languages/tr.toml")),
    ("zh-CN", include_str!("../languages/zh-CN.toml")),
    ("ja", include_str!("../languages/ja.toml")),
    ("ko", include_str!("../languages/ko.toml")),
];

const README: &str = include_str!("../languages/README.txt");

struct Bundle {
    code: String,
    lang: String,
    layers: Vec<HashMap<String, String>>,
}

static BUNDLE: RwLock<Bundle> = RwLock::new(Bundle { code: String::new(), lang: String::new(), layers: Vec::new() });

pub fn languages_dir() -> PathBuf { glib::user_data_dir().join("gaveta").join("languages") }

// Grava as traduções que vieram com o programa só quando o arquivo ainda não existe (não pisa em edição).
pub fn ensure_files() {
    let dir = languages_dir();
    let _ = std::fs::create_dir_all(&dir);
    for (code, text) in EMBEDDED {
        let p = dir.join(format!("{code}.toml"));
        if !p.exists() { let _ = std::fs::write(p, text); }
    }
    let readme = dir.join("README.txt");
    if !readme.exists() { let _ = std::fs::write(readme, README); }
}

fn parse(text: &str) -> HashMap<String, String> {
    let Ok(v) = toml::from_str::<toml::Value>(text) else { return HashMap::new() };
    let Some(t) = v.as_table() else { return HashMap::new() };
    t.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect()
}

fn read_file(path: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(path).ok().map(|t| parse(&t)).unwrap_or_default()
}

fn embedded(code: &str) -> HashMap<String, String> {
    EMBEDDED.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(_, t)| parse(t)).unwrap_or_default()
}

fn user_file(code: &str) -> HashMap<String, String> {
    read_file(&languages_dir().join(format!("{code}.toml")))
}

// Códigos disponíveis: os embutidos e qualquer xx.toml que o usuário tenha colocado na pasta.
pub fn catalogs() -> Vec<String> {
    let mut v: Vec<String> = EMBEDDED.iter().map(|(c, _)| (*c).to_string()).collect();
    if let Ok(rd) = std::fs::read_dir(languages_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().map_or(false, |x| x == "toml") {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    if !stem.is_empty() && !v.iter().any(|x| x.eq_ignore_ascii_case(stem)) { v.push(stem.to_string()); }
                }
            }
        }
    }
    v
}

fn normalize_tag(raw: &str) -> String {
    let raw = raw.trim().split(['.', '@']).next().unwrap_or("").replace('_', "-");
    if raw.is_empty() || raw.eq_ignore_ascii_case("c") || raw.eq_ignore_ascii_case("posix") { return String::new(); }
    let mut it = raw.split('-');
    let lang = it.next().unwrap_or("").to_ascii_lowercase();
    if lang.len() < 2 || !lang.chars().all(|c| c.is_ascii_alphabetic()) { return String::new(); }
    let mut out = lang.clone();
    if let Some(rest) = it.next() {
        if rest.len() == 2 && rest.chars().all(|c| c.is_ascii_alphabetic()) {
            out.push('-');
            out.push_str(&rest.to_ascii_uppercase());
        }
    }
    out
}

fn system_tags() -> Vec<String> {
    let mut raws: Vec<String> = vec![];
    if let Ok(v) = std::env::var("LANGUAGE") { raws.extend(v.split(':').map(|s| s.to_string())); }
    for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k) { raws.push(v); }
    }
    for l in glib::language_names() { raws.push(l.to_string()); }
    let mut out = vec![];
    for r in raws {
        let n = normalize_tag(&r);
        if !n.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&n)) { out.push(n); }
    }
    out
}

fn match_tag(tag: &str, have: &[String]) -> Option<String> {
    let tag = normalize_tag(tag);
    if tag.is_empty() { return None; }
    if let Some(h) = have.iter().find(|h| h.eq_ignore_ascii_case(&tag)) { return Some(h.clone()); }
    let prefix = tag.split('-').next().unwrap_or("");
    if let Some(h) = have.iter().find(|h| h.eq_ignore_ascii_case(prefix)) { return Some(h.clone()); }
    let mut alts: Vec<&String> = have.iter().filter(|h| h.split('-').next().map_or(false, |p| p.eq_ignore_ascii_case(prefix))).collect();
    if alts.is_empty() { return None; }
    alts.sort();
    if prefix.eq_ignore_ascii_case("pt") {
        if let Some(h) = alts.iter().find(|h| h.eq_ignore_ascii_case("pt-BR")) { return Some((*h).clone()); }
    }
    if prefix.eq_ignore_ascii_case("zh") {
        if let Some(h) = alts.iter().find(|h| h.eq_ignore_ascii_case("zh-CN")) { return Some((*h).clone()); }
    }
    Some(alts[0].clone())
}

pub fn resolve_system() -> String {
    let have = catalogs();
    for t in system_tags() {
        if let Some(c) = match_tag(&t, &have) { return c; }
    }
    "en".into()
}

#[allow(dead_code)]
pub fn endonym(code: &str) -> String {
    user_file(code).get("language_name").cloned().filter(|s| !s.is_empty())
        .or_else(|| embedded(code).get("language_name").cloned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| code.to_string())
}

pub fn init(preference: &str) {
    ensure_files();
    let have = catalogs();
    let code = if preference.trim().is_empty() {
        resolve_system()
    } else {
        match_tag(preference, &have).unwrap_or_else(|| "en".into())
    };
    let lang = code.split('-').next().unwrap_or("en").to_ascii_lowercase();
    let mut layers = vec![user_file(&code), embedded(&code)];
    if !code.eq_ignore_ascii_case("en") {
        layers.push(user_file("en"));
        layers.push(embedded("en"));
    }
    if let Ok(mut b) = BUNDLE.write() { *b = Bundle { code: code.clone(), lang, layers }; }
}

// Código do idioma em uso (ex.: "pt-BR"); vazio antes de `init`.
pub fn active_code() -> String { BUNDLE.read().map(|b| b.code.clone()).unwrap_or_default() }

fn lookup(key: &str) -> Option<String> {
    let b = BUNDLE.read().ok()?;
    for layer in &b.layers {
        if let Some(s) = layer.get(key) { if !s.is_empty() { return Some(s.clone()); } }
    }
    None
}

pub fn tr(key: &str) -> String { lookup(key).unwrap_or_else(|| key.to_string()) }

pub fn trf(key: &str, vars: &[(&str, &str)]) -> String {
    let mut s = tr(key);
    for (k, v) in vars { s = s.replace(&format!("{{{k}}}"), v); }
    s
}

fn plural_form(lang: &str, n: u64) -> &'static str {
    match lang {
        "ja" | "ko" | "zh" | "th" | "vi" => "many",
        "fr" => if n == 0 || n == 1 { "one" } else { "many" },
        "ru" | "uk" => {
            let n100 = n % 100;
            let n10 = n % 10;
            if n10 == 1 && n100 != 11 { "one" }
            else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) { "few" }
            else { "many" }
        }
        "pl" => {
            let n100 = n % 100;
            let n10 = n % 10;
            if n == 1 { "one" }
            else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) { "few" }
            else { "many" }
        }
        _ => if n == 1 { "one" } else { "many" },
    }
}

// Plural: em cada camada (idioma do usuário, embutido, inglês) tenta a forma certa e só depois .many.
// Assim um russo sem .few usa o .many russo, e não o inglês.
pub fn trn(key: &str, n: u64) -> String {
    let b = match BUNDLE.read() { Ok(b) => b, Err(_) => return key.to_string() };
    let form = plural_form(&b.lang, n);
    let forms: Vec<String> = match form {
        "few" => vec![format!("{key}.few"), format!("{key}.many")],
        "one" => vec![format!("{key}.one"), format!("{key}.many")],
        _ => vec![format!("{key}.many"), format!("{key}.one")],
    };
    for layer in &b.layers {
        for f in &forms {
            if let Some(s) = layer.get(f) { if !s.is_empty() { return s.replace("{n}", &n.to_string()); } }
        }
    }
    key.to_string()
}

pub fn format_date(d: Option<glib::DateTime>) -> String {
    d.and_then(|d| d.format(&tr("date_format")).ok()).map(|s| s.to_string()).unwrap_or_else(|| "—".into())
}

// Sentinelas gravadas no modelo (não traduzir na origem): só a exibição muda.
pub fn origin(o: &str) -> String {
    match o {
        "Gaveta" => tr("origin_gaveta"),
        "Ação do Nemo" => tr("origin_nemo"),
        "Ação do Gaveta" => tr("origin_gaveta_action"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Sem a chave no inglês, o fallback devolve a própria chave na tela
    // (foi o que aconteceu com "merge_replace_inside", só no pt-BR).
    // Extras só são aceitos como forma plural ".few" de uma chave existente.
    #[test]
    fn catalogs_have_every_english_key() {
        let en = embedded("en");
        for (code, _) in EMBEDDED {
            let cat = embedded(code);
            for key in en.keys() {
                assert!(cat.contains_key(key), "{code} sem a chave {key}");
            }
            for key in cat.keys() {
                if !en.contains_key(key) {
                    let base = key.strip_suffix(".few").unwrap_or(key);
                    assert!(
                        key.ends_with(".few") && en.contains_key(&format!("{base}.many")),
                        "{code} com chave extra inesperada {key}"
                    );
                }
            }
        }
    }
}

pub fn relaunch(win: &gtk::Window) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::process::Command::new(exe).args(args).spawn().is_err() { return false; }
    if let Some(app) = win.application() {
        app.quit();
    } else if let Some(app) = gio::Application::default() {
        app.quit();
    } else {
        win.close();
    }
    true
}
