// Sistema de plugins do Gaveta. Plugins são PROGRAMAS EXTERNOS (nada de .so nem interpretador embutido).
// Pasta: ~/.local/share/gaveta/plugins/<id>/plugin.toml. Guia completo: docs/PLUGINS.md.
//   Camada 1 (declarativa): ações de menu (comando), regras de ícone/emblema de pasta, entradas da lateral, thumbnailers.
//   Camada 2 (processo): um programa de longa duração que fala JSON por linha em stdin/stdout.
// Tudo aqui roda na thread principal (registro em thread_local); processos e leituras ficam em threads próprias e
// só entregam mensagens por canal, então um plugin lento nunca congela a janela.
use crate::{ctxmenu::Entry, i18n, icons, settings::Settings};
use futures_util::StreamExt;
use gtk::{gdk, gio, glib, prelude::*};
use serde::Deserialize;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, VecDeque},
    io::{BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    time::{Duration, Instant},
};

pub const API_VERSION: u32 = 1;
const PERMISSIONS: &[&str] = &["network", "run_commands", "read_selection", "clipboard", "notify", "open", "sidebar"];

// ---------------------------------------------------------------- manifesto

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    pub api_version: u32,
    pub permissions: Vec<String>,
    pub menu: Vec<MenuItem>,
    pub folder_rule: Vec<FolderRule>,
    pub sidebar: Vec<SidebarItem>,
    pub thumbnailer: Vec<ThumbSpec>,
    pub process: Option<ProcessSpec>,
    pub setting: Vec<Setting>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct MenuItem {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub command: String,
    pub handler: String, // "process" = entrega a ação ao processo da camada 2
    #[serde(rename = "where")]
    pub places: Vec<String>, // context | background | menubar
    pub selection: String, // none | single | multiple | any
    pub types: Vec<String>,
    pub folder: Vec<String>,
    pub min_items: usize,
    pub max_items: usize,
    pub timeout: u64,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct FolderRule {
    #[serde(rename = "match")]
    pub kind: String, // path | glob | name
    pub pattern: String,
    pub icon: String,
    pub emblems: Vec<String>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct SidebarItem {
    pub section: String,
    pub section_title: String,
    pub label: String,
    pub path: String,
    pub icon: String,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct ThumbSpec {
    pub mime: Vec<String>,
    pub command: String,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct ProcessSpec {
    pub command: String,
    pub startup_timeout: u64,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Choice {
    Plain(String),
    Full { value: String, label: String },
}
impl Choice {
    pub fn value(&self) -> &str { match self { Choice::Plain(v) => v, Choice::Full { value, .. } => value } }
    pub fn label(&self) -> &str { match self { Choice::Plain(v) => v, Choice::Full { label, .. } => label } }
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Setting {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String, // switch | text | password | number | choice | folder | file
    pub label: String,
    pub description: String,
    pub default: Option<toml::Value>,
    pub choices: Vec<Choice>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub placeholder: String,
}

const SETTING_KINDS: &[&str] = &["switch", "text", "password", "number", "choice", "folder", "file"];

// ---------------------------------------------------------------- plugin carregado

#[derive(Clone)]
pub struct Plugin {
    pub id: String,
    pub dir: PathBuf,
    pub folder_name: String,
    pub man: Manifest,
    pub problems: Vec<String>, // erros que tornam o plugin inutilizável
    pub warnings: Vec<String>, // avisos: o item problemático foi ignorado
    langs: Rc<Vec<HashMap<String, String>>>,
}

pub fn plugins_dir() -> PathBuf { glib::user_data_dir().join("gaveta").join("plugins") }
fn values_dir() -> PathBuf { glib::user_config_dir().join("gaveta").join("plugins") }
fn data_dir_of(id: &str) -> PathBuf { glib::user_data_dir().join("gaveta").join("plugin-data").join(id) }

fn expand_home(s: &str) -> PathBuf {
    if s == "~" { return glib::home_dir(); }
    match s.strip_prefix("~/") { Some(r) => glib::home_dir().join(r), None => PathBuf::from(s) }
}

fn folder_author(folder: &str) -> Option<String> {
    folder.rsplit_once('@').map(|(_, a)| a.trim().to_string()).filter(|a| !a.is_empty())
}

fn load_langs(dir: &Path) -> Vec<HashMap<String, String>> {
    let code = i18n::active_code();
    let mut names: Vec<String> = vec![];
    if !code.is_empty() { names.push(code.clone()); }
    if let Some((a, _)) = code.split_once('-') { names.push(a.to_string()); }
    names.push("en".into());
    let mut out = vec![];
    for n in names {
        let Ok(t) = std::fs::read_to_string(dir.join("languages").join(format!("{n}.toml"))) else { continue };
        let Ok(tab) = t.parse::<toml::Table>() else { continue };
        out.push(tab.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect());
    }
    out
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) && !id.starts_with('.')
}

fn valid_key(k: &str) -> bool { !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') }

impl Plugin {
    fn load(dir: &Path) -> Plugin {
        let folder_name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut p = Plugin {
            id: folder_name.split('@').next().unwrap_or(&folder_name).to_string(),
            dir: dir.to_path_buf(), folder_name: folder_name.clone(), man: Manifest::default(),
            problems: vec![], warnings: vec![], langs: Rc::new(load_langs(dir)),
        };
        let parsed = std::fs::read_to_string(dir.join("plugin.toml")).map_err(|e| format!("plugin.toml: {e}"))
            .and_then(|t| toml::from_str::<Manifest>(&t).map_err(|e| format!("plugin.toml: {e}")));
        match parsed {
            Ok(m) => p.man = m,
            Err(e) => { p.problems.push(e); return p; }
        }
        if !p.man.id.trim().is_empty() { p.id = p.man.id.trim().to_string(); }
        if !valid_id(&p.id) { p.problems.push(format!("id inválido “{}” (use letras, números, _ - .)", p.id)); }
        if p.man.api_version == 0 { p.warnings.push(format!("api_version ausente; assumindo {API_VERSION}")); }
        else if p.man.api_version > API_VERSION { p.problems.push(format!("exige api_version {} e este Gaveta fala {API_VERSION}", p.man.api_version)); }
        for perm in &p.man.permissions.clone() {
            if !PERMISSIONS.contains(&perm.as_str()) { p.warnings.push(format!("permissão desconhecida: {perm}")); }
        }
        p.sanitize();
        p
    }

    pub fn has(&self, perm: &str) -> bool { self.man.permissions.iter().any(|x| x == perm) }

    // Remove (com aviso) o que está errado no manifesto, para o resto do plugin continuar valendo.
    fn sanitize(&mut self) {
        let has_run = self.has("run_commands");
        let has_proc = self.man.process.as_ref().map_or(false, |p| !p.command.trim().is_empty());
        let mut w: Vec<String> = vec![];
        let mut seen = vec![];
        self.man.menu.retain_mut(|m| {
            if m.id.trim().is_empty() || seen.contains(&m.id) { w.push(format!("[[menu]] sem id ou com id repetido: “{}”", m.id)); return false; }
            seen.push(m.id.clone());
            if m.label.trim().is_empty() { w.push(format!("menu “{}”: falta label", m.id)); return false; }
            let by_proc = m.handler == "process";
            if !m.handler.is_empty() && !by_proc { w.push(format!("menu “{}”: handler deve ser \"process\"", m.id)); return false; }
            if by_proc == !m.command.trim().is_empty() { w.push(format!("menu “{}”: use `command` OU `handler = \"process\"`", m.id)); return false; }
            if !has_run { w.push(format!("menu “{}”: falta a permissão run_commands", m.id)); return false; }
            if by_proc && !has_proc { w.push(format!("menu “{}”: handler process sem [process]", m.id)); return false; }
            if m.places.is_empty() { m.places = vec!["context".into()]; }
            if m.places.iter().any(|p| !["context", "background", "menubar"].contains(&p.as_str())) { w.push(format!("menu “{}”: where inválido", m.id)); return false; }
            if m.selection.is_empty() { m.selection = "any".into(); }
            if !["none", "single", "multiple", "any"].contains(&m.selection.as_str()) { w.push(format!("menu “{}”: selection inválido", m.id)); return false; }
            true
        });
        self.man.folder_rule.retain(|r| {
            let ok = ["path", "glob", "name"].contains(&r.kind.as_str()) && !r.pattern.is_empty() && (!r.icon.is_empty() || !r.emblems.is_empty());
            if !ok { w.push(format!("[[folder_rule]] inválida: match={:?} pattern={:?}", r.kind, r.pattern)); }
            ok
        });
        self.man.sidebar.retain(|s| {
            let ok = !s.label.is_empty() && !s.path.is_empty();
            if !ok { w.push("[[sidebar]] precisa de label e path".into()); }
            ok
        });
        self.man.thumbnailer.retain(|t| {
            let ok = !t.mime.is_empty() && !t.command.trim().is_empty() && has_run;
            if !ok { w.push("[[thumbnailer]] precisa de mime, command e a permissão run_commands".into()); }
            ok
        });
        if self.man.process.is_some() && !(has_proc && has_run) {
            w.push("[process] precisa de command e da permissão run_commands; foi ignorado".into());
            self.man.process = None;
        }
        let mut keys = vec![];
        self.man.setting.retain(|s| {
            let ok = valid_key(&s.key) && !keys.contains(&s.key) && SETTING_KINDS.contains(&s.kind.as_str()) && (s.kind != "choice" || !s.choices.is_empty());
            if !ok { w.push(format!("[[setting]] inválida: key={:?} type={:?}", s.key, s.kind)); } else { keys.push(s.key.clone()); }
            ok
        });
        self.warnings.extend(w);
    }

    pub fn broken(&self) -> bool { !self.problems.is_empty() }

    // Texto do manifesto: "@chave" busca em languages/<idioma>.toml do plugin; senão é literal.
    pub fn tr(&self, s: &str) -> String {
        match s.strip_prefix('@') {
            Some(k) => self.langs.iter().find_map(|l| l.get(k).cloned().filter(|v| !v.is_empty())).unwrap_or_else(|| k.to_string()),
            None => s.to_string(),
        }
    }
    pub fn name(&self) -> String {
        let n = self.tr(&self.man.name);
        if n.trim().is_empty() { self.id.clone() } else { n }
    }
    pub fn description(&self) -> String {
        if let Some(e) = self.problems.first() { return format!("⚠ {}", e.lines().next().unwrap_or("")); } // o erro completo vai na dica do nome
        self.tr(&self.man.description)
    }
    // Origem: campo `author`; senão o que vem depois do @ no nome da pasta (Plugin@Autor).
    pub fn origin(&self) -> String {
        let a = self.tr(&self.man.author);
        if !a.trim().is_empty() { return a; }
        folder_author(&self.folder_name).unwrap_or_else(|| "—".into())
    }
    pub fn has_settings(&self) -> bool { !self.man.setting.is_empty() }
    pub fn resolve(&self, p: &str) -> PathBuf {
        let e = expand_home(p);
        if e.is_absolute() { e } else { self.dir.join(e) }
    }

    // ---- valores das configurações ----
    fn values_file(&self) -> PathBuf { values_dir().join(format!("{}.toml", self.id)) }

    pub fn default_of(&self, s: &Setting) -> toml::Value {
        if let Some(d) = &s.default { return d.clone(); }
        match s.kind.as_str() {
            "switch" => toml::Value::Boolean(false),
            "number" => toml::Value::Float(s.min.unwrap_or(0.0)),
            "choice" => toml::Value::String(s.choices.first().map(|c| c.value().to_string()).unwrap_or_default()),
            _ => toml::Value::String(String::new()),
        }
    }

    // Valores efetivos: padrão do manifesto sobreposto pelo arquivo do usuário (só chaves declaradas).
    pub fn values(&self) -> BTreeMap<String, toml::Value> {
        let saved: toml::Table = std::fs::read_to_string(self.values_file()).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
        let mut out = BTreeMap::new();
        for s in &self.man.setting {
            let mut v = saved.get(&s.key).cloned().unwrap_or_else(|| self.default_of(&s));
            if matches!(s.kind.as_str(), "folder" | "file") {
                if let Some(t) = v.as_str().filter(|t| t.starts_with('~')) { v = toml::Value::String(expand_home(t).to_string_lossy().into_owned()); }
            }
            out.insert(s.key.clone(), v);
        }
        out
    }

    pub fn save_values(&self, v: &BTreeMap<String, toml::Value>) -> std::io::Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::create_dir_all(values_dir())?;
        let mut tab = toml::Table::new();
        for (k, x) in v { tab.insert(k.clone(), x.clone()); }
        let f = self.values_file();
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&f)?;
        file.write_all(toml::to_string_pretty(&tab).unwrap_or_default().as_bytes())?;
        let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)); // senhas ficam em texto: só o dono lê
        Ok(())
    }

    fn values_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        for (k, v) in self.values() { m.insert(k, toml_to_json(&v)); }
        serde_json::Value::Object(m)
    }

    fn env(&self, folder: Option<&Path>, sel: Option<&[PathBuf]>) -> Vec<(String, String)> {
        let mut e = vec![
            ("GAVETA_API".to_string(), API_VERSION.to_string()),
            ("GAVETA_PLUGIN_ID".into(), self.id.clone()),
            ("GAVETA_PLUGIN_DIR".into(), self.dir.to_string_lossy().into_owned()),
            ("GAVETA_DATA_DIR".into(), data_dir_of(&self.id).to_string_lossy().into_owned()),
            ("GAVETA_CONFIG_FILE".into(), self.values_file().to_string_lossy().into_owned()),
            ("GAVETA_LANG".into(), i18n::active_code()),
        ];
        if let Some(f) = folder { e.push(("GAVETA_FOLDER".into(), f.to_string_lossy().into_owned())); }
        if let (Some(s), true) = (sel, self.has("read_selection")) {
            e.push(("GAVETA_SELECTION".into(), s.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n")));
        }
        for (k, v) in self.values() {
            let s = match v { toml::Value::String(s) => s, toml::Value::Boolean(b) => b.to_string(), toml::Value::Integer(i) => i.to_string(), toml::Value::Float(f) => f.to_string(), o => o.to_string() };
            e.push((format!("GAVETA_SETTING_{}", k.to_uppercase()), s));
        }
        e
    }
}

fn toml_to_json(v: &toml::Value) -> serde_json::Value {
    match v {
        toml::Value::Boolean(b) => (*b).into(),
        toml::Value::Integer(i) => (*i).into(),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f).map_or(serde_json::Value::Null, Into::into),
        toml::Value::String(s) => s.clone().into(),
        o => o.to_string().into(),
    }
}

pub fn discover() -> Vec<Plugin> {
    let Ok(rd) = std::fs::read_dir(plugins_dir()) else { return vec![] };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !p.file_name().map_or(true, |n| n.to_string_lossy().starts_with('.'))).collect();
    dirs.sort();
    let mut out: Vec<Plugin> = vec![];
    for d in dirs {
        let mut p = Plugin::load(&d);
        if out.iter().any(|o| o.id == p.id) { p.problems.push(format!("id “{}” repetido em outra pasta", p.id)); }
        out.push(p);
    }
    out
}

// ---------------------------------------------------------------- condições de menu

#[derive(Clone, Copy, PartialEq)]
pub enum Place { Context, Background, Menubar }

pub struct Sel { pub paths: Vec<PathBuf>, mimes: RefCell<Option<Vec<String>>> }

impl Sel {
    pub fn new(paths: Vec<PathBuf>) -> Self { Sel { paths, mimes: RefCell::new(None) } }
    pub fn from_infos(files: &[gio::FileInfo]) -> Self {
        Sel::new(files.iter().filter_map(|i| i.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path())).collect())
    }
    fn mimes(&self) -> Vec<String> {
        self.mimes.borrow_mut().get_or_insert_with(|| self.paths.iter().map(|p| crate::openwith::content_type_of(p)).collect()).clone()
    }
}

