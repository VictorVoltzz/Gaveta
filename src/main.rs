mod bookmarks;
mod bmeditor;
mod menubar;
mod network;
mod actions;
mod thumbnailer;
mod thumbpool;
mod archive;
mod bulk;
mod categories;
mod copier;
mod corners;
mod huebin;
mod favorites;
mod fm1;
mod shortcuts;
mod sound;
mod foldercolors;
mod ctxmenu;
mod i18n;
mod icon;
mod filednd;
mod menu;
mod openwith;
mod menuprefs;
mod pins;
mod sorting;
mod plugins;
mod prefs_plugins;
mod panelmenu;
mod prefs_panel;
mod icons;
mod prefs;
mod reorder;
mod prefs_corners;
mod prefs_extra;
mod props;
mod settings;
mod search;
mod sidebar;
mod textstyle;
mod sidetree;
mod view;
pub(crate) mod window;

use gtk::{gio, glib, prelude::*};
use std::path::PathBuf;

// Abre o que foi pedido por fora (linha de comando, "Abrir com", outros programas): pasta = janela nela;
// arquivo = janela na pasta que o contém, com ele selecionado.
pub fn open_locations(app: &gtk::Application, files: &[gio::File]) {
    for f in files {
        let Some(p) = f.path() else { continue };
        if p.is_dir() {
            window::build(app, Some(&p.to_string_lossy()), vec![]);
        } else if let Some(parent) = p.parent() {
            window::build(app, Some(&parent.to_string_lossy()), vec![p.clone()]);
        }
    }
}

// Abre pastas com itens selecionados (agrupa os itens pela pasta onde estão).
pub fn show_items(app: &gtk::Application, files: &[gio::File]) {
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = vec![];
    for p in files.iter().filter_map(|f| f.path()) {
        let Some(parent) = p.parent().map(|d| d.to_path_buf()) else { continue };
        match groups.iter_mut().find(|(d, _)| *d == parent) {
            Some((_, v)) => v.push(p),
            None => groups.push((parent, vec![p])),
        }
    }
    for (dir, items) in groups { window::build(app, Some(&dir.to_string_lossy()), items); }
}

fn main() -> glib::ExitCode {
    // "--fm-dbus": iniciado só para atender o serviço D-Bus org.freedesktop.FileManager1 (sem abrir janela)
    let mut service = false;
    let args: Vec<String> = std::env::args().filter(|a| { if a == "--fm-dbus" { service = true; false } else { true } }).collect();
    // Classe da janela no X11. Igual ao app id e ao StartupWMClass, para o painel achar o .desktop.
    gtk::glib::set_prgname(Some("dev.VictorVoltzz.Gaveta"));
    gtk::glib::set_application_name("Gaveta");
    let app = gtk::Application::builder().application_id("dev.VictorVoltzz.Gaveta").flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    app.connect_startup(move |app| {
        if service { std::mem::forget(app.hold()); }
        fm1::own_name(app);
    });
    app.connect_shutdown(|_| plugins::shutdown_all());
    app.connect_activate(|app| window::build(app, None, vec![]));
    app.connect_open(|app, files, _| open_locations(app, files));
    app.run_with_args(&args)
}
