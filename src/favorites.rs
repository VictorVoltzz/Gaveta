// "Favoritos" como um local da lateral: uma pasta virtual cujos itens são atalhos (symlinks) para os favoritos
// (que podem ser pastas, arquivos, programas, textos...). Fica em ~/.cache/gaveta/favorites e é refeita a partir
// da lista salva; assim a pasta abre, seleciona e ordena com a mesma engine de qualquer outra.
use crate::bookmarks::BookmarksData;
use gtk::glib;
use std::{fs, os::unix::fs::symlink, path::{Path, PathBuf}};

pub fn dir() -> PathBuf { glib::user_cache_dir().join("gaveta").join("favorites") }

pub fn is_dir(p: &Path) -> bool { p == dir() }

// O item está dentro da pasta de favoritos (é um atalho, não o arquivo real)?
pub fn in_dir(p: &Path) -> bool { p.parent().map_or(false, |d| d == dir()) }

// Arquivo real para onde o atalho aponta.
pub fn real_target(p: &Path) -> Option<PathBuf> { if in_dir(p) { fs::read_link(p).ok() } else { None } }

// Refaz os atalhos conforme a lista de favoritos (ativos e que ainda existem).
pub fn sync() {
    let d = dir();
    if fs::create_dir_all(&d).is_err() { return; }
    let mut wanted: Vec<(String, PathBuf)> = vec![];
    for f in BookmarksData::load().favorites.iter().filter(|f| f.enabled) {
        let target = PathBuf::from(&f.path);
        if !target.exists() { continue; }
        let base = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "favorito".into());
        let mut name = base.clone();
        let mut n = 2;
        while wanted.iter().any(|(w, _)| *w == name) { name = format!("{base} ({n})"); n += 1; }
        wanted.push((name, target));
    }
    if let Ok(rd) = fs::read_dir(&d) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let keep = wanted.iter().any(|(w, t)| *w == name && fs::read_link(e.path()).ok().as_deref() == Some(t.as_path()));
            if !keep { let _ = fs::remove_file(e.path()); }
        }
    }
    for (name, target) in wanted {
        let link = d.join(&name);
        if fs::symlink_metadata(&link).is_err() { let _ = symlink(&target, &link); }
    }
}

// "Excluir" dentro de Favoritos tira o item da lista (nunca apaga o arquivo real).
pub fn remove_links(links: &[PathBuf]) {
    let targets: Vec<String> = links.iter().filter_map(|l| real_target(l)).map(|t| t.to_string_lossy().into_owned()).collect();
    if targets.is_empty() { return; }
    let mut bd = BookmarksData::load();
    bd.favorites.retain(|f| !targets.contains(&f.path));
    bd.save();
    sync();
}
