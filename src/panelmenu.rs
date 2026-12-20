// Menu do ícone do Gaveta no painel (clique direito): atalhos dos Favoritos, Pasta Pessoal, Lixeira e atalhos
// do usuário. O painel (Cinnamon, XFCE, GNOME…) lê isso das "Ações" do arquivo .desktop do aplicativo, então o
// Gaveta mantém o seu .desktop atualizado em ~/.local/share/applications e, se o usuário já tiver um .desktop
// que lança o Gaveta (ex.: um lançador fixado no painel), atualiza as ações nele também.
use crate::{bookmarks::BookmarksData, i18n::tr, settings::Settings};
use gtk::glib;
use std::{cell::RefCell, path::{Path, PathBuf}};

const BEGIN: &str = "# gaveta-actions-begin";
const END: &str = "# gaveta-actions-end";
const PREFIX: &str = "gaveta-";

pub struct Shortcut { pub id: String, pub name: String, pub path: String, pub icon: &'static str }

pub fn trash_dir() -> PathBuf { glib::user_data_dir().join("Trash").join("files") }

fn base(p: &str) -> String { Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| p.to_string()) }

// Todos os atalhos possíveis, na ordem do menu (o que está desligado em `panel_disabled` fica de fora na hora de gravar).
pub fn all_shortcuts(cfg: &Settings, bd: &BookmarksData) -> Vec<Shortcut> {
    let mut v = vec![];
    for f in bd.favorites.iter().filter(|f| f.enabled) {
        let name = if f.label.is_empty() { base(&f.path) } else { f.label.clone() };
        v.push(Shortcut { id: format!("fav:{}", f.path), name, path: f.path.clone(), icon: "folder" });
    }
    v.push(Shortcut { id: "home".into(), name: tr("home_folder"), path: glib::home_dir().to_string_lossy().into_owned(), icon: "user-home" });
    v.push(Shortcut { id: "trash".into(), name: tr("trash_bin"), path: trash_dir().to_string_lossy().into_owned(), icon: "user-trash" });
    for c in &cfg.panel_shortcuts {
        let name = if c.name.is_empty() { base(&c.path) } else { c.name.clone() };
        v.push(Shortcut { id: format!("cust:{}", c.path), name, path: c.path.clone(), icon: "folder" });
    }
    v
}

// Aspas do campo Exec (regras do Desktop Entry) e depois escape da string do arquivo.
fn exec_arg(a: &str) -> String {
    let mut q = String::from("\"");
    for ch in a.chars() {
        match ch { '"' | '`' | '$' | '\\' => { q.push('\\'); q.push(ch); } '%' => q.push_str("%%"), c => q.push(c) }
    }
    q.push('"');
    q.replace('\\', "\\\\")
}

fn clean(s: &str) -> String { s.replace(['\n', '\r', ';'], " ") }

fn actions_block(exe: &str, items: &[&Shortcut]) -> String {
    let mut out = String::new();
    for (i, it) in items.iter().enumerate() {
        out.push_str(&format!("[Desktop Action {PREFIX}{i}]\nName={}\nIcon={}\nExec={} {}\n\n", clean(&it.name), it.icon, exec_arg(exe), exec_arg(&it.path)));
    }
    out
}

// Reescreve `text` (um .desktop) mantendo o que for do usuário e trocando só o que o Gaveta gerou.
fn patch(text: &str, exe: &str, items: &[&Shortcut]) -> String {
    let mut head: Vec<String> = vec![];
    let mut groups: Vec<String> = vec![]; // grupos de ação que não são nossos, com o texto completo
    let mut cur: Option<(String, Vec<String>)> = None;
    let mut skip_ours = false;
    let mut in_entry = false;
    let mut kept_actions: Vec<String> = vec![];
    for line in text.lines() {
        let t = line.trim();
        if t == BEGIN { skip_ours = true; continue; }
        if t == END { skip_ours = false; continue; }
        if skip_ours { continue; }
        if t.starts_with('[') && t.ends_with(']') {
            if let Some((n, lines)) = cur.take() { if n != "ours" { groups.push(lines.join("\n")); } }
            in_entry = t == "[Desktop Entry]";
            if in_entry { head.push(line.to_string()); continue; }
            if t.starts_with("[Desktop Action ") && t[16..t.len() - 1].starts_with(PREFIX) { // nosso grupo antigo (sem marcadores)
                cur = Some(("ours".into(), vec![])); continue; }
            cur = Some((t.to_string(), vec![line.to_string()]));
            continue;
        }
        if let Some((name, lines)) = cur.as_mut() { if name != "ours" { lines.push(line.to_string()); } continue; }
        if in_entry {
            if let Some(v) = t.strip_prefix("Actions=") { kept_actions.extend(v.split(';').filter(|a| !a.is_empty() && !a.starts_with(PREFIX)).map(str::to_string)); continue; }
            // o Exec tem de apontar para o binário atual: preservar o antigo fazia o painel
            // continuar abrindo a versão velha depois de atualizar o Gaveta
            if t.starts_with("Exec=") { head.push(format!("Exec={} %U", exec_arg(exe))); continue; }
        }
        head.push(line.to_string());
    }
    if let Some((n, lines)) = cur.take() { if n != "ours" { groups.push(lines.join("\n")); } }
    let mut ids = kept_actions;
    ids.extend((0..items.len()).map(|i| format!("{PREFIX}{i}")));
    let mut out = String::new();
    for l in &head {
        out.push_str(l);
        out.push('\n');
        if l.trim() == "[Desktop Entry]" && !ids.is_empty() { out.push_str(&format!("Actions={};\n", ids.join(";"))); }
    }
    while out.ends_with("\n\n") { out.pop(); }
    out.push('\n');
    for g in groups { out.push_str(&g); out.push_str("\n\n"); }
    out.push_str(BEGIN);
    out.push('\n');
    out.push_str(&actions_block(exe, items));
    out.push_str(END);
    out.push('\n');
    out
}

