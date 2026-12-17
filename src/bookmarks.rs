// Marcadores e Favoritos do Gaveta, compatíveis com Nemo/Cinnamon.
//  · Marcadores do Nemo: arquivo ~/.config/gtk-3.0/bookmarks (antigo: ~/.gtk-bookmarks), uma linha por item:
//    `uri` ou `uri Nome`.
//  · Favoritos do Cinnamon/Nemo (libxapp): GSettings `org.x.apps.favorites`, chave `list` (strv), cada
//    entrada `uri::tipo-mime`.
// Importar é sempre aditivo. A sincronização (opcional) grava as alterações do Gaveta de volta no Nemo.
use gtk::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct EntryItem {
    pub path: String,
    pub label: String,
    pub enabled: bool,
    #[serde(default)]
    pub category: String, // id da categoria da lateral; vazio = categoria padrão "Marcadores"
}

// Categoria própria da lateral (seção extra que guarda marcadores). Só existe no Gaveta.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Category {
    pub id: String,
    pub name: String,
}

// id da seção na lateral para uma categoria
pub fn section_id(cat: &str) -> String { if cat.is_empty() { "bookmarks".into() } else { format!("cat:{cat}") } }
pub fn category_of_section(section: &str) -> Option<&str> { section.strip_prefix("cat:") }

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct BookmarksData {
    pub sync_nemo: bool, // false por padrão
    pub bookmarks: Vec<EntryItem>,
    pub favorites: Vec<EntryItem>,
    pub sidebar_labels: std::collections::HashMap<String, String>,
    pub sidebar_hidden: Vec<String>, // caminhos de locais fixos ocultos (o item continua existindo, só não aparece)
    pub sidebar_hidden_sections: Vec<String>, // seções/categorias ocultas inteiras ("places", "network", "cat:<id>"…)
    pub sidebar_collapsed: Vec<String>,
    pub sidebar_sections: Vec<String>, // ordem das seções ("places", "bookmarks", "devices"); vazio = padrão
    pub sidebar_hues: std::collections::HashMap<String, f64>, // cor (rotação de matiz) de cada item da lateral
    pub sidebar_brights: std::collections::HashMap<String, f64>, // brilho (-100…100) de cada item da lateral                              // seções recolhidas: "places", "bookmarks", "devices"
    pub sidebar_order: std::collections::HashMap<String, Vec<String>>, // ordem manual dos locais/dispositivos por seção
    pub categories: Vec<Category>, // categorias criadas pelo usuário (seções "cat:<id>")
}

const XAPP_SCHEMA: &str = "org.x.apps.favorites";
const XAPP_KEY: &str = "list";

fn gaveta_data_file() -> PathBuf {
    glib::user_config_dir().join("gaveta").join("bookmarks.toml")
}

fn nemo_bookmarks_file() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0").join("bookmarks")
}

fn legacy_bookmarks_file() -> PathBuf {
    glib::home_dir().join(".gtk-bookmarks")
}

fn path_to_uri(p: &str) -> String {
    gio::File::for_path(Path::new(p)).uri().to_string()
}

fn base_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| "/".into())
}

// Só locais com caminho (inclui montagens gvfs em /run/user/...); smb://, sftp:// sem montagem ficam de fora.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let uri = uri.trim();
    if uri.is_empty() { return None; }
    if uri.starts_with('/') { return Some(PathBuf::from(uri)); }
    gio::File::for_uri(uri).path()
}

// ---------- Marcadores do Nemo ----------