pub fn glob_regex(g: &str) -> Option<regex::Regex> {
    let mut r = String::from("^");
    let mut it = g.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '*' => if it.peek() == Some(&'*') { it.next(); r.push_str(".*") } else { r.push_str("[^/]*") },
            '?' => r.push_str("[^/]"),
            c => r.push_str(&regex::escape(&c.to_string())),
        }
    }
    r.push('$');
    regex::Regex::new(&r).ok()
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p = expand_home(pattern).to_string_lossy().into_owned();
    glob_regex(&p).map_or(false, |r| r.is_match(text))
}

fn type_token_matches(tok: &str, path: &Path, mime: &str) -> bool {
    let is_dir = path.is_dir();
    match tok {
        "any" => true,
        "dir" => is_dir,
        "file" => !is_dir,
        t if t.contains('/') => t.strip_suffix("/*").map_or(mime.eq_ignore_ascii_case(t) || gio::content_type_is_a(mime, t), |pre| mime.split('/').next().map_or(false, |a| a.eq_ignore_ascii_case(pre))),
        t => {
            let want = t.trim_start_matches('.').to_lowercase();
            !is_dir && path.extension().map_or(false, |e| e.to_string_lossy().to_lowercase() == want)
        }
    }
}

pub fn applies(m: &MenuItem, place: Place, sel: &Sel, folder: Option<&Path>) -> bool {
    let n = sel.paths.len();
    let place_name = match place { Place::Context => "context", Place::Background => "background", Place::Menubar => "menubar" };
    if !m.places.iter().any(|p| p == place_name) { return false; }
    let ok_n = match place {
        Place::Background => n == 0 && matches!(m.selection.as_str(), "none"),
        _ => match m.selection.as_str() { "none" => n == 0, "single" => n == 1, "multiple" => n > 1, _ => n >= 1 },
    };
    if !ok_n { return false; }
    if m.min_items > 0 && n < m.min_items { return false; }
    if m.max_items > 0 && n > m.max_items { return false; }
    if !m.folder.is_empty() {
        let f = folder.map(|p| p.to_string_lossy().into_owned()).or_else(|| sel.paths.first().and_then(|p| p.parent()).map(|p| p.to_string_lossy().into_owned()));
        let Some(f) = f else { return false };
        if !m.folder.iter().any(|g| glob_match(g, &f)) { return false; }
    }
    if !m.types.is_empty() && n > 0 {
        let mimes = sel.mimes();
        if !sel.paths.iter().zip(mimes.iter()).all(|(p, mime)| m.types.iter().any(|t| type_token_matches(t, p, mime))) { return false; }
    }
    true
}

