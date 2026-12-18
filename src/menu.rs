// Menu de contexto dos itens: itens próprios do Gaveta + ações .nemo_action. O que aparece e o estilo dos
// ícones vêm das preferências (guardadas aqui, por thread, para o menu ser montado a cada clique direito).
use crate::{actions::Action, ctxmenu::Entry, icons, settings::Settings};
use gtk::{gio, prelude::*};
use std::{cell::RefCell, collections::HashSet};

pub struct Builtin { pub id: &'static str, pub label: &'static str, pub icons: &'static [&'static str] }

pub const BUILTINS: &[Builtin] = &[
    Builtin { id: "gaveta:open", label: "open", icons: &["document-open"] },
    Builtin { id: "gaveta:follow", label: "mn_follow_link", icons: &["go-jump"] },
    Builtin { id: "gaveta:open-with", label: "open_with", icons: &["document-open"] },
    Builtin { id: "gaveta:run-term", label: "run_in_terminal", icons: &["utilities-terminal", "terminal"] },
    Builtin { id: "gaveta:open-tab", label: "open_tab", icons: &["tab-new", "window-new"] },
    Builtin { id: "gaveta:copy", label: "copy", icons: &["edit-copy"] },
    Builtin { id: "gaveta:cut", label: "cut", icons: &["edit-cut"] },
    Builtin { id: "gaveta:paste", label: "paste", icons: &["edit-paste"] },
    Builtin { id: "gaveta:paste-link", label: "mn_paste_link", icons: &["insert-link", "emblem-symbolic-link"] },
    Builtin { id: "gaveta:rename", label: "rename", icons: &["edit-rename", "document-edit"] },
    Builtin { id: "gaveta:pin", label: "mn_pin", icons: &["view-pin", "pin", "emblem-favorite"] },
    Builtin { id: "gaveta:link", label: "mn_make_link", icons: &["insert-link", "emblem-symbolic-link"] },
    Builtin { id: "gaveta:trash", label: "trash", icons: &["user-trash"] },
    Builtin { id: "gaveta:delete", label: "delete_forever", icons: &["edit-delete"] },
    Builtin { id: "gaveta:compress", label: "compress", icons: &["package-x-generic", "application-x-archive"] },
    Builtin { id: "gaveta:extract", label: "extract_here", icons: &["package-x-generic", "folder-download"] },
    Builtin { id: "gaveta:extract-to", label: "extract_to", icons: &["folder-download", "package-x-generic"] },
    Builtin { id: "gaveta:color", label: "folder_color", icons: &["color-select", "applications-graphics"] },
    Builtin { id: "gaveta:props", label: "properties", icons: &["document-properties"] },
];

#[derive(Clone, Copy, PartialEq)]
pub enum IconMode { Color, Symbolic, Off }

struct Cfg { disabled: HashSet<String>, icons: IconMode }

thread_local! { static CFG: RefCell<Cfg> = RefCell::new(Cfg { disabled: HashSet::new(), icons: IconMode::Color }); }

pub fn mode_from(s: &str) -> IconMode { match s { "symbolic" => IconMode::Symbolic, "off" => IconMode::Off, _ => IconMode::Color } }

fn nemo_settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup("org.nemo.plugins", true)?;
    if !schema.has_key("disabled-actions") { return None; }
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

pub fn nemo_available() -> bool { nemo_settings().is_some() }

// Ids desativados apenas no Gaveta (não altera o GSettings do Nemo).
pub fn disabled_set(cfg: &Settings) -> HashSet<String> {
    let mut s: HashSet<String> = cfg.disabled_menu.iter().cloned().collect();
    if cfg.nemo_compat {
        s.extend(cfg.gaveta_disabled_nemo.iter().cloned());
    }
    s
}

pub fn apply_cfg(cfg: &Settings) {
    let (mut d, m) = (disabled_set(cfg), mode_from(&cfg.context_icons));
    // "Incluir um comando excluir que não utiliza a Lixeira" desligado: some dos menus
    if !cfg.show_delete_command { d.insert("gaveta:delete".to_string()); }
    CFG.with(|c| *c.borrow_mut() = Cfg { disabled: d, icons: m });
}

fn enabled(id: &str) -> bool { CFG.with(|c| !c.borrow().disabled.contains(id)) }