pub fn read_nemo_bookmarks() -> Vec<EntryItem> {
    let file = if nemo_bookmarks_file().exists() { nemo_bookmarks_file() } else { legacy_bookmarks_file() };
    let Ok(txt) = fs::read_to_string(&file) else { return vec![] };
    let mut out: Vec<EntryItem> = vec![];
    for raw in txt.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let (uri, label) = match line.split_once(char::is_whitespace) {
            Some((u, l)) => (u, Some(l.trim()).filter(|l| !l.is_empty())),
            None => (line, None),
        };
        let Some(pb) = uri_to_path(uri) else { continue };
        let key = pb.to_string_lossy().into_owned();
        if out.iter().any(|i| i.path == key) { continue; }
        let label = label.map(str::to_string).unwrap_or_else(|| base_name(&pb));
        out.push(EntryItem { path: key, label, enabled: true, category: String::new() });
    }
    out
}

pub fn write_nemo_bookmarks(items: &[EntryItem]) {
    let f = nemo_bookmarks_file();
    if let Some(parent) = f.parent() { let _ = fs::create_dir_all(parent); }
    let mut lines = vec![];
    for it in items.iter().filter(|i| i.enabled) {
        let uri = path_to_uri(&it.path);
        let def = base_name(Path::new(&it.path));
        let label = it.label.trim();
        if !label.is_empty() && label != def && !label.contains('\n') { lines.push(format!("{uri} {label}")); } else { lines.push(uri); }
    }
    let mut text = lines.join("\n");
    if !text.is_empty() { text.push('\n'); }
    let _ = fs::write(f, text);
}

// ---------- Favoritos (libxapp, via GSettings) ----------

// Nunca criar gio::Settings de um esquema que pode não existir: aborta o programa.
fn xapp_settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(XAPP_SCHEMA, true)?;
    if !schema.has_key(XAPP_KEY) { return None; }
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

pub fn favorites_available() -> bool { xapp_settings().is_some() }

pub fn read_cinnamon_favorites() -> Vec<EntryItem> {
    let Some(s) = xapp_settings() else { return vec![] };
    let mut out: Vec<EntryItem> = vec![];
    for raw in s.strv(XAPP_KEY) {
        let uri = raw.as_str().splitn(2, "::").next().unwrap_or("");
        let Some(pb) = uri_to_path(uri) else { continue };
        let key = pb.to_string_lossy().into_owned();
        if out.iter().any(|i| i.path == key) { continue; }
        out.push(EntryItem { label: base_name(&pb), path: key, enabled: true, category: String::new() });
    }
    out
}

pub fn write_cinnamon_favorites(items: &[EntryItem]) {
    let Some(s) = xapp_settings() else { return };
    let entries: Vec<String> = items.iter().filter(|i| i.enabled).map(|i| {
        let f = gio::File::for_path(&i.path);
        let mime = f.query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).ok()
            .and_then(|inf| inf.content_type()).map(|c| c.to_string())
            .unwrap_or_else(|| if Path::new(&i.path).is_dir() { "inode/directory".into() } else { "application/octet-stream".into() });
        format!("{}::{}", f.uri(), mime)
    }).collect();
    let refs: Vec<&str> = entries.iter().map(String::as_str).collect();
    let _ = s.set_strv(XAPP_KEY, refs.as_slice());
    gio::Settings::sync();
}

fn merge_items(current: &mut Vec<EntryItem>, incoming: Vec<EntryItem>) -> usize {
    let existing: HashSet<String> = current.iter().map(|i| i.path.clone()).collect();
    let mut added = 0;
    for item in incoming {
        if !existing.contains(&item.path) { current.push(item); added += 1; }
    }
    added
}