// ---------------------------------------------------------------- registro

struct Proc {
    pid: u32,
    tx: std::sync::mpsc::Sender<String>,
    exited: Arc<AtomicBool>,
    ready: Rc<Cell<bool>>,
}

#[derive(Clone)]
pub struct SideItem { pub label: String, pub path: PathBuf, icon: String, file_icon: Option<PathBuf> }

impl SideItem {
    pub fn gicon(&self) -> gio::Icon {
        if let Some(f) = &self.file_icon { return gio::FileIcon::new(&gio::File::for_path(f)).upcast(); }
        let names: Vec<&str> = [self.icon.as_str(), "folder-remote-symbolic", "folder-symbolic"].into_iter().filter(|s| !s.is_empty()).collect();
        icons::themed(&names, true).upcast()
    }
}

pub enum IconSrc { File(PathBuf), Name(String) }
thread_local! { static TEX: RefCell<HashMap<PathBuf, gdk::Paintable>> = RefCell::default(); }

// Imagem de um plugin como textura (SVG via resvg, que não depende do loader do sistema; PNG/JPEG pelo GDK). Com cache.
pub fn file_paintable(path: &Path, px: u32) -> Option<gdk::Paintable> {
    if let Some(p) = TEX.with(|t| t.borrow().get(path).cloned()) { return Some(p); }
    let is_svg = path.extension().map_or(false, |e| e.eq_ignore_ascii_case("svg"));
    let tex: gdk::Paintable = if is_svg {
        let data = std::fs::read(path).ok()?;
        let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
        let size = tree.size();
        let scale = px as f32 / size.width().max(size.height()).max(1.0);
        let (w, h) = (((size.width() * scale).ceil() as u32).max(1), ((size.height() * scale).ceil() as u32).max(1));
        let mut pm = resvg::tiny_skia::Pixmap::new(w, h)?;
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
        let bytes = glib::Bytes::from(pm.data());
        gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, &bytes, w as usize * 4).upcast()
    } else {
        gdk::Texture::from_file(&gio::File::for_path(path)).ok()?.upcast()
    };
    TEX.with(|t| t.borrow_mut().insert(path.to_path_buf(), tex.clone()));
    Some(tex)
}