fn template(exe: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName=Gaveta\nComment={}\nExec={} %U\nIcon=dev.VictorVoltzz.Gaveta\nTerminal=false\nStartupNotify=true\nCategories=System;FileTools;FileManager;\nMimeType=inode/directory;\nStartupWMClass=dev.VictorVoltzz.Gaveta\n", clean(&tr("app_comment")), exec_arg(exe))
}

// O Exec aponta para este binário (ou para um comando chamado gaveta).
fn launches_us(text: &str, exe_name: &str) -> bool {
    text.lines().any(|l| l.trim().strip_prefix("Exec=").map_or(false, |v| {
        let first = v.trim().trim_start_matches('"').split(|c: char| c == ' ' || c == '"').next().unwrap_or("");
        Path::new(first).file_name().map_or(false, |n| n.to_string_lossy().eq_ignore_ascii_case(exe_name) || n.to_string_lossy().eq_ignore_ascii_case("gaveta"))
    }))
}

thread_local! { static LAST: RefCell<String> = const { RefCell::new(String::new()) }; }

// Ícone do aplicativo embutido: instalado no tema do usuário para o lançador gerado (e o painel) acharem
// o ícone mesmo rodando de qualquer pasta, sem pacote .deb/AppImage.
const ICON_SVG: &str = include_str!("../packaging/dev.VictorVoltzz.Gaveta.svg");

fn install_icon() {
    let dir = glib::user_data_dir().join("icons/hicolor/scalable/apps");
    let file = dir.join("dev.VictorVoltzz.Gaveta.svg");
    if std::fs::read_to_string(&file).map_or(true, |old| old != ICON_SVG) {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&file, ICON_SVG);
    }
}

pub fn update(bd: &BookmarksData) {
    install_icon();
    let cfg = Settings::load();
    // Rodando de um AppImage, o executável fica numa montagem temporária (/tmp/.mount_…): o lançador
    // gravado tem de apontar para o arquivo .AppImage (variável APPIMAGE do runtime), não para a montagem.
    let exe = match std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        Some(appimage) => PathBuf::from(appimage),
        None => match std::env::current_exe() { Ok(exe) => exe, Err(_) => return },
    };
    let exe = exe.to_string_lossy().into_owned();
    let all = all_shortcuts(&cfg, bd);
    let items: Vec<&Shortcut> = all.iter().filter(|s| !cfg.panel_disabled.contains(&s.id)).collect();
    let key = format!("{exe}\n{}", items.iter().map(|s| format!("{}|{}|{}", s.id, s.name, s.path)).collect::<Vec<_>>().join("\n"));
    if LAST.with(|l| *l.borrow() == key) { return; }
    LAST.with(|l| *l.borrow_mut() = key);

    let _ = std::fs::create_dir_all(trash_dir());
    let dir = glib::user_data_dir().join("applications");
    let _ = std::fs::create_dir_all(&dir);
    // No Wayland o painel casa a janela pelo app id, então o arquivo tem de ter esse nome.
    let ours = dir.join("dev.VictorVoltzz.Gaveta.desktop");
    let exe_name = Path::new(&exe).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // nomes antigos que este código gerava: apaga para não duplicar o menu
    for legacy in ["Gaveta.desktop", "dev.example.Gaveta.desktop"] {
        let p = dir.join(legacy);
        let Ok(t) = std::fs::read_to_string(&p) else { continue };
        if t.contains(BEGIN) || launches_us(&t, &exe_name) { let _ = std::fs::remove_file(&p); }
    }
    let mut targets: Vec<PathBuf> = vec![ours.clone()];
    // lançadores do usuário que já abrem o Gaveta (o fixado no painel costuma ser um deles)
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p == ours || p.extension().map_or(true, |x| x != "desktop") { continue; }
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            if launches_us(&t, &exe_name) { targets.push(p); }
        }
    }
    for t in targets {
        let old = std::fs::read_to_string(&t).unwrap_or_else(|_| template(&exe));
        let new = patch(&old, &exe, &items);
        if new != old || !t.exists() { let _ = std::fs::write(&t, new); }
    }
    // avisa o painel/menu de aplicativos
    let _ = std::process::Command::new("update-desktop-database").arg(&dir).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}