// Ícone do item conforme a preferência (coloridos, simbólicos ou nenhum).
pub fn icon_for(names: &[&str]) -> Option<gio::Icon> {
    match CFG.with(|c| c.borrow().icons) {
        IconMode::Off => None,
        IconMode::Symbolic => Some(icons::themed_forced(names, true).upcast()),
        IconMode::Color => Some(icons::themed_forced(names, false).upcast()),
    }
}

fn builtin(id: &str) -> &'static Builtin { BUILTINS.iter().find(|b| b.id == id).unwrap() }

fn item(id: &str, action: &str) -> Option<Entry> {
    if !enabled(id) { return None; }
    let b = builtin(id);
    Some(Entry::new(crate::i18n::tr(b.label), icon_for(b.icons), action))
}

fn is_executable_file(f: &gio::FileInfo) -> bool {
    f.file_type() != gio::FileType::Directory && f.has_attribute("access::can-execute") && f.boolean("access::can-execute")
}

fn path_of(f: &gio::FileInfo) -> Option<std::path::PathBuf> {
    f.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|x| x.path())
}

// Um único item, e ele é um link simbólico (o tipo do alvo não importa).
fn one_symlink(files: &[gio::FileInfo]) -> bool {
    let [f] = files else { return false };
    if f.is_symlink() { return true; }
    path_of(f).and_then(|p| std::fs::symlink_metadata(p).ok()).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

// "Abrir" vira "Abrir com <aplicativo padrão>" (com o ícone dele) quando todos os itens são arquivos do mesmo tipo.
fn open_entry(files: &[gio::FileInfo]) -> Option<Entry> {
    if !enabled("gaveta:open") { return None; }
    let b = builtin("gaveta:open");
    let ct = files.first().and_then(|f| f.content_type()).map(|c| c.to_string());
    let same = files.iter().all(|f| f.file_type() != gio::FileType::Directory && f.content_type().map(|c| c.to_string()) == ct);
    if let (true, Some(ct)) = (same, ct) {
        if let Some(app) = crate::openwith::default_app(&ct) {
            let icon = match CFG.with(|c| c.borrow().icons) { IconMode::Off => None, _ => app.icon() };
            return Some(Entry::new(crate::i18n::trf("open_with_app", &[("app", app.display_name().as_str())]), icon, "win.open"));
        }
    }
    Some(Entry::new(crate::i18n::tr(b.label), icon_for(b.icons), "win.open"))
}

// Submenu "Abrir com": aplicativos recomendados + "Outro aplicativo…".
fn open_with_entry(files: &[gio::FileInfo]) -> Option<Entry> {
    if !enabled("gaveta:open-with") || files.is_empty() || files.iter().any(|f| f.file_type() == gio::FileType::Directory) { return None; }
    let ct = files.first().and_then(|f| f.content_type()).map(|c| c.to_string()).unwrap_or_default();
    let def_id = crate::openwith::default_app(&ct).and_then(|a| a.id()).map(|s| s.to_string());
    let mut apps = crate::openwith::recommended(&ct);
    if let Some(d) = crate::openwith::default_app(&ct) { apps.retain(|a| a.id() != d.id()); apps.insert(0, d); }
    let mut items: Vec<Entry> = apps.iter().filter_map(|a| {
        let id = a.id()?.to_string();
        let mut name = a.display_name().to_string();
        if Some(&id) == def_id.as_ref() { name.push_str(&crate::i18n::tr("app_default_suffix")); }
        Some(Entry::new(name, a.icon(), "win.open-with").with_target(id.to_variant()))
    }).collect();
    let mut sections = vec![];
    if !items.is_empty() { sections.push(std::mem::take(&mut items)); }
    sections.push(vec![Entry::new(crate::i18n::tr("other_app"), icon_for(&["application-x-executable", "system-run"]), "win.open-with-other")]);
    // o submenu é uma lista só: aplicativos, um separador visual não existe, então o "Outro aplicativo…" vai no fim
    let flat: Vec<Entry> = sections.into_iter().flatten().collect();
    Some(Entry::submenu(crate::i18n::tr("open_with"), icon_for(&["document-open"]), flat))
}

fn section(items: Vec<Option<Entry>>) -> Vec<Entry> { items.into_iter().flatten().collect() }

// Seções do menu de contexto dos itens selecionados.
pub fn build(files: &[gio::FileInfo], acts: &[Action]) -> Vec<Vec<Entry>> {
    let is_dir = |f: &gio::FileInfo| f.file_type() == gio::FileType::Directory;
    let any_dir = files.iter().any(is_dir);
    let all_dirs = !files.is_empty() && files.iter().all(is_dir);
    let all_arch = !files.is_empty() && files.iter().all(crate::archive::info_is_archive);

    let color = if any_dir { item("gaveta:color", "item.hue-slider") } else { None };

    // "Fixar" vira "Desafixar" quando todos os itens selecionados já estão fixados
    let pin = item("gaveta:pin", "win.pin").map(|mut e| {
        let paths: Vec<std::path::PathBuf> = files.iter().filter_map(|f| f.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|x| x.path())).collect();
        if crate::pins::all_pinned(&paths) { e.label = crate::i18n::tr("mn_unpin"); }
        e
    });

    let mut ext: Vec<Entry> = vec![];
    for (i, a) in acts.iter().enumerate().filter(|(_, a)| enabled(&a.id) && a.applies(files)) {
        let icon = a.icon.as_deref().filter(|n| !n.trim().is_empty()).and_then(|n| icon_for(&[n]));
        ext.push(Entry::new(a.name.clone(), icon, "item.na").with_target((i as u32).to_variant()));
    }

    let plug: Vec<Entry> = crate::plugins::menu_entries(crate::plugins::Place::Context, &crate::plugins::Sel::from_infos(files), None, true).into_iter().flatten().collect();

    vec![
        section(vec![
            open_entry(files),
            open_with_entry(files),
            if files.len() == 1 && is_executable_file(&files[0]) { item("gaveta:run-term", "win.run-terminal") } else { None },
            if all_dirs { item("gaveta:open-tab", "win.open-tab") } else { None },
            if one_symlink(files) { item("gaveta:follow", "win.follow-link") } else { None },
        ]),
        section(vec![item("gaveta:copy", "win.copy"), item("gaveta:cut", "win.cut"), item("gaveta:paste", "win.paste"), item("gaveta:paste-link", "win.paste-link")]),
        section(vec![item("gaveta:rename", "win.rename"), item("gaveta:link", "win.make-link"), pin, item("gaveta:trash", "win.trash"), item("gaveta:delete", "win.delete")]),
        section(vec![
            item("gaveta:compress", "win.compress"),
            if all_arch { item("gaveta:extract", "win.extract") } else { None },
            if all_arch { item("gaveta:extract-to", "win.extract-to") } else { None },
        ]),
        section(vec![color]),
        ext,
        plug,
        section(vec![item("gaveta:props", "win.props")]),
    ]
}