pub struct FolderLook { pub icon: Option<IconSrc>, pub emblems: Vec<String> }

struct Rule { kind: String, pattern: String, re: Option<regex::Regex>, icon: Option<IconSrc>, emblems: Vec<String> }

#[derive(Default)]
struct Registry {
    all: Vec<Plugin>,
    active: Vec<String>,
    procs: HashMap<String, Proc>,
    failed: HashMap<String, String>,
    dyn_side: HashMap<String, Vec<(String, String, Vec<SideItem>)>>,
    rules: Vec<Rule>,
}

type OpenHandler = Box<dyn Fn(&Path, bool) -> bool>;

thread_local! {
    static REG: RefCell<Registry> = RefCell::default();
    static SUBS: RefCell<Vec<Box<dyn Fn() -> bool>>> = const { RefCell::new(Vec::new()) };
    static INIT: Cell<bool> = const { Cell::new(false) };
    static CUR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static OPEN: RefCell<Vec<OpenHandler>> = const { RefCell::new(Vec::new()) };
}

pub fn set_current_folder(p: Option<PathBuf>) { CUR.with(|c| *c.borrow_mut() = p); }
pub fn current_folder() -> Option<PathBuf> { CUR.with(|c| c.borrow().clone()) }

// `f` devolve false quando o widget que ela atende já não existe (a inscrição é removida).
pub fn subscribe(f: impl Fn() -> bool + 'static) { SUBS.with(|s| s.borrow_mut().push(Box::new(f))); }

fn changed() {
    glib::idle_add_local_once(|| {
        let subs = SUBS.with(|s| std::mem::take(&mut *s.borrow_mut()));
        let kept: Vec<_> = subs.into_iter().filter(|f| f()).collect();
        SUBS.with(|s| { let mut c = s.borrow_mut(); let added = std::mem::take(&mut *c); *c = kept; c.extend(added); });
    });
}

// Cada janela registra como abrir um caminho nela; o `bool` pede só janelas ativas.
pub fn add_open_handler(f: impl Fn(&Path, bool) -> bool + 'static) { OPEN.with(|o| o.borrow_mut().push(Box::new(f))); }

fn open_path(p: &Path) {
    let done = OPEN.with(|o| { let o = o.borrow(); o.iter().any(|f| f(p, true)) || o.iter().any(|f| f(p, false)) });
    if !done { let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(p).uri(), gio::AppLaunchContext::NONE); }
}

pub fn notify(title: &str, body: &str) {
    match gio::Application::default() {
        Some(app) => { let n = gio::Notification::new(title); n.set_body(Some(body)); app.send_notification(None, &n); }
        None => eprintln!("[{title}] {body}"),
    }
}

pub fn init(cfg: &Settings) {
    if INIT.with(|i| i.replace(true)) { return; }
    reload(cfg);
}

fn with_plugin<R>(id: &str, f: impl FnOnce(&Plugin) -> R) -> Option<R> {
    REG.with(|r| r.borrow().all.iter().find(|p| p.id == id).map(f))
}

pub fn is_active(id: &str) -> bool { REG.with(|r| r.borrow().active.iter().any(|a| a == id)) }

// Relê a pasta de plugins e aplica o estado de `plugins_enabled`: liga/desliga processos e refaz os caches.
pub fn reload(cfg: &Settings) {
    let all = discover();
    let active: Vec<String> = all.iter().filter(|p| !p.broken() && cfg.plugins_enabled.contains(&p.id)).map(|p| p.id.clone()).collect();
    let to_stop: Vec<String> = REG.with(|r| r.borrow().procs.keys().filter(|k| !active.contains(k)).cloned().collect());
    for id in to_stop { stop_process(&id); }
    REG.with(|r| {
        let mut r = r.borrow_mut();
        r.dyn_side.retain(|k, _| active.contains(k));
        r.failed.retain(|k, _| !active.contains(k));
        r.all = all;
        r.active = active.clone();
    });
    TEX.with(|t| t.borrow_mut().clear());
    rebuild_caches();
    for id in active {
        let has_proc = REG.with(|r| r.borrow().procs.contains_key(&id));
        if !has_proc { if let Some(p) = with_plugin(&id, |p| p.clone()) { if p.man.process.is_some() { start_process(&p); } } }
    }
    changed();
}

fn rebuild_caches() {
    let (rules, thumbs) = REG.with(|r| {
        let r = r.borrow();
        let mut rules = vec![];
        let mut thumbs = vec![];
        for p in r.all.iter().filter(|p| r.active.contains(&p.id)) {
            for fr in &p.man.folder_rule {
                let icon = (!fr.icon.is_empty()).then(|| {
                    if fr.icon.contains('/') || fr.icon.ends_with(".svg") || fr.icon.ends_with(".png") { IconSrc::File(p.resolve(&fr.icon)) } else { IconSrc::Name(fr.icon.clone()) }
                });
                let pattern = if fr.kind == "path" { expand_home(&fr.pattern).to_string_lossy().trim_end_matches('/').to_string() } else { fr.pattern.clone() };
                let re = (fr.kind == "glob").then(|| glob_regex(&expand_home(&fr.pattern).to_string_lossy())).flatten();
                rules.push(Rule { kind: fr.kind.clone(), pattern, re, icon, emblems: fr.emblems.clone() });
            }
            for t in &p.man.thumbnailer {
                let cmd = match t.command.strip_prefix("./") { Some(rest) => format!("\"{}\"/{rest}", p.dir.display()), None => t.command.clone() };
                thumbs.push((t.mime.clone(), cmd));
            }
        }
        (rules, thumbs)
    });
    REG.with(|r| r.borrow_mut().rules = rules);
    crate::thumbnailer::set_plugin_thumbnailers(thumbs);
}

pub fn folder_look(path: &Path) -> Option<FolderLook> {
    REG.with(|r| {
        let r = r.borrow();
        if r.rules.is_empty() { return None; }
        let full = path.to_string_lossy();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut look = FolderLook { icon: None, emblems: vec![] };
        let mut any = false;
        for rule in &r.rules {
            let hit = match rule.kind.as_str() {
                "path" => full.trim_end_matches('/') == rule.pattern,
                "name" => name.eq_ignore_ascii_case(&rule.pattern),
                _ => rule.re.as_ref().map_or(false, |re| if rule.pattern.contains('/') { re.is_match(&full) } else { re.is_match(&name) }),
            };
            if !hit { continue; }
            any = true;
            if look.icon.is_none() {
                look.icon = match &rule.icon { Some(IconSrc::File(f)) => Some(IconSrc::File(f.clone())), Some(IconSrc::Name(n)) => Some(IconSrc::Name(n.clone())), None => None };
            }
            for e in &rule.emblems { if !look.emblems.contains(e) { look.emblems.push(e.clone()); } }
        }
        any.then_some(look)
    })
}

// ---------------------------------------------------------------- informações para a página de Preferências

#[derive(Clone)]
pub struct Info {
    pub plugin: Plugin,
    pub failed: Option<String>,
}

pub fn list() -> Vec<Info> {
    let all = discover();
    let failed = REG.with(|r| r.borrow().failed.clone());
    all.into_iter().map(|p| { let f = failed.get(&p.id).cloned(); Info { plugin: p, failed: f } }).collect()
}

pub fn values_changed(id: &str) {
    let msg = with_plugin(id, |p| serde_json::json!({"type": "settings", "settings": p.values_json()}));
    if let Some(m) = msg { send(id, m); }
}

// ---------------------------------------------------------------- menus

fn plugin_icon(p: &Plugin, name: &str) -> Option<gio::Icon> {
    if name.trim().is_empty() { return None; }
    if name.contains('/') || name.ends_with(".svg") || name.ends_with(".png") {
        return Some(gio::FileIcon::new(&gio::File::for_path(p.resolve(name))).upcast());
    }
    crate::menu::icon_for(&[name])
}

// Entradas de menu dos plugins ativos, agrupadas por plugin. `strict`: esconde o que não se aplica
// (menu de contexto); senão mostra esmaecido (menu superior).
pub fn menu_entries(place: Place, sel: &Sel, folder: Option<&Path>, strict: bool) -> Vec<Vec<Entry>> {
    let plugs: Vec<Plugin> = REG.with(|r| { let r = r.borrow(); r.all.iter().filter(|p| r.active.contains(&p.id)).cloned().collect() });
    let mut out = vec![];
    for p in plugs {
        let mut group = vec![];
        for m in &p.man.menu {
            if !m.places.iter().any(|x| x == match place { Place::Context => "context", Place::Background => "background", Place::Menubar => "menubar" }) { continue; }
            let ok = applies(m, place, sel, folder);
            if strict && !ok { continue; }
            let e = Entry::new(p.tr(&m.label), plugin_icon(&p, &m.icon), "win.plugin-action")
                .with_target(format!("{}\t{}", p.id, m.id).to_variant()).disabled(!ok);
            group.push(e);
        }
        if !group.is_empty() { out.push(group); }
    }
    out
}

pub fn has_menubar_items() -> bool {
    REG.with(|r| { let r = r.borrow(); r.all.iter().any(|p| r.active.contains(&p.id) && p.man.menu.iter().any(|m| m.places.iter().any(|x| x == "menubar"))) })
}

// ---------------------------------------------------------------- lateral

pub fn sidebar_sections() -> Vec<(String, String, Vec<SideItem>)> {
    REG.with(|r| {
        let r = r.borrow();
        let mut secs: Vec<(String, String, Vec<SideItem>)> = vec![];
        let mut add = |section: &str, title: String, item: SideItem| {
            let id = format!("plug:{section}");
            match secs.iter_mut().find(|s| s.0 == id) {
                Some(s) => { if s.1.is_empty() { s.1 = title; } s.2.push(item); }
                None => secs.push((id, title, vec![item])),
            }
        };
        let title_of = |p: &Plugin, section: &str, given: &str| -> String {
            if section == "network" { return i18n::tr("plugins_section_network"); }
            if !given.is_empty() { return p.tr(given); }
            let mut c = section.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        };
        for p in r.all.iter().filter(|p| r.active.contains(&p.id)) {
            for s in &p.man.sidebar {
                let section = if s.section.is_empty() { "plugins" } else { s.section.as_str() };
                let file_icon = (s.icon.contains('/') || s.icon.ends_with(".svg") || s.icon.ends_with(".png")).then(|| p.resolve(&s.icon));
                add(section, title_of(p, section, &s.section_title), SideItem { label: p.tr(&s.label), path: expand_home(&s.path), icon: s.icon.clone(), file_icon });
            }
            if let Some(list) = r.dyn_side.get(&p.id) {
                for (section, title, items) in list { for it in items { add(section, title_of(p, section, title), it.clone()); } }
            }
        }
        secs
    })
}

// ---------------------------------------------------------------- comandos que o stdout/protocolo devolve ao Gaveta

#[derive(Debug, PartialEq)]
pub enum HostCmd { Clipboard(String), Notify(String), Open(String) }

// Uma linha de stdout de ação: `clipboard: texto`, `notify: texto` ou `open: caminho`. Outras linhas são ignoradas.
pub fn parse_host_line(line: &str) -> Option<HostCmd> {
    let (k, v) = line.split_once(':')?;
    let v = v.strip_prefix(' ').unwrap_or(v).trim_end().to_string();
    match k.trim().to_ascii_lowercase().as_str() {
        "clipboard" => Some(HostCmd::Clipboard(v)),
        "notify" => Some(HostCmd::Notify(v)),
        "open" => Some(HostCmd::Open(v)),
        _ => None,
    }
}

fn exec_host_cmd(id: &str, cmd: HostCmd) {
    let Some((name, perms)) = with_plugin(id, |p| (p.name(), p.man.permissions.clone())) else { return };
    if std::env::var_os("GAVETA_PLUGIN_DEBUG").is_some() { eprintln!("[plugin {id}] comando: {cmd:?}"); }
    let need = match &cmd { HostCmd::Clipboard(_) => "clipboard", HostCmd::Notify(_) => "notify", HostCmd::Open(_) => "open" };
    if !perms.iter().any(|x| x == need) { eprintln!("[plugin {id}] ignorado: falta a permissão {need}"); return; }
    match cmd {
        HostCmd::Clipboard(t) => { if let Some(d) = gdk::Display::default() { d.clipboard().set_text(&t); } }
        HostCmd::Notify(t) => notify(&name, &t),
        HostCmd::Open(p) => open_path(&expand_home(&p)),
    }
}

// ---------------------------------------------------------------- ações (camada 1)

fn sq(s: impl AsRef<std::ffi::OsStr>) -> String { glib::shell_quote(s).to_string_lossy().into_owned() }

// %F caminhos, %U URIs, %P pasta do primeiro item, %f nome, %e nome sem extensão, %d pasta atual (tudo entre aspas de shell).
fn expand_cmd(exec: &str, paths: &[PathBuf], folder: Option<&Path>, allow_sel: bool) -> String {
    let paths: &[PathBuf] = if allow_sel { paths } else { &[] };
    let first = paths.first();
    let parent = first.and_then(|p| p.parent()).map(Path::to_path_buf).or_else(|| folder.map(Path::to_path_buf));
    let mut out = String::new();
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        if c != '%' { out.push(c); continue; }
        match it.next() {
            Some('F') => out += &paths.iter().map(sq).collect::<Vec<_>>().join(" "),
            Some('U') => out += &paths.iter().map(|p| sq(gio::File::for_path(p).uri().as_str())).collect::<Vec<_>>().join(" "),
            Some('P') => out += &parent.as_ref().map(sq).unwrap_or_default(),
            Some('d') => out += &folder.map(sq).unwrap_or_default(),
            Some('f') => out += &first.and_then(|p| p.file_name()).map(sq).unwrap_or_default(),
            Some('e') => out += &first.and_then(|p| p.file_stem()).map(sq).unwrap_or_default(),
            Some('%') => out.push('%'),
            Some(o) => { out.push('%'); out.push(o); }
            None => out.push('%'),
        }
    }
    out
}

