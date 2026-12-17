// "Rede" como um local da lateral, no estilo do Dolphin: uma pasta virtual (como os Favoritos) cujos itens
// são as entradas de rede — Bluetooth, dispositivos Apple/MTP, pastas compartilhadas (SMB), serviços de rede…
// Cada entrada é um arquivinho com o nome traduzido e o id dentro; abrir a entrada monta o endereço GVfs
// correspondente (smb://, dns-sd://, mtp://, afc://, obex://…) e navega para a pasta montada.
// Montagens de rede/dispositivo já ativas também aparecem aqui como atalhos (symlinks).
use gtk::{gio, glib, prelude::*};
use std::{fs, os::unix::fs::symlink, path::{Path, PathBuf}};

pub fn dir() -> PathBuf { glib::user_cache_dir().join("gaveta").join("network") }

pub fn is_dir(p: &Path) -> bool { p == dir() }

pub fn in_dir(p: &Path) -> bool { p.parent().map_or(false, |d| d == dir()) }

// (id, chave de tradução do nome, ícones candidatos)
pub const ENTRIES: [(&str, &str, &[&str]); 9] = [
    ("bluetooth", "net_bluetooth", &["bluetooth", "preferences-system-bluetooth"]),
    ("apple", "net_apple", &["phone-apple-iphone", "multimedia-player-apple-ipod-touch", "phone"]),
    ("mtp", "net_mtp", &["phone", "multimedia-player", "drive-removable-media"]),
    ("cameras", "net_cameras", &["camera-photo", "camera"]),
    ("smb", "net_smb", &["folder-remote", "network-server", "folder"]),
    ("services", "net_services", &["network-workgroup", "network-server"]),
    ("servers", "net_servers", &["network-server", "network-workgroup"]),
    ("accounts", "net_online_accounts", &["folder-remote", "network-server", "folder"]),
    ("connect", "mn_connect_server", &["network-server", "list-add", "folder-remote"]),
];

pub fn entry_icons(id: &str) -> Option<&'static [&'static str]> {
    ENTRIES.iter().find(|(i, _, _)| *i == id).map(|(_, _, icons)| *icons)
}

// Id da entrada a que este arquivo da pasta virtual corresponde (None para atalhos de montagens e o resto).
pub fn entry_id(p: &Path) -> Option<String> {
    if !in_dir(p) || fs::symlink_metadata(p).map_or(true, |m| m.file_type().is_symlink()) { return None; }
    let id = fs::read_to_string(p).ok()?;
    let id = id.trim();
    ENTRIES.iter().any(|(i, _, _)| *i == id).then(|| id.to_string())
}

// Refaz as entradas (nomes no idioma atual) e os atalhos das montagens de rede/dispositivo já ativas.
pub fn sync() {
    let d = dir();
    if fs::create_dir_all(&d).is_err() { return; }
    let mut wanted: Vec<(String, Option<String>, Option<PathBuf>)> = vec![]; // (nome, id da entrada, alvo do atalho)
    for (id, key, _) in ENTRIES {
        wanted.push((crate::i18n::tr(key), Some(id.to_string()), None));
    }
    for m in gio::VolumeMonitor::get().mounts() {
        if m.is_shadowed() { continue; }
        let root = m.root();
        let scheme = root.uri_scheme().map(|s| s.to_string()).unwrap_or_default();
        if scheme.is_empty() || scheme == "file" { continue; }
        let Some(p) = root.path() else { continue };
        let mut name = m.name().to_string();
        if name.is_empty() { continue; }
        let mut n = 2;
        while wanted.iter().any(|(w, _, _)| *w == name) { name = format!("{} ({n})", m.name()); n += 1; }
        wanted.push((name, None, Some(p)));
    }
    if let Ok(rd) = fs::read_dir(&d) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let keep = wanted.iter().any(|(w, id, target)| {
                *w == name && match (id, target) {
                    (Some(id), _) => fs::read_to_string(e.path()).map_or(false, |c| c.trim() == id),
                    (_, Some(t)) => fs::read_link(e.path()).ok().as_deref() == Some(t.as_path()),
                    _ => false,
                }
            });
            if !keep { let _ = fs::remove_file(e.path()); }
        }
    }
    for (name, id, target) in wanted {
        let f = d.join(&name);
        if fs::symlink_metadata(&f).is_ok() { continue; }
        match (id, target) {
            (Some(id), _) => { let _ = fs::write(&f, id); }
            (_, Some(t)) => { let _ = symlink(&t, &f); }
            _ => {}
        }
    }
}