#[allow(dead_code)]
pub fn build_context_menu(cfg: &crate::settings::Settings) -> gtk::gio::Menu {
    let menu = gtk::gio::Menu::new();

    let sec_open = gtk::gio::Menu::new();
    sec_open.append(Some(&crate::i18n::tr("open")), Some("win.open"));
    if cfg.ctx_open_tab {
        sec_open.append(Some(&crate::i18n::tr("open_in_new_tab")), Some("win.open-tab"));
    }
    if cfg.ctx_terminal {
        sec_open.append(Some(&crate::i18n::tr("open_terminal")), Some("win.open-terminal"));
    }
    menu.append_section(None, &sec_open);

    let sec_clip = gtk::gio::Menu::new();
    sec_clip.append(Some(&crate::i18n::tr("cut")), Some("win.cut"));
    sec_clip.append(Some(&crate::i18n::tr("copy")), Some("win.copy"));
    sec_clip.append(Some(&crate::i18n::tr("paste")), Some("win.paste"));
    if cfg.ctx_copy_move {
        sec_clip.append(Some(&crate::i18n::tr("copy_to")), Some("win.copy-to"));
        sec_clip.append(Some(&crate::i18n::tr("move_to")), Some("win.move-to"));
    }
    menu.append_section(None, &sec_clip);

    let sec_edit = gtk::gio::Menu::new();
    sec_edit.append(Some(&crate::i18n::tr("rename")), Some("win.rename"));
    sec_edit.append(Some(&crate::i18n::tr("move_to_trash")), Some("win.trash"));
    if cfg.show_delete_command { sec_edit.append(Some(&crate::i18n::tr("delete_permanently")), Some("win.delete")); }
    sec_edit.append(Some(&crate::i18n::tr("compress")), Some("win.compress"));
    sec_edit.append(Some(&crate::i18n::tr("extract")), Some("win.extract"));
    menu.append_section(None, &sec_edit);

    if cfg.ctx_properties {
        let sec_props = gtk::gio::Menu::new();
        sec_props.append(Some(&crate::i18n::tr("properties")), Some("win.props"));
        menu.append_section(None, &sec_props);
    }

    menu
}