fn killpg(pid: u32) { unsafe { libc::kill(-(pid as i32), libc::SIGKILL); } }

enum JobEv { Line(String), Done(Result<i32, String>, String) }

pub fn run_action(pid: &str, mid: &str, paths: Vec<PathBuf>, folder: Option<PathBuf>) {
    let Some((p, m)) = with_plugin(pid, |p| p.man.menu.iter().find(|m| m.id == mid).map(|m| (p.clone(), m.clone()))).flatten() else { return };
    if !is_active(pid) { return; }
    if m.handler == "process" {
        let sel_ok = p.has("read_selection");
        let msg = serde_json::json!({
            "type": "action", "id": m.id,
            "paths": if sel_ok { paths.iter().map(|x| x.to_string_lossy().into_owned()).collect::<Vec<_>>() } else { vec![] },
            "folder": folder.as_ref().map(|f| f.to_string_lossy().into_owned()),
        });
        if !send(pid, msg) { notify(&p.name(), &i18n::tr("plugin_not_running")); }
        return;
    }
    let cmd = expand_cmd(&m.command, &paths, folder.as_deref(), p.has("read_selection"));
    let timeout = Duration::from_secs(if m.timeout == 0 { 120 } else { m.timeout });
    let _ = std::fs::create_dir_all(data_dir_of(&p.id));
    let mut c = Command::new("sh");
    c.arg("-c").arg(&cmd).current_dir(&p.dir).envs(p.env(folder.as_deref(), Some(&paths)))
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => { notify(&p.name(), &i18n::trf("plugin_failed", &[("error", &e.to_string())])); return; }
    };
    let cpid = child.id();
    let (tx, mut rx) = futures_channel::mpsc::unbounded::<JobEv>();
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    std::thread::spawn(move || {
        let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
        let (eof_tx, eof_rx) = std::sync::mpsc::channel::<()>();
        if let Some(o) = stdout {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(o).lines().map_while(Result::ok) { let _ = tx.unbounded_send(JobEv::Line(l)); }
                let _ = eof_tx.send(());
            });
        }
        if let Some(e) = stderr {
            let tail = tail.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(e).lines().map_while(Result::ok) {
                    if let Ok(mut t) = tail.lock() { t.push_back(l); if t.len() > 10 { t.pop_front(); } }
                }
            });
        }
        let start = Instant::now();
        let res = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s.code().unwrap_or(-1)),
                Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(40)),
                Ok(None) => { killpg(cpid); let _ = child.wait(); break Err(format!("timeout:{}", timeout.as_secs())); }
                Err(e) => break Err(e.to_string()),
            }
        };
        let _ = eof_rx.recv_timeout(Duration::from_millis(1500)); // dá tempo de entregar as últimas linhas
        let last = tail.lock().ok().and_then(|t| t.iter().rev().find(|l| !l.trim().is_empty()).cloned()).unwrap_or_default();
        let _ = tx.unbounded_send(JobEv::Done(res, last));
    });
    let id = p.id.clone();
    glib::spawn_future_local(async move {
        while let Some(ev) = rx.next().await {
            match ev {
                JobEv::Line(l) => { if let Some(c) = parse_host_line(&l) { exec_host_cmd(&id, c); } }
                JobEv::Done(res, last) => {
                    let name = with_plugin(&id, |p| p.name()).unwrap_or_else(|| id.clone());
                    match res {
                        Ok(0) => {}
                        Ok(code) => notify(&name, &i18n::trf("plugin_action_failed", &[("code", &code.to_string()), ("error", &last)])),
                        Err(e) if e.starts_with("timeout:") => notify(&name, &i18n::trf("plugin_action_timeout", &[("s", &e[8..])])),
                        Err(e) => notify(&name, &i18n::trf("plugin_failed", &[("error", &e)])),
                    }
                    break;
                }
            }
        }
    });
}

