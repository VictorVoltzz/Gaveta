// Cor (matiz e brilho) de cada pasta, guardada em ~/.config/gaveta/colors.toml (antes só existia em memória).
use gtk::glib;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::HashMap, path::{Path, PathBuf}};

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq)]
pub struct Tint { pub hue: f32, pub bright: f32 }

#[derive(Serialize, Deserialize, Default)]
struct File { folders: HashMap<String, Tint> }

thread_local! { static STORE: RefCell<Option<HashMap<String, Tint>>> = const { RefCell::new(None) }; }

fn file() -> PathBuf { glib::user_config_dir().join("gaveta").join("colors.toml") }

fn with<R>(f: impl FnOnce(&mut HashMap<String, Tint>) -> R) -> R {
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        let map = s.get_or_insert_with(|| std::fs::read_to_string(file()).ok().and_then(|t| toml::from_str::<File>(&t).ok()).map(|f| f.folders).unwrap_or_default());
        f(map)
    })
}

pub fn get(p: &Path) -> Option<Tint> { with(|m| m.get(&*p.to_string_lossy()).copied()) }

// `None` (ou tudo zero) volta ao padrão do tema.
pub fn set(p: &Path, t: Option<Tint>) {
    with(|m| {
        let key = p.to_string_lossy().into_owned();
        match t { Some(t) if t.hue.abs() > 0.5 || t.bright.abs() > 0.5 => { m.insert(key, t); } _ => { m.remove(&key); } }
        let d = file();
        if let Some(parent) = d.parent() { let _ = std::fs::create_dir_all(parent); }
        if let Ok(txt) = toml::to_string_pretty(&File { folders: m.clone() }) { let _ = std::fs::write(d, txt); }
    });
}