impl BookmarksData {
    pub fn load() -> Self {
        fs::read_to_string(gaveta_data_file()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }


    fn save_own(&self) {
        let f = gaveta_data_file();
        if let Some(parent) = f.parent() { let _ = fs::create_dir_all(parent); }
        if let Ok(t) = toml::to_string_pretty(self) { let _ = fs::write(f, t); }
    }

    // Grava no disco do Gaveta e, com a sincronização ligada, empurra a lista para o Nemo/Cinnamon.
    pub fn save(&self) {
        self.save_own();
        if self.sync_nemo {
            write_nemo_bookmarks(&self.bookmarks);
            write_cinnamon_favorites(&self.favorites);
        }
    }

    // Importa (sem apagar nada) o que o Nemo/Cinnamon têm. Devolve (marcadores novos, favoritos novos).
    pub fn import_from_nemo(&mut self) -> (usize, usize) {
        let b = merge_items(&mut self.bookmarks, read_nemo_bookmarks());
        let f = merge_items(&mut self.favorites, read_cinnamon_favorites());
        let keys: HashSet<String> = self.bookmarks.iter().chain(self.favorites.iter()).map(|i| i.path.clone()).collect();
        self.sidebar_hidden.retain(|h| !keys.contains(h));
        self.save_own();
        (b, f)
    }

    // Ligar a sincronização primeiro importa (para não apagar o que já existe no Nemo) e depois grava.
    pub fn set_sync(&mut self, on: bool) {
        if on && !self.sync_nemo { self.import_from_nemo(); }
        self.sync_nemo = on;
        self.save();
    }

    pub fn add_bookmark(&mut self, path: &Path) -> bool {
        let key = path.to_string_lossy().into_owned();
        self.sidebar_hidden.retain(|h| *h != key);
        if self.bookmarks.iter().any(|b| b.path == key) { return false; }
        self.bookmarks.push(EntryItem { label: base_name(path), path: key, enabled: true, category: String::new() });
        self.save();
        true
    }

    // Renomeia o atalho. Marcadores guardam o nome neles mesmos (e vão para o Nemo); o resto (locais, favoritos,
    // dispositivos) usa um nome só de exibição do Gaveta.
    pub fn set_sidebar_label(&mut self, path: &Path, new_name: &str) {
        let key = path.to_string_lossy().into_owned();
        let name = new_name.trim();
        if let Some(b) = self.bookmarks.iter_mut().find(|b| b.path == key) {
            b.label = if name.is_empty() { base_name(path) } else { name.to_string() };
            self.sidebar_labels.remove(&key);
        } else if name.is_empty() {
            self.sidebar_labels.remove(&key);
        } else {
            self.sidebar_labels.insert(key, name.to_string());
        }
        self.save();
    }

    pub fn hide_sidebar_entry(&mut self, path: &Path) {
        let key = path.to_string_lossy().into_owned();
        let was_item = self.bookmarks.iter().any(|b| b.path == key) || self.favorites.iter().any(|f| f.path == key);
        self.bookmarks.retain(|b| b.path != key);
        self.favorites.retain(|f| f.path != key);
        self.sidebar_labels.remove(&key);
        // itens importados/adicionados simplesmente deixam de existir; só locais fixos precisam ficar "ocultos"
        if !was_item && !self.sidebar_hidden.contains(&key) { self.sidebar_hidden.push(key); }
        self.save();
    }

    // Ocultar/mostrar um item da lateral sem apagá-lo: marcador/favorito só desliga (`enabled`), local fixo
    // (inclusive a Rede e a Lixeira) entra/sai da lista de ocultos. Nada é removido, dá para voltar no editor.
    pub fn set_sidebar_item_visible(&mut self, path: &str, visible: bool) {
        let mut found = false;
        for it in self.bookmarks.iter_mut().chain(self.favorites.iter_mut()).filter(|i| i.path == path) {
            it.enabled = visible;
            found = true;
        }
        if !found {
            if visible { self.sidebar_hidden.retain(|h| h != path); }
            else if !self.sidebar_hidden.iter().any(|h| h == path) { self.sidebar_hidden.push(path.to_string()); }
        }
        self.save();
    }

    pub fn sidebar_item_visible(&self, path: &str) -> bool {
        if let Some(it) = self.bookmarks.iter().chain(self.favorites.iter()).find(|i| i.path == path) { return it.enabled; }
        !self.sidebar_hidden.iter().any(|h| h == path)
    }

    // Ocultar/mostrar uma seção ou categoria inteira: os itens ficam guardados, só somem da lateral.
    pub fn set_section_visible(&mut self, section: &str, visible: bool) {
        if visible { self.sidebar_hidden_sections.retain(|s| s != section); }
        else if !self.sidebar_hidden_sections.iter().any(|s| s == section) { self.sidebar_hidden_sections.push(section.to_string()); }
        self.save_own();
    }

    pub fn section_visible(&self, section: &str) -> bool {
        !self.sidebar_hidden_sections.iter().any(|s| s == section)
    }

    pub fn set_sidebar_tint(&mut self, path: &str, hue: f64, bright: f64) {
        if hue.abs() > 0.5 { self.sidebar_hues.insert(path.to_string(), hue); } else { self.sidebar_hues.remove(path); }
        if bright.abs() > 0.5 { self.sidebar_brights.insert(path.to_string(), bright); } else { self.sidebar_brights.remove(path); }
        self.save_own();
    }

    // Ordem atual das seções da lateral: a padrão (Locais, Marcadores, categorias, Dispositivos) ajustada pelo que o usuário arrastou.
    pub fn section_order(&self) -> Vec<String> {
        let mut base: Vec<String> = vec!["places".into(), "bookmarks".into()];
        base.extend(self.categories.iter().map(|c| section_id(&c.id)));
        base.push("devices".into());
        base.push("network".into());
        base.sort_by_key(|s| self.sidebar_sections.iter().position(|x| x == s).unwrap_or(usize::MAX));
        base
    }

    // Arrastar o cabeçalho de uma seção para antes/depois de outra.
    pub fn reorder_sections(&mut self, src: &str, dst: &str, after: bool) {
        if src == dst { return; }
        let mut cur = self.section_order();
        let Some(i) = cur.iter().position(|s| s == src) else { return };
        let item = cur.remove(i);
        let Some(j) = cur.iter().position(|s| s == dst) else { return };
        cur.insert(if after { j + 1 } else { j }, item);
        self.sidebar_sections = cur;
        self.save_own();
    }

    // ---------- categorias ----------

    pub fn category_name(&self, id: &str) -> String {
        self.categories.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default()
    }

    // Uma categoria que não existe mais (ou vazia) cai na categoria padrão.
    pub fn effective_category<'a>(&self, cat: &'a str) -> &'a str { if self.categories.iter().any(|c| c.id == cat) { cat } else { "" } }