// ---------------------------------------------------------------- processos (camada 2)

enum ProcEv { Line(String), Exit(i32, String) }

fn send(id: &str, v: serde_json::Value) -> bool {
    REG.with(|r| r.borrow().procs.get(id).map_or(false, |p| p.tx.send(v.to_string()).is_ok()))
}

fn start_process(p: &Plugin) {
    let Some(spec) = p.man.process.clone() else { return };
    let _ = std::fs::create_dir_all(data_dir_of(&p.id));
    let mut c = Command::new("sh");
    c.arg("-c").arg(&spec.command).current_dir(&p.dir).envs(p.env(None, None))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => { fail(&p.id, &format!("não foi possível iniciar: {e}")); return; }
    };
    let pid = child.id();
    let (stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    // escritor: ao soltar o `tx` o loop termina e o stdin fecha (o plugin vê EOF e deve encerrar)
    std::thread::spawn(move || {
        let mut w = stdin;
        for line in rx { if w.write_all(line.as_bytes()).and_then(|_| w.write_all(b"\n")).and_then(|_| w.flush()).is_err() { break; } }
    });
    let exited = Arc::new(AtomicBool::new(false));
    let (etx, mut erx) = futures_channel::mpsc::unbounded::<ProcEv>();
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
    {
        let tail = tail.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Ok(mut t) = tail.lock() { t.push_back(l); if t.len() > 10 { t.pop_front(); } }
            }
        });
    }
    {
        let (exited, etx) = (exited.clone(), etx.clone());
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) { if etx.unbounded_send(ProcEv::Line(l)).is_err() { break; } }
            let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
            exited.store(true, Ordering::SeqCst);
            let last = tail.lock().ok().and_then(|t| t.iter().rev().find(|l| !l.trim().is_empty()).cloned()).unwrap_or_default();
            let _ = etx.unbounded_send(ProcEv::Exit(code, last));
        });
    }
    let ready = Rc::new(Cell::new(false));
    let init = serde_json::json!({
        "type": "init", "api_version": API_VERSION, "id": p.id, "lang": i18n::active_code(),
        "dir": p.dir, "data_dir": data_dir_of(&p.id), "config_file": p.values_file(), "settings": p.values_json(),
    });
    let _ = tx.send(init.to_string());
    REG.with(|r| { r.borrow_mut().procs.insert(p.id.clone(), Proc { pid, tx, exited, ready: ready.clone() }); });
    let id = p.id.clone();
    glib::spawn_future_local(async move {
        while let Some(ev) = erx.next().await {
            match ev {
                ProcEv::Line(l) => on_proc_line(&id, pid, &l),
                ProcEv::Exit(code, last) => {
                    // só vale se este ainda é o processo registrado (parar/falhar já o removeu)
                    if REG.with(|r| r.borrow().procs.get(&id).map_or(false, |p| p.pid == pid)) {
                        fail(&id, &i18n::trf("plugin_exited", &[("code", &code.to_string()), ("error", &last)]));
                    }
                    break;
                }
            }
        }
    });
    let (id, secs) = (p.id.clone(), if spec.startup_timeout == 0 { 10 } else { spec.startup_timeout.min(120) });
    glib::timeout_add_local_once(Duration::from_secs(secs), move || {
        if !ready.get() && REG.with(|r| r.borrow().procs.get(&id).map_or(false, |p| p.pid == pid)) {
            fail(&id, &i18n::trf("plugin_no_ready", &[("s", &secs.to_string())]));
        }
    });
}

