// Itens fixados ("Fixar" no menu de contexto): ficam no topo da ordenação e com o nome em negrito.
// A lista é um arquivo próprio (~/.config/gaveta/pinned.toml, caminhos absolutos): funciona em qualquer sistema de arquivos,
// mas, se o item for renomeado ou movido por fora do Gaveta, deixa de estar fixado.
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, collections::BTreeSet, path::{Path, PathBuf}};

thread_local! {
    static PINS: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
    static SORTERS: RefCell<Vec<glib::WeakRef<gtk::CustomSorter>>> = const { RefCell::new(Vec::new()) };
}

fn file() -> PathBuf { glib::user_config_dir().join("gaveta").join("pinned.toml") }

fn with<R>(f: impl FnOnce(&mut BTreeSet<String>) -> R) -> R {
    PINS.with(|p| {
        let mut p = p.borrow_mut();
        let set = p.get_or_insert_with(|| {
            let t: toml::Table = std::fs::read_to_string(file()).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
            t.get("paths").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
        });
        f(set)
    })
}

fn save(set: &BTreeSet<String>) {
    let mut t = toml::Table::new();
    t.insert("paths".into(), toml::Value::Array(set.iter().cloned().map(toml::Value::String).collect()));
    if let Some(d) = file().parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::write(file(), toml::to_string_pretty(&t).unwrap_or_default());
}

pub fn is_pinned(p: &Path) -> bool { with(|s| s.contains(p.to_string_lossy().as_ref())) }

pub fn all_pinned(paths: &[PathBuf]) -> bool { !paths.is_empty() && paths.iter().all(|p| is_pinned(p)) }

// Se todos já estão fixados, desafixa; senão fixa todos. Reordena as listas e atualiza o negrito.
pub fn toggle(paths: &[PathBuf]) {
    let unpin = all_pinned(paths);
    with(|s| {
        for p in paths {
            let k = p.to_string_lossy().into_owned();
            if unpin { s.remove(&k); } else { s.insert(k); }
        }
        save(s);
    });
    SORTERS.with(|v| {
        v.borrow_mut().retain(|w| w.upgrade().is_some());
        for s in v.borrow().iter().filter_map(|w| w.upgrade()) { s.changed(gtk::SorterChange::Different); }
    });
    crate::icon::refresh_pinned();
}

fn info_path(i: &gio::FileInfo) -> Option<PathBuf> {
    i.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path())
}

pub fn info_pinned(i: &gio::FileInfo) -> bool { info_path(i).map_or(false, |p| is_pinned(&p)) }

// Fixados primeiro (a ordem entre eles segue o resto da ordenação).
pub fn sorter() -> gtk::CustomSorter {
    let s = gtk::CustomSorter::new(|a, b| {
        let pin = |o: &glib::Object| o.downcast_ref::<gio::FileInfo>().map_or(false, info_pinned);
        pin(b).cmp(&pin(a)).into()
    });
    SORTERS.with(|v| v.borrow_mut().push(s.downgrade()));
    s
}

// Nome em negrito nos itens fixados.
pub fn style(label: &gtk::Label, info: &gio::FileInfo) {
    if info_pinned(info) { label.add_css_class("gv-pinned"); } else { label.remove_css_class("gv-pinned"); }
}