    pub fn add_category(&mut self, name: &str) -> String {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let id = format!("{:x}", n);
        self.categories.push(Category { id: id.clone(), name: name.trim().to_string() });
        if !self.sidebar_sections.is_empty() {
            // logo depois da última seção que guarda marcadores
            let mut order = self.section_order();
            order.retain(|s| *s != section_id(&id));
            let at = order.iter().rposition(|s| s == "bookmarks" || category_of_section(s).is_some()).map_or(order.len(), |i| i + 1);
            order.insert(at, section_id(&id));
            self.sidebar_sections = order;
        }
        self.save_own();
        id
    }

    pub fn rename_category(&mut self, id: &str, name: &str) {
        if let Some(c) = self.categories.iter_mut().find(|c| c.id == id) { c.name = name.trim().to_string(); }
        self.save_own();
    }

    // Categoria "de cima" (a que fica acima na lateral e pode guardar marcadores); sem nenhuma, a padrão.
    fn category_above(&self, id: &str) -> String {
        let order = self.section_order();
        let Some(pos) = order.iter().position(|s| *s == section_id(id)) else { return String::new() };
        order[..pos].iter().rev().find_map(|s| if s == "bookmarks" { Some(String::new()) } else { category_of_section(s).map(str::to_string) }).unwrap_or_default()
    }