fn on_proc_line(id: &str, pid: u32, line: &str) {
    if !REG.with(|r| r.borrow().procs.get(id).map_or(false, |p| p.pid == pid)) { return; }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { eprintln!("[plugin {id}] linha inválida: {line}"); return };
    let text = || v.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
    match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "ready" => REG.with(|r| { if let Some(p) = r.borrow().procs.get(id) { p.ready.set(true); } }),
        "log" => eprintln!("[plugin {id}] {}", text()),
        "notify" => exec_host_cmd(id, HostCmd::Notify(text())),
        "clipboard" => exec_host_cmd(id, HostCmd::Clipboard(text())),
        "open" => exec_host_cmd(id, HostCmd::Open(v.get("path").and_then(|t| t.as_str()).unwrap_or("").to_string())),
        "sidebar.set" => {
            if !with_plugin(id, |p| p.has("sidebar")).unwrap_or(false) { eprintln!("[plugin {id}] ignorado: falta a permissão sidebar"); return; }
            let section = v.get("section").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).unwrap_or("plugins").to_string();
            let title = v.get("section_title").and_then(|s| s.as_str()).unwrap_or("").to_string();
            let items: Vec<SideItem> = v.get("items").and_then(|i| i.as_array()).map(|a| a.iter().filter_map(|it| {
                let label = it.get("label")?.as_str()?.to_string();
                let path = expand_home(it.get("path")?.as_str()?);
                let icon = it.get("icon").and_then(|i| i.as_str()).unwrap_or("").to_string();
                let file_icon = (icon.contains('/')).then(|| PathBuf::from(&icon));
                Some(SideItem { label, path, icon, file_icon })
            }).collect()).unwrap_or_default();
            REG.with(|r| {
                let mut r = r.borrow_mut();
                let e = r.dyn_side.entry(id.to_string()).or_default();
                e.retain(|(s, _, _)| *s != section);
                if !items.is_empty() { e.push((section, title, items)); }
            });
            changed();
        }
        other => eprintln!("[plugin {id}] mensagem desconhecida: {other:?}"),
    }
}

// Desliga o plugin (processo morto, estado desligado na configuração) e avisa o usuário.
fn fail(id: &str, msg: &str) {
    let name = with_plugin(id, |p| p.name()).unwrap_or_else(|| id.to_string());
    let pid = REG.with(|r| r.borrow_mut().procs.remove(id).map(|p| p.pid));
    if let Some(pid) = pid { killpg(pid); }
    REG.with(|r| {
        let mut r = r.borrow_mut();
        r.active.retain(|a| a != id);
        r.dyn_side.remove(id);
        r.failed.insert(id.to_string(), msg.to_string());
    });
    let mut cfg = Settings::load();
    if cfg.plugins_enabled.iter().any(|x| x == id) { cfg.plugins_enabled.retain(|x| x != id); cfg.save(); }
    rebuild_caches();
    notify(&name, &i18n::trf("plugin_disabled", &[("error", msg)]));
    changed();
}

fn stop_process(id: &str) {
    let Some(p) = REG.with(|r| r.borrow_mut().procs.remove(id)) else { return };
    let _ = p.tx.send(serde_json::json!({"type": "shutdown"}).to_string());
    let (pid, exited) = (p.pid, p.exited.clone());
    drop(p); // fecha o stdin depois do shutdown
    glib::timeout_add_local_once(Duration::from_secs(3), move || { if !exited.load(Ordering::SeqCst) { killpg(pid); } });
}

// Ao fechar o aplicativo: pede o desligamento, espera um pouco e mata o que sobrar.
pub fn shutdown_all() {
    let procs: Vec<Proc> = REG.with(|r| r.borrow_mut().procs.drain().map(|(_, p)| p).collect());
    for p in &procs { let _ = p.tx.send(serde_json::json!({"type": "shutdown"}).to_string()); }
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end && !procs.iter().all(|p| p.exited.load(Ordering::SeqCst)) { std::thread::sleep(Duration::from_millis(50)); }
    for p in &procs { if !p.exited.load(Ordering::SeqCst) { killpg(p.pid); } }
}

// Apaga a pasta do plugin (só dentro da pasta de plugins). Para o processo antes.
pub fn delete_plugin(id: &str) -> Result<(), String> {
    let dir = with_plugin(id, |p| p.dir.clone()).or_else(|| discover().into_iter().find(|p| p.id == id).map(|p| p.dir)).ok_or("plugin não encontrado")?;
    stop_process(id);
    let root = plugins_dir().canonicalize().map_err(|e| e.to_string())?;
    let meta = std::fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() { return std::fs::remove_file(&dir).map_err(|e| e.to_string()); }
    let canon = dir.canonicalize().map_err(|e| e.to_string())?;
    if canon == root || !canon.starts_with(&root) { return Err("a pasta está fora da pasta de plugins".into()); }
    std::fs::remove_dir_all(&canon).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_lines() {
        assert_eq!(parse_host_line("clipboard: https://x.y/z"), Some(HostCmd::Clipboard("https://x.y/z".into())));
        assert_eq!(parse_host_line("NOTIFY: oi"), Some(HostCmd::Notify("oi".into())));
        assert_eq!(parse_host_line("open:/tmp/a b"), Some(HostCmd::Open("/tmp/a b".into())));
        assert_eq!(parse_host_line("lixo: x"), None);
        assert_eq!(parse_host_line("sem dois pontos"), None);
    }

    #[test]
    fn globs() {
        assert!(glob_regex("*.txt").unwrap().is_match("a.txt"));
        assert!(!glob_regex("*.txt").unwrap().is_match("a/b.txt"));
        assert!(glob_regex("/home/**/x").unwrap().is_match("/home/a/b/x"));
        assert!(glob_regex("fot?").unwrap().is_match("foto"));
    }

    #[test]
    fn conditions() {
        let m = MenuItem { id: "a".into(), places: vec!["context".into()], selection: "single".into(), types: vec![".txt".into(), "text/*".into()], ..Default::default() };
        let dir = std::env::temp_dir().join("gaveta-plug-test");
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("a.txt");
        std::fs::write(&f, "x").unwrap();
        assert!(applies(&m, Place::Context, &Sel::new(vec![f.clone()]), None));
        assert!(!applies(&m, Place::Context, &Sel::new(vec![f.clone(), f.clone()]), None));
        assert!(!applies(&m, Place::Context, &Sel::new(vec![dir.clone()]), None));
        assert!(!applies(&m, Place::Menubar, &Sel::new(vec![f]), None));
    }

    #[test]
    fn expand() {
        let s = expand_cmd("./x.sh %F %d", &[PathBuf::from("/a b/c.txt")], Some(Path::new("/a b")), true);
        assert_eq!(s, "./x.sh '/a b/c.txt' '/a b'");
        assert_eq!(expand_cmd("./x.sh %F", &[PathBuf::from("/a")], None, false), "./x.sh ");
    }
}