    // `with_items`: apaga também os marcadores da categoria; senão eles vão para a categoria de cima.
    pub fn remove_category(&mut self, id: &str, with_items: bool) {
        let target = self.category_above(id);
        if with_items { self.bookmarks.retain(|b| b.category != id); }
        else { for b in self.bookmarks.iter_mut().filter(|b| b.category == id) { b.category = target.clone(); } }
        self.categories.retain(|c| c.id != id);
        let sid = section_id(id);
        self.sidebar_sections.retain(|s| *s != sid);
        self.sidebar_collapsed.retain(|s| *s != sid);
        self.sidebar_hidden_sections.retain(|s| *s != sid);
        self.save();
    }

    // Move o marcador `idx` para a categoria `cat`, para antes de `before` (índice em `bookmarks`) ou para o fim.
    pub fn move_bookmark(&mut self, idx: usize, cat: &str, before: Option<usize>) {
        if idx >= self.bookmarks.len() { return; }
        let mut item = self.bookmarks.remove(idx);
        item.category = cat.to_string();
        let ins = match before { Some(b) => if b > idx { b - 1 } else { b }, None => self.bookmarks.len() };
        self.bookmarks.insert(ins.min(self.bookmarks.len()), item);
        self.save();
    }

    // Índice do marcador depois de mover para o topo/fim da categoria dele.
    pub fn bookmark_to_edge(&mut self, idx: usize, top: bool) -> usize {
        let Some(cat) = self.bookmarks.get(idx).map(|b| self.effective_category(&b.category).to_string()) else { return idx };
        let same = |b: &EntryItem| self.effective_category(&b.category) == cat;
        let positions: Vec<usize> = self.bookmarks.iter().enumerate().filter(|(_, b)| same(b)).map(|(i, _)| i).collect();
        let item = self.bookmarks.remove(idx);
        let positions: Vec<usize> = positions.into_iter().filter(|i| *i != idx).map(|i| if i > idx { i - 1 } else { i }).collect();
        let at = if top { positions.first().copied().unwrap_or(idx) } else { positions.last().map_or(idx, |l| l + 1) };
        let at = at.min(self.bookmarks.len());
        self.bookmarks.insert(at, item);
        self.save();
        at
    }

    pub fn toggle_collapsed(&mut self, section: &str) {
        if let Some(i) = self.sidebar_collapsed.iter().position(|s| s == section) { self.sidebar_collapsed.remove(i); }
        else { self.sidebar_collapsed.push(section.to_string()); }
        self.save_own(); // só preferência visual: não mexe no Nemo
    }

    // Arrastar e soltar na lateral. `shown` = caminhos da seção na ordem em que aparecem agora.
    // Marcadores e favoritos reordenam a própria lista (e vão para o Nemo, se a sincronização estiver ligada);
    // locais e dispositivos guardam só a ordem de exibição.
    pub fn reorder(&mut self, section: &str, shown: &[String], src: &str, dst: &str, after: bool) {
        if src == dst { return; }
        fn moved(v: &mut Vec<String>, src: &str, dst: &str, after: bool) {
            let Some(i) = v.iter().position(|p| p == src) else { return };
            let item = v.remove(i);
            let Some(j) = v.iter().position(|p| p == dst) else { v.insert(i.min(v.len()), item); return };
            v.insert(if after { j + 1 } else { j }, item);
        }
        match section {
            sec if sec == "bookmarks" || sec.starts_with("cat:") => {
                let mut keys: Vec<String> = self.bookmarks.iter().map(|b| b.path.clone()).collect();
                moved(&mut keys, src, dst, after);
                let mut old = std::mem::take(&mut self.bookmarks);
                self.bookmarks = keys.iter().filter_map(|k| old.iter().position(|b| &b.path == k).map(|i| old.remove(i))).collect();
                self.bookmarks.extend(old);
                self.save();
            }
            _ => {
                let mut order = shown.to_vec();
                moved(&mut order, src, dst, after);
                self.sidebar_order.insert(section.to_string(), order);
                self.save_own();
            }
        }
    }
}
