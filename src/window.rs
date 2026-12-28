// Janela principal da Gaveta, seguindo o mockup, com abas (GtkNotebook) e memória de exibição por pasta.
// Estado por aba: pasta, seleção, histórico, modo (grade/lista) e zoom. A barra (caminho, botões, status)
// sempre mostra a aba atual.
use crate::{sorting, actions, archive, openwith, bulk, copier, corners, favorites, search, sidetree, i18n, icons, menu, prefs, props, settings::{FolderView, FolderViews, Settings}, sidebar, view};
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::{Cell, RefCell}, path::{Path, PathBuf}, rc::{Rc, Weak}};

const CSS: &str = "\
.gv-area { border-radius: 10px; }\n.gv-area.gv-flat { border-radius: 0; }\ngridview.gv-shapedsel > child:selected, gridview.gv-shapedsel > child:selected:hover { background: none; }\nscale.gv-bright trough { background-image: linear-gradient(to right, #000000, #808080 50%, #ffffff); min-height: 10px; border-radius: 6px; border: 1px solid alpha(currentColor, 0.3); }\nscale.gv-bright trough highlight { background: none; border: none; min-height: 0; min-width: 0; margin: 0; }\n.gv-bg { margin: 0; padding: 0; min-width: 0; min-height: 0; }\n.gv-sel-on { background-color: #3584e4; background-color: @theme_selected_bg_color; }\n.gv-cut { opacity: 0.5; outline: 2px dashed alpha(currentColor, 0.8); outline-offset: -2px; border-radius: 8px; background-image: -gtk-icontheme('edit-cut-symbolic'); background-repeat: no-repeat; background-position: 4px 4px; background-size: 14px; }\n.gv-swatch { background-color: alpha(currentColor, 0.25); border-radius: 5px; }\n.gv-swatch.gv-flat { border-radius: 0; }
scale.gv-zoom { min-height: 18px; }
scale.gv-zoom trough { min-height: 16px; border: 1px solid transparent; background-clip: padding-box; border-radius: 9px; }
scale.gv-zoom trough highlight { border-radius: 8px; margin-right: 2px; }
scale.gv-zoom slider { min-width: 18px; min-height: 18px; margin: 0; border-radius: 9px; }
.gv-area scrollbar.vertical { margin: 8px 2px 8px 0; }
.gv-area scrollbar.horizontal { margin: 0 8px 2px 8px; }
.gv-crumb-current { font-weight: bold; }\nrow.gv-drop-before { box-shadow: inset 0 2px 0 0 alpha(currentColor, 0.7); }\nrow.gv-drop-after { box-shadow: inset 0 -2px 0 0 alpha(currentColor, 0.7); }\n.gv-drop-left { box-shadow: inset 2px 0 0 0 alpha(currentColor, 0.8); }\n.gv-drop-right { box-shadow: inset -2px 0 0 0 alpha(currentColor, 0.8); }\ngridview.gv-grid > child { margin: 4px; }\n.gv-drag-badge { background-color: #3584e4; color: white; border-radius: 999px; padding: 1px 8px; font-weight: bold; margin: 2px; }\n.gv-drop-hover { background-color: alpha(currentColor, 0.16); border-radius: 8px; }\n.gv-rubberbox { color: #3584e4; color: @theme_selected_bg_color; }\n.gv-cat-header { background-color: alpha(currentColor, 0.10); border-radius: 6px; margin: 4px 0 2px 0; }\n.gv-menutitle { padding: 2px 10px; min-height: 0; }\n.gv-menuitem { padding: 5px 8px; margin: 0; min-height: 0; border-radius: 6px; }\n.gv-menuitem:disabled { opacity: 0.45; }\n.gv-menuitem:hover, .gv-menuitem:focus-visible { background-color: alpha(currentColor, 0.10); }
.gv-paned > separator { background: none; border: none; box-shadow: none; min-width: 6px; min-height: 6px; }
.gv-crumb-forward { opacity: 0.6; }
window.gv-window *:focus, window.gv-window *:focus-within { outline-style: none; }
window.gv-window label { text-shadow: none; }
.gv-titlebar .title { font-weight: bold; }";

#[path = "window_actions.rs"]
mod wa;

struct Hist { stack: Vec<gio::File>, pos: usize, moving: bool }

struct Tab {
    page: gtk::Box,
    group: Weak<Group>,
    dir: gtk::DirectoryList,
    sel: gtk::MultiSelection,
    grid: gtk::GridView,
    compact_grid: gtk::GridView,
    stack: gtk::Stack,
    list: gtk::ColumnView,
    sbar: gtk::SearchBar,
    adv: Rc<search::AdvSearch>, // busca avançada (botão de pesquisar), como a do Nemo
    hist: RefCell<Hist>,
    list_view: Cell<bool>,
    compact: Cell<bool>,
    zoom: Cell<f64>,
    zoom_set: Cell<bool>, // o zoom foi alterado pelo usuário nesta pasta
    pending: RefCell<Vec<PathBuf>>,
    last_dir: RefCell<Option<PathBuf>>, // última pasta vista (a pesquisa rápida fecha quando ela muda)
    fresh: Cell<bool>,
    sctl: Rc<sorting::SortCtl>, // ordenação e agrupamento desta aba
    crumb_trail: RefCell<Option<PathBuf>>, // caminho mais fundo já visitado: voltar pelo breadcrumb não apaga o que estava à frente
    watch: RefCell<Option<gio::FileMonitor>>, // vigia própria da pasta (ver arm_watchdog)
    watch_src: RefCell<Option<glib::SourceId>>,
    watch_changed: RefCell<std::collections::HashSet<String>>,
}

struct Group {
    root: gtk::Box,
    label: gtk::Label,
    panes: RefCell<Vec<Rc<Tab>>>,
    active: Cell<usize>,
    paned: RefCell<Option<gtk::Paned>>,
}

struct Ui {
    win: gtk::ApplicationWindow,
    nb: gtk::Notebook,
    groups: RefCell<Vec<Rc<Group>>>,
    zoom: gtk::Adjustment,
    hue: gtk::Adjustment,
    acts: Rc<RefCell<Vec<actions::Action>>>,
    bc: gtk::Box,
    status: gtk::Label,
    b_mode: gtk::ToggleButton,
    b_compact: gtk::ToggleButton,
    b_search: gtk::ToggleButton,
    b_split: gtk::ToggleButton,
    folders: RefCell<FolderViews>,
    remember: Cell<bool>,
    applying: Cell<bool>,
    status_pending: Cell<bool>,
    show_hidden: Rc<Cell<bool>>,
    undo_stack: RefCell<Vec<UndoOp>>,
    redo_stack: RefCell<Vec<UndoOp>>,
    restoring: Cell<bool>, // restaurando a sessão: não regravar as abas pela metade
    title_label: Option<gtk::Label>, // título na barra própria (Cinnamon Wayland)
    prev_group: RefCell<Option<Weak<Group>>>, // aba anterior: fechar pelo X seleciona a aba antes, e é para cá que se volta
}

fn current_group(ui: &Ui) -> Option<Rc<Group>> {
    let page = ui.nb.nth_page(ui.nb.current_page())?;
    let g = ui.groups.borrow().iter().find(|g| g.root.upcast_ref::<gtk::Widget>() == &page).cloned();
    g
}

fn current(ui: &Ui) -> Option<Rc<Tab>> {
    let g = current_group(ui)?;
    let t = g.panes.borrow().get(g.active.get()).cloned();
    t
}

// A pesquisa rápida (digitar filtra) captura as teclas da janela inteira, então só UMA SearchBar pode
// ter a janela como alvo de captura: a do painel ativo da aba visível. Se cada aba nova registrasse a
// sua sem limpar as outras, quem recebesse a digitação seria a última aba criada, mesmo com outra na
// frente — e a caixa abriria escondida nela, parecendo que digitar não faz nada.
fn set_search_capture(ui: &Ui, active: Option<&Rc<Tab>>) {
    for g in ui.groups.borrow().iter() {
        for p in g.panes.borrow().iter() {
            let on = active.map_or(false, |t| Rc::ptr_eq(t, p));
            p.sbar.set_key_capture_widget(if on { Some(&ui.win) } else { None::<&gtk::ApplicationWindow> });
        }
    }
}

fn refresh_search_capture(ui: &Ui) {
    let cur = current(ui);
    set_search_capture(ui, cur.as_ref());
}

fn folder_name(p: &Path) -> String {
    if favorites::is_dir(p) { return i18n::tr("favorites"); }
    if crate::network::is_dir(p) { return i18n::tr("network"); }
    if p == glib::user_data_dir().join("Trash").join("files") { return i18n::tr("trash_bin"); }
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
}

fn apply_pending(t: &Tab) {
    let mut pend = t.pending.borrow_mut();
    if pend.is_empty() { return; }
    let found: Vec<(u32, PathBuf)> = (0..t.sel.n_items()).filter_map(|pos| {
        let i = t.sel.item(pos).and_downcast::<gio::FileInfo>()?;
        let p = i.attribute_object("standard::file").and_downcast::<gio::File>()?.path()?;
        pend.contains(&p).then_some((pos, p))
    }).collect();
    if found.is_empty() { return; }
    let first_batch = t.fresh.replace(false);
    if first_batch {
        t.sel.unselect_all();
        let pos = found[0].0;
        if t.list_view.get() { t.list.scroll_to(pos, None::<&gtk::ColumnViewColumn>, gtk::ListScrollFlags::NONE, None); }
        else { t.grid.scroll_to(pos, gtk::ListScrollFlags::NONE, None); }
    }
    for (pos, p) in found {
        t.sel.select_item(pos, false);
        pend.retain(|x| *x != p);
    }
}

fn reload(t: &Tab) {
    let Some(f) = t.dir.file() else { return };
    if f.path().map_or(false, |p| favorites::is_dir(&p)) { favorites::sync(); }
    if f.path().map_or(false, |p| crate::network::is_dir(&p)) { crate::network::sync(); }
    t.hist.borrow_mut().moving = true;
    t.dir.set_file(None::<&gio::File>);
    t.dir.set_file(Some(&f));
    t.hist.borrow_mut().moving = false;
}

// Vigia da pasta, além do monitor interno do DirectoryList: depois de uma rajada grande de
// mudanças (renomeação em massa) o monitor do DirectoryList já foi visto parar de entregar
// eventos — a vista congelava e só o F5 mostrava cópias novas e miniaturas atualizadas.
// Esta vigia só observa: coalesce os eventos (1,5 s de silêncio, tempo do DirectoryList assentar) e confere se o modelo
// reflete o disco; se não refletir, recarrega uma vez. No caminho normal não faz nada.
fn arm_watchdog(t: &Rc<Tab>) {
    if let Some(src) = t.watch_src.borrow_mut().take() { src.remove(); }
    t.watch_changed.borrow_mut().clear();
    let mon = t.dir.file().and_then(|f| f.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok());
    if let Some(m) = &mon {
        m.set_rate_limit(200);
        let weak = Rc::downgrade(t);
        m.connect_changed(move |_, file, other, _ev| {
            let Some(t) = weak.upgrade() else { return };
            for f in [Some(file), other].into_iter().flatten() {
                if let Some(n) = f.basename() { t.watch_changed.borrow_mut().insert(n.to_string_lossy().into_owned()); }
            }
            if let Some(src) = t.watch_src.borrow_mut().take() { src.remove(); }
            let weak2 = Rc::downgrade(&t);
            let id = glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
                if let Some(t) = weak2.upgrade() { watchdog_check(&t, 0); }
            });
            *t.watch_src.borrow_mut() = Some(id);
        });
    }
    *t.watch.borrow_mut() = mon;
}

fn watchdog_check(t: &Rc<Tab>, tries: u32) {
    *t.watch_src.borrow_mut() = None;
    let Some(path) = t.dir.file().and_then(|f| f.path()) else { return };
    if t.dir.is_loading() {
        // enumeração em andamento (ex.: o reload de religar o monitor): espera ela assentar;
        // se nunca assentar, recarrega mesmo assim depois de algumas tentativas
        if tries < 8 {
            let weak = Rc::downgrade(t);
            let id = glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
                if let Some(t) = weak.upgrade() { watchdog_check(&t, tries + 1); }
            });
            *t.watch_src.borrow_mut() = Some(id);
            return;
        }
    }
    let changed: Vec<String> = t.watch_changed.borrow_mut().drain().collect();
    if changed.is_empty() { return; }
    let disk: std::collections::HashSet<String> = std::fs::read_dir(&path)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let model: std::collections::HashMap<String, i64> = (0..t.dir.n_items()).filter_map(|i| {
        let info = t.dir.item(i).and_downcast::<gio::FileInfo>()?;
        Some((info.name().to_string_lossy().into_owned(), info.modification_date_time().map_or(0, |d| d.to_unix())))
    }).collect();
    let names_differ = disk.len() != model.len() || disk.iter().any(|n| !model.contains_key(n));
    // conteúdo editado por fora (imagem salva no editor): o nome é o mesmo, o mtime é que muda
    let stale_content = changed.iter().any(|n| {
        let (Some(&model_mtime), Ok(meta)) = (model.get(n), std::fs::metadata(path.join(n))) else { return false };
        let disk_mtime = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        disk_mtime > model_mtime
    });
    if names_differ || stale_content {
        // recarrega sem perder a seleção do usuário
        let sel = selected_paths(t);
        reload(t);
        if !sel.is_empty() { select_after(t, sel); }
    }
}

// Seleciona os itens recém-criados em toda aba/painel que esteja mostrando `dest` (soltar, colar, criar link…).
fn select_in_views_of(ui: &Ui, dest: &Path, paths: Vec<PathBuf>) {
    let tabs: Vec<Rc<Tab>> = ui.groups.borrow().iter().flat_map(|g| g.panes.borrow().clone()).collect();
    for t in tabs { if tab_path(&t).as_deref() == Some(dest) { select_after(&t, paths.clone()); } }
}

// Copiar/recortar: clipboard de arquivos do sistema, no formato que os outros gerenciadores
// entendem — `x-special/gnome-copied-files` (com copy/cut), `text/uri-list` e, para colar numa
// caixa de texto, os caminhos como texto, um por linha. É isso que faz colar funcionar em outra
// janela do Gaveta (que pode ser outro processo) e em outros programas; antes só havia um
// clipboard interno por janela e o texto dos caminhos. O estado interno é global ao processo e
// só serve de reserva e para o visual do recorte: ele só muda ao copiar/recortar de novo ou ao
// colar um recorte — excluir outro arquivo não desfaz o recorte.
thread_local! {
    static CLIP: RefCell<Option<(Vec<PathBuf>, bool)>> = const { RefCell::new(None) };
}
pub(crate) fn clip_get() -> Option<(Vec<PathBuf>, bool)> { CLIP.with(|c| c.borrow().clone()) }
fn clip_clear() {
    CLIP.with(|c| *c.borrow_mut() = None);
    crate::icon::set_cut_paths(vec![]);
}
// Há algo colável? (interno ou clipboard do sistema com arquivos, ex. copiado no Nemo)
pub(crate) fn clip_available() -> bool {
    clip_get().is_some() || gdk::Display::default().map_or(false, |d| {
        let f = d.clipboard().formats();
        f.contain_mime_type("x-special/gnome-copied-files") || f.contain_mime_type("text/uri-list")
    })
}
pub(crate) fn uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| gio::File::for_path(p).uri().to_string()).collect::<Vec<_>>().join("\r\n") + "\r\n"
}
fn parse_clip(mime: &str, data: &[u8]) -> Option<(Vec<PathBuf>, bool)> {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let cut = if mime == "x-special/gnome-copied-files" {
        match lines.next()? { "cut" => true, "copy" => false, _ => return None }
    } else { false };
    let paths: Vec<PathBuf> = lines.filter_map(|l| gio::File::for_uri(l).path()).collect();
    if paths.is_empty() { None } else { Some((paths, cut)) }
}
// Lê o clipboard do sistema (assíncrono) e entrega (caminhos, recorte?); sem arquivos lá,
// cai para o estado interno. Recorte colado é consumido por quem chama, via `clip_consumed`.
fn with_clip(cb: impl FnOnce(Option<(Vec<PathBuf>, bool)>) + 'static) {
    let Some(d) = gdk::Display::default() else { cb(clip_get()); return };
    let clipboard = d.clipboard();
    let f = clipboard.formats();
    if !f.contain_mime_type("x-special/gnome-copied-files") && !f.contain_mime_type("text/uri-list") {
        cb(clip_get());
        return;
    }
    glib::spawn_future_local(async move {
        let mut got = None;
        if let Ok((stream, mime)) = clipboard.read_future(&["x-special/gnome-copied-files", "text/uri-list"], glib::Priority::DEFAULT).await {
            let mut data = Vec::new();
            loop {
                match stream.read_bytes_future(65536, glib::Priority::DEFAULT).await {
                    Ok(b) if !b.is_empty() => data.extend_from_slice(&b),
                    _ => break,
                }
            }
            got = parse_clip(&mime, &data);
        }
        cb(got.or_else(clip_get));
    });
}
// Recorte colado: some do estado interno, do visual e do clipboard do sistema (não cola de novo).
fn clip_consumed() {
    clip_clear();
    if let Some(d) = gdk::Display::default() { let _ = d.clipboard().set_content(None::<&gdk::ContentProvider>); }
}

#[cfg(test)]
mod clip_tests {
    use super::parse_clip;
    use std::path::PathBuf;
    #[test]
    fn gnome_cut_and_copy() {
        let (paths, cut) = parse_clip("x-special/gnome-copied-files", b"cut\nfile:///tmp/a%20b.txt\nfile:///tmp/c\n").unwrap();
        assert!(cut);
        assert_eq!(paths, vec![PathBuf::from("/tmp/a b.txt"), PathBuf::from("/tmp/c")]);
        let (_, cut) = parse_clip("x-special/gnome-copied-files", b"copy\nfile:///tmp/c\n").unwrap();
        assert!(!cut);
    }
    #[test]
    fn uri_list_is_copy() {
        let (paths, cut) = parse_clip("text/uri-list", b"# comentario\r\nfile:///tmp/x\r\n").unwrap();
        assert!(!cut);
        assert_eq!(paths, vec![PathBuf::from("/tmp/x")]);
        assert!(parse_clip("text/uri-list", b"https://exemplo.com/a.png\r\n").is_none());
    }
}

fn set_clip(_ui: &Ui, paths: Vec<PathBuf>, cut: bool) {
    if paths.is_empty() { return; }
    crate::icon::set_cut_paths(if cut { paths.clone() } else { vec![] });
    if let Some(d) = gdk::Display::default() {
        let uris = uri_list(&paths);
        let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.replace("\r\n", "\n"));
        let text = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n");
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_bytes("x-special/gnome-copied-files", &glib::Bytes::from(gnome.as_bytes())),
            gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from(uris.as_bytes())),
            gdk::ContentProvider::for_bytes("text/plain;charset=utf-8", &glib::Bytes::from(text.as_bytes())),
        ]);
        let _ = d.clipboard().set_content(Some(&provider));
    }
    CLIP.with(|c| *c.borrow_mut() = Some((paths, cut)));
}

// ---------- desfazer / refazer ----------
// Pilhas por janela. Cada operação guarda pares origem→destino; desfazer executa o inverso e a operação
// vai para a pilha de refazer (e vice-versa). Operação nova limpa o refazer. Excluir de vez e esvaziar a
// lixeira não entram (não há como desfazer); substituir/mesclar num conflito também não é registrado,
// porque o destino antigo já se perdeu e "desfazer" destruiria o que ficou no lugar.
#[derive(Clone, Copy, PartialEq)]
enum UndoKind { Move, Copy, Rename, Trash, Created, Link, Download }

#[derive(Clone)]
struct UndoOp {
    kind: UndoKind,
    pairs: Vec<(PathBuf, PathBuf)>, // origem → destino (Created: modelo/origem, ou vazio, → criado)
    created_dir: bool,              // Created de pasta (refazer recria a pasta)
}

impl UndoOp {
    fn label(&self) -> String {
        let n = self.pairs.len().to_string();
        let key = match self.kind {
            UndoKind::Move => "undo_move",
            UndoKind::Copy => "undo_copy",
            UndoKind::Rename => "undo_rename",
            UndoKind::Trash => "undo_trash",
            UndoKind::Created => "undo_create",
            UndoKind::Link => "undo_link",
            UndoKind::Download => "undo_download",
        };
        i18n::trf(key, &[("n", &n)])
    }
}

fn record_undo(ui: &Ui, op: UndoOp) {
    if op.pairs.is_empty() { return; }
    let mut stack = ui.undo_stack.borrow_mut();
    stack.push(op);
    if stack.len() > 50 { stack.remove(0); }
    drop(stack);
    ui.redo_stack.borrow_mut().clear();
}

fn trash_files_dir() -> PathBuf { glib::user_data_dir().join("Trash").join("files") }

// Acha onde `src` foi parar na lixeira: o que apareceu em Trash/files desde `before`, conferindo o
// caminho original no .trashinfo correspondente.
fn find_trashed(src: &Path, before: &std::collections::HashSet<PathBuf>) -> Option<PathBuf> {
    let info_dir = glib::user_data_dir().join("Trash").join("info");
    let mut fallback = None;
    for e in std::fs::read_dir(trash_files_dir()).ok()?.flatten() {
        let p = e.path();
        if before.contains(&p) { continue; }
        if p.file_name() == src.file_name() { fallback = Some(p.clone()); }
        let info = info_dir.join(format!("{}.trashinfo", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        if let Ok(text) = std::fs::read_to_string(&info) {
            for line in text.lines() {
                if let Some(orig) = line.strip_prefix("Path=") {
                    let orig = glib::uri_unescape_string(orig.trim(), None::<&str>).map(|s| s.to_string()).unwrap_or_else(|| orig.trim().to_string());
                    if Path::new(&orig) == src { return Some(p); }
                }
            }
        }
    }
    fallback
}

fn trash_listing() -> std::collections::HashSet<PathBuf> {
    std::fs::read_dir(trash_files_dir()).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

// Move um item para `dest` (nome final), criando a pasta de destino se ela sumiu.
fn move_one(src: &Path, dest: &Path) -> Result<(), String> {
    if src.symlink_metadata().is_err() {
        return Err(i18n::trf("undo_missing", &[("path", &src.display().to_string())]));
    }
    if dest.symlink_metadata().is_ok() {
        return Err(i18n::trf("undo_exists", &[("path", &dest.display().to_string())]));
    }
    if let Some(parent) = dest.parent() { let _ = std::fs::create_dir_all(parent); }
    std::fs::rename(src, dest).or_else(|_| {
        // outro dispositivo: o GIO copia e apaga a origem
        gio::File::for_path(src).move_(&gio::File::for_path(dest), gio::FileCopyFlags::NONE, gio::Cancellable::NONE, None)
            .map_err(|e| e.to_string())
    }).map_err(|e: String| e)
}

fn trash_one(p: &Path) -> Result<PathBuf, String> {
    if p.symlink_metadata().is_err() {
        return Err(i18n::trf("undo_missing", &[("path", &p.display().to_string())]));
    }
    let before = trash_listing();
    gio::File::for_path(p).trash(gio::Cancellable::NONE).map_err(|e| e.to_string())?;
    Ok(find_trashed(p, &before).unwrap_or_else(|| trash_files_dir().join(p.file_name().unwrap_or_default())))
}

// Executa `op` no sentido pedido. Devolve (pares que deram certo, pares que falharam, caminhos
// resultantes, erros) ou, se nada deu certo, só a lista de erros. Quem chama põe os pares certos na
// outra pilha e devolve os falhos para a mesma, para tentar de novo depois de resolver o problema —
// sem isso, um desfazer parcial silencioso deixava a operação inteira na pilha de refazer, e o
// refazer tentava mover de novo inclusive o que nunca tinha sido desfeito.
fn apply_undo_op(op: &UndoOp, undo: bool) -> Result<(UndoOp, Option<UndoOp>, Vec<PathBuf>, Vec<String>), Vec<String>> {
    let mut out = op.clone();
    let mut result = vec![];
    let mut errors = vec![];
    let mut ok = vec![false; op.pairs.len()];
    match (op.kind, undo) {
        // mover/renomear: desfazer volta, refazer vai de novo. Duas fases (nome temporário na mesma
        // pasta, depois o destino), como a renomeação em lote: desfazer uma troca a→b, b→a ou uma
        // cadeia a→b, b→c em sequência direta esbarrava no "já existe" de cada destino.
        (UndoKind::Move | UndoKind::Rename, _) => {
            let pairs: Vec<(&PathBuf, &PathBuf)> = op.pairs.iter()
                .map(|(src, dst)| if undo { (dst, src) } else { (src, dst) }).collect();
            let froms: std::collections::HashSet<&Path> = pairs.iter().map(|(f, _)| f.as_path()).collect();
            let mut tmps: Vec<Option<PathBuf>> = vec![None; pairs.len()];
            for (i, (from, to)) in pairs.iter().enumerate() {
                if from == to { ok[i] = true; result.push((*to).clone()); continue; }
                if from.symlink_metadata().is_err() {
                    errors.push(i18n::trf("undo_missing", &[("path", &from.display().to_string())]));
                    continue;
                }
                // destino ocupado por algo de fora da operação: não pisa. Ocupado por outra origem
                // da operação é a troca/cadeia, e a fase temporária libera o nome.
                if to.symlink_metadata().is_ok() && !froms.contains(to.as_path()) {
                    errors.push(i18n::trf("undo_exists", &[("path", &to.display().to_string())]));
                    continue;
                }
                if pairs.iter().enumerate().any(|(j, (_, t))| j < i && t == to) {
                    errors.push(i18n::trf("undo_exists", &[("path", &to.display().to_string())]));
                    continue;
                }
                let parent = from.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let mut tmp = parent.join(format!(".gaveta-undo-{}-{i}", std::process::id()));
                let mut n = 0;
                while tmp.symlink_metadata().is_ok() {
                    n += 1;
                    tmp = parent.join(format!(".gaveta-undo-{}-{i}-{n}", std::process::id()));
                }
                match std::fs::rename(from, &tmp) {
                    Ok(()) => tmps[i] = Some(tmp),
                    Err(e) => errors.push(e.to_string()),
                }
            }
            for (i, (from, to)) in pairs.iter().enumerate() {
                let Some(tmp) = tmps[i].take() else { continue };
                match move_one(&tmp, to) {
                    Ok(()) => { ok[i] = true; result.push((*to).clone()); }
                    Err(e) => {
                        // devolve ao lugar de onde saiu, se ainda estiver livre
                        if from.symlink_metadata().is_err() { let _ = std::fs::rename(&tmp, from); }
                        errors.push(e);
                    }
                }
            }
        }
        // copiar/criar/link: desfazer manda o criado para a lixeira; refazer recria
        (UndoKind::Copy | UndoKind::Created | UndoKind::Link | UndoKind::Download, true) => {
            for (i, (_, dst)) in op.pairs.iter().enumerate() {
                match trash_one(dst) {
                    Ok(_) => { ok[i] = true; result.push(dst.clone()); }
                    Err(e) => errors.push(e),
                }
            }
        }
        (UndoKind::Copy, false) => {
            for (i, (src, dst)) in op.pairs.iter().enumerate() {
                if dst.symlink_metadata().is_ok() {
                    errors.push(i18n::trf("undo_exists", &[("path", &dst.display().to_string())]));
                    continue;
                }
                match wa::copy_tree_pub(src, dst) {
                    Ok(()) => { ok[i] = true; result.push(dst.clone()); }
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        (UndoKind::Created, false) => {
            for (i, (src, dst)) in op.pairs.iter().enumerate() {
                if dst.symlink_metadata().is_ok() {
                    errors.push(i18n::trf("undo_exists", &[("path", &dst.display().to_string())]));
                    continue;
                }
                let r = if op.created_dir {
                    std::fs::create_dir_all(dst)
                } else if src.as_os_str().is_empty() {
                    std::fs::write(dst, "")
                } else {
                    std::fs::copy(src, dst).map(|_| ())
                };
                match r {
                    Ok(()) => { ok[i] = true; result.push(dst.clone()); }
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        (UndoKind::Link, false) => {
            for (i, (src, dst)) in op.pairs.iter().enumerate() {
                match std::os::unix::fs::symlink(src, dst) {
                    Ok(()) => { ok[i] = true; result.push(dst.clone()); }
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        (UndoKind::Download, false) => {
            errors.push(i18n::tr("redo_failed"));
        }
        // lixeira: desfazer restaura, refazer manda de volta (o caminho na lixeira pode mudar)
        (UndoKind::Trash, true) => {
            for (i, (src, trashed)) in op.pairs.iter().enumerate() {
                match move_one(trashed, src) {
                    Ok(()) => {
                        ok[i] = true;
                        result.push(src.clone());
                        // limpa o .trashinfo correspondente
                        if let Some(name) = trashed.file_name() {
                            let info = glib::user_data_dir().join("Trash").join("info")
                                .join(format!("{}.trashinfo", name.to_string_lossy()));
                            let _ = std::fs::remove_file(info);
                        }
                    }
                    Err(e) => errors.push(e),
                }
            }
        }
        (UndoKind::Trash, false) => {
            for (i, (src, _)) in op.pairs.iter().enumerate() {
                match trash_one(src) {
                    Ok(trashed) => { ok[i] = true; out.pairs[i].1 = trashed; result.push(src.clone()); }
                    Err(e) => errors.push(e),
                }
            }
        }
    }
    if !ok.iter().any(|o| *o) { return Err(errors); }
    let failed_pairs: Vec<(PathBuf, PathBuf)> = op.pairs.iter().enumerate()
        .filter(|(i, _)| !ok[*i]).map(|(_, p)| p.clone()).collect();
    out.pairs = out.pairs.into_iter().enumerate()
        .filter(|(i, _)| ok[*i]).map(|(_, p)| p).collect();
    let failed = if failed_pairs.is_empty() { None } else {
        Some(UndoOp { kind: op.kind, pairs: failed_pairs, created_dir: op.created_dir })
    };
    Ok((out, failed, result, errors))
}

fn do_undo_redo(ui: &Rc<Ui>, undo: bool) {
    // com o foco num campo de texto, Ctrl+Z é do texto, não dos arquivos
    if let Some(f) = gtk::prelude::GtkWindowExt::focus(&ui.win) {
        if f.is::<gtk::Entry>() || f.is::<gtk::TextView>() || f.is::<gtk::SearchEntry>() { return; }
    }
    let op = if undo { ui.undo_stack.borrow_mut().pop() } else { ui.redo_stack.borrow_mut().pop() };
    let Some(op) = op else { return };
    if !undo && op.kind == UndoKind::Download {
        // refazer um download é baixar de novo (o desfazer mandou o arquivo para a lixeira)
        let uris: Vec<String> = op.pairs.iter().map(|(uri, _)| uri.to_string_lossy().into_owned()).collect();
        if let Some(dest) = op.pairs.first().and_then(|(_, dst)| dst.parent().map(|p| p.to_path_buf())) {
            download_recorded(ui, uris, dest, false);
        }
        return;
    }
    match apply_undo_op(&op, undo) {
        Ok((done_op, failed_op, result, errors)) => {
            if undo { ui.redo_stack.borrow_mut().push(done_op); } else { ui.undo_stack.borrow_mut().push(done_op); }
            if let Some(failed) = failed_op {
                // o que falhou continua nesta pilha, para tentar de novo; avisa em vez de calar
                if undo { ui.undo_stack.borrow_mut().push(failed); } else { ui.redo_stack.borrow_mut().push(failed); }
                movable_dialog(&ui.win, &i18n::tr(if undo { "undo" } else { "redo" }),
                    &i18n::tr(if undo { "undo_partial" } else { "redo_partial" }), &errors.join("\n"), None, None);
            }
            // seleciona o resultado onde ele estiver visível
            let mut by_parent: std::collections::HashMap<PathBuf, Vec<PathBuf>> = Default::default();
            for p in result {
                if let Some(parent) = p.parent() { by_parent.entry(parent.to_path_buf()).or_default().push(p); }
            }
            for (parent, paths) in by_parent { select_in_views_of(ui, &parent, paths); }
        }
        Err(errors) => {
            // nada deu certo: a operação volta para a pilha, para tentar de novo depois de resolver
            if undo { ui.undo_stack.borrow_mut().push(op); } else { ui.redo_stack.borrow_mut().push(op); }
            movable_dialog(&ui.win, &i18n::tr(if undo { "undo" } else { "redo" }),
                &i18n::tr(if undo { "undo_failed" } else { "redo_failed" }), &errors.join("\n"), None, None);
        }
    }
}

// Transferência pelo motor de cópia registrando o desfazer. Não registra se algum destino já existia
// (substituir/mesclar perde o destino antigo) nem o que foi pulado/cancelado.
fn transfer_recorded(ui: &Rc<Ui>, srcs: Vec<PathBuf>, dest: PathBuf, mv: bool, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    let pre_existing: std::collections::HashSet<PathBuf> = srcs.iter()
        .map(|s| dest.join(s.file_name().unwrap_or_default()))
        .filter(|d| d.symlink_metadata().is_ok()).collect();
    let prog = copier::spawn(srcs.clone(), dest.clone(), mv);
    let u = ui.clone();
    let wrapped: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(move |created: Vec<PathBuf>| {
        // casa origem→criado pelo nome; sobrando um de cada lado, casa os restantes na ordem
        // (cópia na mesma pasta ganha " (cópia N)" e o nome muda)
        let mut pairs: Vec<(PathBuf, PathBuf)> = vec![];
        let mut left_src: Vec<PathBuf> = vec![];
        let mut left_dst: Vec<PathBuf> = created.clone();
        for s in &srcs {
            if let Some(i) = left_dst.iter().position(|d| d.file_name() == s.file_name()) {
                pairs.push((s.clone(), left_dst.remove(i)));
            } else {
                left_src.push(s.clone());
            }
        }
        if left_src.len() == left_dst.len() {
            pairs.extend(left_src.into_iter().zip(left_dst));
        }
        pairs.retain(|(_, d)| !pre_existing.contains(d));
        record_undo(&u, UndoOp {
            kind: if mv { UndoKind::Move } else { UndoKind::Copy },
            pairs,
            created_dir: false,
        });
        on_done(created);
    });
    copier::show(ui.win.upcast_ref(), &if mv { i18n::tr("moving") } else { i18n::tr("copying") }, prog, wrapped);
}

// Baixa URIs soltas do navegador para `dest`, registrando o desfazer (pares URI → arquivo criado).
// `clear_redo` é falso quando quem chama é o próprio refazer, para não apagar o resto da pilha.
fn download_recorded(ui: &Rc<Ui>, uris: Vec<String>, dest: PathBuf, clear_redo: bool) {
    let prog = copier::spawn_download(uris, dest.clone());
    let (u, d, prog2) = (ui.clone(), dest, prog.clone());
    let on_done: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(move |created: Vec<PathBuf>| {
        let pairs: Vec<(PathBuf, PathBuf)> = prog2.downloaded.lock().unwrap().iter()
            .map(|(uri, path)| (PathBuf::from(uri), path.clone())).collect();
        if clear_redo {
            record_undo(&u, UndoOp { kind: UndoKind::Download, pairs, created_dir: false });
        } else if !pairs.is_empty() {
            let mut stack = u.undo_stack.borrow_mut();
            stack.push(UndoOp { kind: UndoKind::Download, pairs, created_dir: false });
            if stack.len() > 50 { stack.remove(0); }
        }
        select_in_views_of(&u, &d, created);
    });
    copier::show(ui.win.upcast_ref(), &i18n::tr("downloading"), prog, on_done);
}

// Cola o que foi copiado/recortado dentro de `dest` (pasta atual, ou a de um breadcrumb). Não cola uma
// pasta dentro dela mesma nem dentro de uma subpasta dela, e mover para onde já está não faz nada.
fn paste_into(ui: &Rc<Ui>, dest: PathBuf) {
    let ui = ui.clone();
    with_clip(move |clip| {
        let Some((srcs, cut)) = clip else { return };
        let srcs: Vec<PathBuf> = srcs.into_iter()
            .filter(|s| !(cut && s.parent() == Some(dest.as_path())) && !dest.starts_with(s))
            .collect();
        if srcs.is_empty() { return; }
        if cut { clip_consumed(); }
        let (u, d) = (ui.clone(), dest.clone());
        let on_done: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(move |paths| select_in_views_of(&u, &d, paths));
        transfer_recorded(&ui, srcs, dest, cut, on_done);
    });
}

// Como `paste_into`, mas cria links simbólicos em vez de copiar/mover.
fn paste_link_into(ui: &Rc<Ui>, dest: PathBuf) {
    let ui = ui.clone();
    with_clip(move |clip| {
        let Some((srcs, _)) = clip else { return };
        let srcs: Vec<PathBuf> = srcs.into_iter().filter(|s| !dest.starts_with(s)).collect();
        if srcs.is_empty() { return; }
        let made = wa::create_links(&srcs, &dest);
        if !made.is_empty() {
            record_undo(&ui, UndoOp { kind: UndoKind::Link, pairs: srcs.iter().cloned().zip(made.iter().cloned()).collect(), created_dir: false });
            select_in_views_of(&ui, &dest, made);
        }
    });
}

// Terminal padrão da sessão: nada de prioridade fixa por um ambiente (antes o "Executar no terminal"
// tentava primeiro o terminal configurado no Cinnamon, mesmo numa sessão XFCE/KDE/GNOME, e o "Abrir
// terminal aqui" tinha uma lista própria começando pelo Ptyxis). A ordem agora é: $TERMINAL, a
// configuração do ambiente da sessão atual (XDG_CURRENT_DESKTOP), xdg-terminal-exec,
// x-terminal-emulator (alternatives do Debian) e, só se nada disso existir, uma lista de conhecidos.
struct Terminal {
    prog: String,
    args: Vec<String>,          // argumentos fixos do comando (ex.: "flatpak run org.exemplo.Terminal")
    exec_arg: Option<String>,   // argumento que antecede o comando a executar ("-e", "-x", "--"…)
}

// Como cada terminal recebe um comando para executar, quando a configuração da sessão não diz.
fn exec_arg_for(prog: &str) -> Option<String> {
    let base = Path::new(prog).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| prog.to_string());
    match base.as_str() {
        // o comando vai direto, sem argumento
        "kitty" | "foot" | "wezterm" | "ghostty" | "contour" | "xdg-terminal-exec" => None,
        "gnome-terminal" | "ptyxis" => Some("--".into()),
        "xfce4-terminal" | "mate-terminal" => Some("-x".into()),
        _ => Some("-e".into()),
    }
}

fn split_cmd(cmd: &str) -> Option<(String, Vec<String>)> {
    let parts: Vec<String> = glib::shell_parse_argv(cmd)
        .map(|v| v.iter().map(|s| s.to_string_lossy().into_owned()).collect())
        .unwrap_or_else(|_| cmd.split_whitespace().map(str::to_string).collect());
    let (prog, args) = parts.split_first()?;
    Some((prog.clone(), args.to_vec()))
}

// Monta um Terminal a partir de um comando ("konsole", "flatpak run …"), se o programa existir.
// `exec_arg`: Some(arg) usa o arg da configuração; None deduz pelo nome do programa.
fn terminal_from_cmd(cmd: &str, exec_arg: Option<String>) -> Option<Terminal> {
    let (prog, args) = split_cmd(cmd.trim())?;
    let exists = if prog.contains('/') { Path::new(&prog).exists() } else { glib::find_program_in_path(&prog).is_some() };
    if !exists { return None; }
    let exec_arg = exec_arg.filter(|a| !a.is_empty()).map(Some).unwrap_or_else(|| exec_arg_for(&prog));
    Some(Terminal { prog, args, exec_arg })
}

// Cinnamon/GNOME/MATE guardam o terminal padrão em GSettings, nas chaves exec/exec-arg.
// O esquema só é consultado na sessão daquele ambiente, e só se ele existir (criar Settings de
// esquema ausente aborta o app).
fn gsettings_terminal(schema: &str) -> Option<Terminal> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    let st = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
    terminal_from_cmd(&st.string("exec"), Some(st.string("exec-arg").to_string()))
}

// Lê uma chave de um arquivo estilo INI (kdeglobals, helpers.rc, lxqt.conf…), numa seção ou solta.
fn ini_value(text: &str, section: Option<&str>, key: &str) -> Option<String> {
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') { cur = Some(line[1..line.len() - 1].to_string()); continue; }
        if section.is_some() && cur.as_deref() != section { continue; }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key && !v.trim().is_empty() { return Some(v.trim().to_string()); }
        }
    }
    None
}

fn ini_file_value(path: &Path, section: Option<&str>, key: &str) -> Option<String> {
    ini_value(&std::fs::read_to_string(path).ok()?, section, key)
}

// Terminal a partir do id de um .desktop ("org.kde.konsole.desktop", "xfce4-terminal"…).
fn terminal_from_desktop_id(id: &str) -> Option<Terminal> {
    let id = if id.ends_with(".desktop") { id.to_string() } else { format!("{id}.desktop") };
    let app = gio::DesktopAppInfo::new(&id)?;
    terminal_from_cmd(&app.executable().to_string_lossy(), None)
}

// KDE: [General] TerminalApplication no kdeglobals (comando, pode ser "flatpak run …");
// sem ele, o TerminalService é o id do .desktop do terminal padrão.
fn kde_terminal() -> Option<Terminal> {
    let path = glib::user_config_dir().join("kdeglobals");
    if let Some(cmd) = ini_file_value(&path, Some("General"), "TerminalApplication") {
        if let Some(t) = terminal_from_cmd(&cmd, None) { return Some(t); }
    }
    ini_file_value(&path, Some("General"), "TerminalService").and_then(|id| terminal_from_desktop_id(&id))
}

// XFCE: TerminalEmulator no helpers.rc é o nome do .desktop do terminal (ou "custom-TerminalEmulator",
// cujo comando fica em ~/.local/share/xfce4/helpers/custom-TerminalEmulator.desktop).
fn xfce_terminal() -> Option<Terminal> {
    let mut paths = vec![glib::user_config_dir().join("xfce4/helpers.rc")];
    for d in glib::system_config_dirs() { paths.push(d.join("xfce4/helpers.rc")); }
    let name = paths.iter().find_map(|p| ini_file_value(p, None, "TerminalEmulator"))?;
    if name.starts_with("custom-") {
        let helper = glib::user_data_dir().join(format!("xfce4/helpers/{name}.desktop"));
        let text = std::fs::read_to_string(&helper).ok()?;
        // "alacritty -e \"%s\"" diz como executar um comando; sem isso, usa o comando de abertura
        if let Some(with_param) = ini_value(&text, Some("Desktop Entry"), "X-XFCE-CommandsWithParameter") {
            let cmd = with_param.replace("\"%s\"", "").replace("%s", "");
            let (prog, mut args) = split_cmd(cmd.trim())?;
            let exec_arg = args.pop();
            if let Some(mut t) = terminal_from_cmd(&prog, exec_arg) { t.args = args; return Some(t); }
        }
        let cmd = ini_value(&text, Some("Desktop Entry"), "X-XFCE-Commands")?;
        return terminal_from_cmd(&cmd, None);
    }
    terminal_from_desktop_id(&name).or_else(|| terminal_from_cmd(&name, None))
}

// O terminal configurado no ambiente da sessão atual, e só nele.
fn session_desktop_terminal() -> Option<Terminal> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("XDG_SESSION_DESKTOP"))
        .unwrap_or_default()
        .to_lowercase();
    for name in desktop.split(':') {
        let t = match name {
            "cinnamon" | "x-cinnamon" => gsettings_terminal("org.cinnamon.desktop.default-applications.terminal"),
            "gnome" | "unity" | "pantheon" | "gnome-classic" | "gnome-flashback" => {
                gsettings_terminal("org.gnome.desktop.default-applications.terminal")
            }
            "mate" => gsettings_terminal("org.mate.applications-terminal"),
            "kde" | "plasma" => kde_terminal(),
            "xfce" => xfce_terminal(),
            "lxqt" => ini_file_value(&glib::user_config_dir().join("lxqt/lxqt.conf"), Some("General"), "terminal")
                .and_then(|cmd| terminal_from_cmd(&cmd, None)),
            _ => None,
        };
        if t.is_some() { return t; }
    }
    None
}

fn session_terminal() -> Option<Terminal> {
    if let Ok(cmd) = std::env::var("TERMINAL") {
        if let Some(t) = terminal_from_cmd(&cmd, None) { return Some(t); }
    }
    if let Some(t) = session_desktop_terminal() { return Some(t); }
    for prog in ["xdg-terminal-exec", "x-terminal-emulator"] {
        if let Some(t) = terminal_from_cmd(prog, None) { return Some(t); }
    }
    // Último recurso, sem nenhuma configuração de sessão: algum terminal conhecido que esteja instalado.
    for prog in ["gnome-terminal", "konsole", "xfce4-terminal", "mate-terminal", "ptyxis", "kgx", "alacritty", "kitty", "xterm"] {
        if let Some(t) = terminal_from_cmd(prog, None) { return Some(t); }
    }
    None
}

// Abre o terminal padrão da sessão dentro de `dir` (botão da barra, menu e breadcrumb).
fn open_terminal_in(dir: &Path) {
    if let Some(t) = session_terminal() {
        let _ = std::process::Command::new(&t.prog).args(&t.args).current_dir(dir).spawn();
    }
}

fn select_after(t: &Rc<Tab>, paths: Vec<PathBuf>) {
    *t.pending.borrow_mut() = paths;
    t.fresh.set(true);
    apply_pending(t);
    let t = t.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || t.pending.borrow_mut().clear());
}

// "Executar no terminal": abre o terminal padrão da sessão na pasta do arquivo e roda o arquivo; a janela
// espera Enter no fim para dar tempo de ler a saída.
fn run_in_terminal(p: &Path) {
    let Some(t) = session_terminal() else { return };
    let dir = p.parent().map(Path::to_path_buf).unwrap_or_else(glib::home_dir);
    let script = format!("\"$0\"; ec=$?; echo; printf '%s' \"{}\"; read _", i18n::tr("press_enter_close"));
    let mut cmd = std::process::Command::new(&t.prog);
    cmd.args(&t.args);
    if let Some(arg) = &t.exec_arg { cmd.arg(arg); }
    let _ = cmd.arg("sh").arg("-c").arg(script).arg(p).current_dir(dir).spawn();
}

// Arquivo de texto executável (script com bit de execução): a preferência decide executar, visualizar
// ou perguntar, como no Nemo. Binário executável e .desktop seguem a abertura normal.
fn is_exec_text(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    if p.extension().map_or(false, |e| e == "desktop") { return false; }
    let Ok(m) = std::fs::metadata(p) else { return false };
    if !m.is_file() || m.permissions().mode() & 0o111 == 0 { return false; }
    let ct = openwith::content_type_of(p);
    ct.starts_with("text/") || ct == "application/x-shellscript" || ct == "application/x-executable-script"
}

fn launch_default(p: &Path) {
    let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(p).uri(), gio::AppLaunchContext::NONE);
}

fn open_file_path(ui: &Rc<Ui>, p: PathBuf) {
    if !is_exec_text(&p) { launch_default(&p); return; }
    match Settings::load().exec_text_action.as_str() {
        "run" => run_in_terminal(&p),
        "view" => launch_default(&p),
        _ => {
            // perguntar: Executar / Visualizar / Cancelar
            let win = gtk::Window::builder().transient_for(&ui.win).modal(true)
                .title(i18n::tr("exec_text_title")).default_width(420).resizable(false).build();
            let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12)
                .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let h = gtk::Label::builder().label(i18n::trf("exec_text_q", &[("name", &name)])).xalign(0.0).wrap(true).build();
            h.add_css_class("heading");
            root.append(&h);
            let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
            let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
            let view = gtk::Button::with_label(&i18n::tr("exec_view"));
            let run = gtk::Button::with_label(&i18n::tr("exec_run"));
            run.add_css_class("suggested-action");
            { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
            { let (w, p) = (win.clone(), p.clone()); view.connect_clicked(move |_| { w.close(); launch_default(&p); }); }
            { let w = win.clone(); run.connect_clicked(move |_| { w.close(); run_in_terminal(&p); }); }
            btns.append(&cancel);
            btns.append(&view);
            btns.append(&run);
            root.append(&btns);
            win.set_child(Some(&root));
            win.present();
        }
    }
}

fn selected_paths(t: &Tab) -> Vec<PathBuf> {
    if t.adv.showing() { return t.adv.selected_paths(); }
    let bits = t.sel.selection();
    (0..bits.size() as u32)
        .filter_map(|n| t.sel.item(bits.nth(n)).and_downcast::<gio::FileInfo>())
        .filter_map(|i| i.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path()))
        .collect()
}

// Janela de diálogo movível e com título na titlebar.
fn movable_dialog(parent: &impl IsA<gtk::Window>, title: &str, heading: &str, detail: &str, confirm_label: Option<&str>, on_confirm: Option<Rc<dyn Fn()>>) {
    // aviso sonoro: confirmação de algo perigoso = som de alerta; só informando um problema = som de erro
    crate::sound::play(if confirm_label.is_some() { "dialog-warning" } else { "dialog-error" });
    let win = gtk::Window::builder()
        .transient_for(parent.as_ref())
        .title(title)
        .default_width(420)
        .resizable(true)
        .build();
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16)
        .build();
    let h = gtk::Label::builder().label(heading).xalign(0.0).wrap(true).build();
    h.add_css_class("heading");
    root.append(&h);
    if !detail.is_empty() {
        let d = gtk::Label::builder().label(detail).xalign(0.0).wrap(true).selectable(true).build();
        root.append(&d);
    }
    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    if let (Some(lbl), Some(cb)) = (confirm_label, on_confirm) {
        let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
        let ok = gtk::Button::with_label(lbl);
        ok.add_css_class("destructive-action");
        {
            let w = win.clone();
            cancel.connect_clicked(move |_| w.close());
        }
        {
            let w = win.clone();
            ok.connect_clicked(move |_| {
                w.close();
                cb();
            });
        }
        btns.append(&cancel);
        btns.append(&ok);
    } else {
        let close = gtk::Button::with_label(&i18n::tr("close"));
        let w = win.clone();
        close.connect_clicked(move |_| w.close());
        btns.append(&close);
    }
    root.append(&btns);
    win.set_child(Some(&root));


    win.present();
}

// Em Favoritos, "excluir" tira o item da lista de favoritos (o arquivo real nunca é tocado).
fn remove_from_favorites(t: &Rc<Tab>, paths: &[PathBuf]) -> bool {
    if !tab_path(t).map_or(false, |p| favorites::is_dir(&p)) { return false; }
    favorites::remove_links(paths);
    reload(t);
    true
}

fn trash_selected(ui: &Rc<Ui>) {
    let Some(t) = current(ui) else { return };
    let paths = selected_paths(&t);
    if paths.is_empty() || remove_from_favorites(&t, &paths) { return; }
    if Settings::load().confirm_trash {
        let msg = match paths.as_slice() {
            [p] => i18n::trf("trash_one", &[("name", &p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())]),
            _ => i18n::trf("trash_many", &[("n", &paths.len().to_string())]),
        };
        let u = ui.clone();
        movable_dialog(&ui.win, &i18n::tr("trash"), &msg, "", Some(&i18n::tr("trash")),
            Some(Rc::new(move || do_trash(&u, paths.clone()))));
        return;
    }
    do_trash(ui, paths);
}

fn do_trash(ui: &Rc<Ui>, paths: Vec<PathBuf>) {
    let mut failed = vec![];
    let mut pairs = vec![];
    for p in &paths {
        let before = trash_listing();
        if gio::File::for_path(p).trash(gio::Cancellable::NONE).is_err() {
            failed.push(p.clone());
        } else if let Some(trashed) = find_trashed(p, &before) {
            pairs.push((p.clone(), trashed));
        }
    }
    record_undo(ui, UndoOp { kind: UndoKind::Trash, pairs, created_dir: false });
    if let Some(t) = current(ui) { t.adv.refresh(); }
    if !failed.is_empty() {
        confirm_delete_always(ui, failed, &i18n::tr("trash_failed"));
    }
}

fn confirm_delete(ui: &Rc<Ui>, paths: Vec<PathBuf>, detail: &str) {
    // "Perguntar antes de esvaziar a Lixeira ou de excluir arquivos" desligado: exclui direto
    if !Settings::load().confirm_delete { delete_paths(ui, paths); return; }
    confirm_delete_always(ui, paths, detail);
}

fn confirm_delete_always(ui: &Rc<Ui>, paths: Vec<PathBuf>, detail: &str) {
    let msg = match paths.as_slice() {
        [p] => i18n::trf("delete_one", &[("name", &p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())]),
        _ => i18n::trf("delete_many", &[("n", &paths.len().to_string())]),
    };
    let u = ui.clone();
    movable_dialog(
        &ui.win,
        &i18n::tr("delete_forever"),
        &msg,
        detail,
        Some(&i18n::tr("delete")),
        Some(Rc::new(move || delete_paths(&u, paths.clone()))),
    );
}

fn delete_paths(ui: &Rc<Ui>, paths: Vec<PathBuf>) {
    let u = ui.clone();
    glib::spawn_future_local(async move {
        let res = gio::spawn_blocking(move || -> Result<(), String> {
            for p in &paths {
                let e = |e: std::io::Error| i18n::trf("path_error", &[("path", &p.display().to_string()), ("error", &e.to_string())]);
                let m = std::fs::symlink_metadata(p).map_err(e)?;
                (if m.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }).map_err(e)?;
            }
            Ok(())
        }).await;
        let err = match res { Ok(Ok(())) => None, Ok(Err(e)) => Some(e), Err(_) => Some(i18n::tr("internal_error")) };
        if let Some(e) = err {
            movable_dialog(&u.win, &i18n::tr("cannot_delete"), &i18n::tr("cannot_delete"), &e, None, None);
        }
    });
}

fn tab_path(t: &Tab) -> Option<PathBuf> { t.dir.file().and_then(|f| f.path()) }

fn navigate(ui: &Ui, f: &gio::File) {
    if f.path().map_or(false, |p| favorites::is_dir(&p)) { favorites::sync(); }
    if f.path().map_or(false, |p| crate::network::is_dir(&p)) { crate::network::sync(); }
    if let Some(t) = current(ui) { t.dir.set_file(Some(f)); }
}


// ---- Rede: abrir uma entrada da pasta virtual (monta o endereço GVfs e navega para a pasta montada) ----

fn mount_uri(ui: &Rc<Ui>, uri: &str, name: &str) {
    let file = gio::File::for_uri(uri);
    let op = gtk::MountOperation::new(Some(&ui.win));
    let (u, f, name) = (ui.clone(), file.clone(), name.to_string());
    file.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, move |res| {
        let ok = match &res { Ok(()) => true, Err(e) => e.matches(gio::IOErrorEnum::AlreadyMounted) };
        if ok {
            match f.path() {
                Some(p) => navigate(&u, &gio::File::for_path(p)),
                None => movable_dialog(&u.win, &name, &i18n::trf("net_open_failed", &[("name", &name)]), &i18n::tr("mn_connect_nopath"), None, None),
            }
        } else if let Err(e) = res {
            movable_dialog(&u.win, &name, &i18n::trf("net_open_failed", &[("name", &name)]), &e.to_string(), None, None);
        }
    });
}

enum NetChoice { Path(PathBuf), Uri(String), Volume(gio::Volume) }

// Dispositivos já conhecidos pelo sistema para estes esquemas (montados ou só conectados).
fn net_devices(schemes: &[&str]) -> Vec<(String, NetChoice)> {
    let mon = gio::VolumeMonitor::get();
    let mut out: Vec<(String, NetChoice)> = vec![];
    for m in mon.mounts() {
        if m.is_shadowed() { continue; }
        let scheme = m.root().uri_scheme().map(|s| s.to_string()).unwrap_or_default();
        if schemes.contains(&scheme.as_str()) {
            if let Some(p) = m.root().path() { out.push((m.name().to_string(), NetChoice::Path(p))); }
        }
    }
    for v in mon.volumes() {
        if v.get_mount().is_some() { continue; }
        let Some(root) = v.activation_root() else { continue };
        let scheme = root.uri_scheme().map(|s| s.to_string()).unwrap_or_default();
        if schemes.contains(&scheme.as_str()) { out.push((v.name().to_string(), NetChoice::Volume(v))); }
    }
    out
}

fn open_net_choice(ui: &Rc<Ui>, name: &str, choice: NetChoice) {
    match choice {
        NetChoice::Path(p) => navigate(ui, &gio::File::for_path(p)),
        NetChoice::Uri(uri) => mount_uri(ui, &uri, name),
        NetChoice::Volume(v) => {
            let op = gtk::MountOperation::new(Some(&ui.win));
            let (u, name) = (ui.clone(), name.to_string());
            v.clone().mount(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, move |res| {
                let ok = match &res { Ok(()) => true, Err(e) => e.matches(gio::IOErrorEnum::AlreadyMounted) };
                let path = if ok { v.get_mount().and_then(|m| m.root().path()) } else { None };
                match path {
                    Some(p) => navigate(&u, &gio::File::for_path(p)),
                    None => {
                        let detail = match &res { Err(e) => e.to_string(), Ok(()) => i18n::tr("mn_connect_nopath") };
                        movable_dialog(&u.win, &name, &i18n::trf("net_open_failed", &[("name", &name)]), &detail, None, None);
                    }
                }
            });
        }
    }
}

// Vários dispositivos: deixa o usuário escolher qual abrir.
fn choose_net_device(ui: &Rc<Ui>, title: &str, choices: Vec<(String, NetChoice)>) {
    let win = gtk::Window::builder().transient_for(&ui.win).modal(true).title(title).default_width(380).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    let h = gtk::Label::builder().label(i18n::tr("net_choose_device")).xalign(0.0).build();
    h.add_css_class("heading");
    root.append(&h);
    for (name, choice) in choices {
        let b = gtk::Button::with_label(&name);
        b.set_halign(gtk::Align::Fill);
        let (u, w, n) = (ui.clone(), win.clone(), name.clone());
        let choice = std::cell::RefCell::new(Some(choice));
        b.connect_clicked(move |_| {
            w.close();
            if let Some(c) = choice.borrow_mut().take() { open_net_choice(&u, &n, c); }
        });
        root.append(&b);
    }
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    cancel.set_halign(gtk::Align::End);
    { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
    root.append(&cancel);
    win.set_child(Some(&root));
    win.present();
}

fn open_net_devices(ui: &Rc<Ui>, name: &str, schemes: &[&str], none_key: &str) {
    let mut choices = net_devices(schemes);
    match choices.len() {
        0 => movable_dialog(&ui.win, name, name, &i18n::tr(none_key), None, None),
        1 => { let (n, c) = choices.remove(0); open_net_choice(ui, &n, c); }
        _ => choose_net_device(ui, name, choices),
    }
}

// Bluetooth: dispositivos pareados via bluetoothctl (o GVfs abre os arquivos por obex://<endereço>).
fn open_bluetooth(ui: &Rc<Ui>, name: &str) {
    let choices = net_devices(&["obex", "obexftp"]);
    if !choices.is_empty() {
        match choices.len() {
            1 => { let mut c = choices; let (n, ch) = c.remove(0); open_net_choice(ui, &n, ch); }
            _ => choose_net_device(ui, name, choices),
        }
        return;
    }
    let (u, name) = (ui.clone(), name.to_string());
    glib::spawn_future_local(async move {
        let paired = gio::spawn_blocking(|| {
            let out = std::process::Command::new("bluetoothctl").args(["devices", "Paired"]).output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut v: Vec<(String, String)> = vec![];
            for line in text.lines() {
                let mut parts = line.trim().splitn(3, ' ');
                if parts.next() != Some("Device") { continue; }
                if let (Some(mac), Some(dev_name)) = (parts.next(), parts.next()) {
                    if mac.len() == 17 && mac.chars().filter(|c| *c == ':').count() == 5 {
                        v.push((dev_name.trim().to_string(), format!("obex://{mac}/")));
                    }
                }
            }
            Some(v)
        }).await.ok().flatten().unwrap_or_default();
        if paired.is_empty() {
            // sem pareados: oferece abrir as configurações de Bluetooth do sistema, se houver
            let settings: Option<Vec<&str>> = [
                vec!["blueman-manager"],
                vec!["gnome-control-center", "bluetooth"],
                vec!["cinnamon-settings", "bluetooth"],
                vec!["systemsettings", "kcm_bluetooth"],
                vec!["systemsettings5", "kcm_bluetooth"],
            ].into_iter().find(|cmd| glib::find_program_in_path(cmd[0]).is_some());
            match settings {
                Some(cmd) => movable_dialog(&u.win, &name, &name, &i18n::tr("net_no_bluetooth"), Some(&i18n::tr("net_bluetooth_settings")),
                    Some(Rc::new(move || { let _ = std::process::Command::new(cmd[0]).args(&cmd[1..]).spawn(); }))),
                None => movable_dialog(&u.win, &name, &name, &i18n::tr("net_no_bluetooth"), None, None),
            }
            return;
        }
        let choices: Vec<(String, NetChoice)> = paired.into_iter().map(|(n, uri)| (n, NetChoice::Uri(uri))).collect();
        match choices.len() {
            1 => { let mut c = choices; let (n, ch) = c.remove(0); open_net_choice(&u, &n, ch); }
            _ => choose_net_device(&u, &name, choices),
        }
    });
}

fn open_network_entry(ui: &Rc<Ui>, id: &str) {
    let name = crate::network::ENTRIES.iter().find(|(i, _, _)| *i == id).map(|(_, k, _)| i18n::tr(k)).unwrap_or_else(|| i18n::tr("network"));
    match id {
        "smb" => mount_uri(ui, "smb:///", &name),
        "services" => mount_uri(ui, "dns-sd://local/", &name),
        "servers" => mount_uri(ui, "network:///", &name),
        "apple" => open_net_devices(ui, &name, &["afc"], "net_no_apple"),
        "mtp" => open_net_devices(ui, &name, &["mtp"], "net_no_mtp"),
        "cameras" => open_net_devices(ui, &name, &["gphoto2"], "net_no_cameras"),
        "accounts" => open_net_devices(ui, &name, &["google-drive", "davs", "dav"], "net_no_accounts"),
        "bluetooth" => open_bluetooth(ui, &name),
        "connect" => { let _ = gtk::prelude::WidgetExt::activate_action(&ui.win, "win.connect-server", None); }
        _ => {}
    }
}

fn go_hist(ui: &Ui, delta: isize) {
    let Some(t) = current(ui) else { return };
    let target = {
        let mut h = t.hist.borrow_mut();
        let np = h.pos as isize + delta;
        if np < 0 || np as usize >= h.stack.len() { return; }
        h.pos = np as usize;
        h.moving = true;
        h.stack[h.pos].clone()
    };
    t.dir.set_file(Some(&target));
    t.hist.borrow_mut().moving = false;
}

fn go_up(ui: &Ui) {
    if let Some(t) = current(ui) {
        if let Some(p) = t.dir.file().and_then(|f| f.parent()) { t.dir.set_file(Some(&p)); }
    }
}


fn is_image_file(p: &Path) -> bool {
    match p.extension().and_then(|e| e.to_str()).map(|s| s.to_lowercase()).as_deref() {
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "tif" | "tiff" | "avif") => true,
        _ => false,
    }
}

fn is_video_file(p: &Path) -> bool {
    match p.extension().and_then(|e| e.to_str()).map(|s| s.to_lowercase()).as_deref() {
        Some("mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "ogv" | "wmv" | "flv" | "ts") => true,
        _ => false,
    }
}

thread_local! {
    static PREVIEW_BOX: RefCell<Option<gtk::Box>> = RefCell::new(None);
    static PREVIEW_TICKET: Cell<u64> = Cell::new(0);
}

fn dim_caption(text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).wrap(true).selectable(true).build();
    l.add_css_class("dim-label");
    l
}

// Tipo, tamanho e data do arquivo, em linhas pequenas.
fn preview_info(path: &Path) -> Vec<String> {
    let mut v = vec![];
    let f = gio::File::for_path(path);
    if let Ok(i) = f.query_info("standard::type,standard::content-type,standard::size,time::modified", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
        if let Some(ct) = i.content_type() { v.push(gio::content_type_get_description(&ct).to_string()); }
        if i.file_type() != gio::FileType::Directory {
            v.push(glib::format_size_full(i.size().max(0) as u64, glib::FormatSizeFlags::IEC_UNITS).to_string());
        }
        if let Some(d) = i.modification_date_time() { v.push(i18n::format_date(Some(d))); }
    }
    v
}

fn update_preview_panel(preview_box: &gtk::Box, t: Option<&Rc<Tab>>) {
    while let Some(ch) = preview_box.first_child() { preview_box.remove(&ch); }
    let ticket = PREVIEW_TICKET.with(|c| { c.set(c.get() + 1); c.get() });
    let container = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
        .margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).vexpand(true).hexpand(true).build();
    let placeholder = |text: String| {
        let l = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).vexpand(true).hexpand(true).build();
        l.add_css_class("dim-label");
        l
    };
    let sel_paths = t.map(|t| selected_paths(t)).unwrap_or_default();
    match sel_paths.as_slice() {
        [] => container.append(&placeholder(i18n::tr("preview_stub"))),
        [_, _, ..] => container.append(&placeholder(i18n::trn("selected_summary", sel_paths.len() as u64))),
        [target] => {
            let title = gtk::Label::builder().label(&folder_name(target)).ellipsize(gtk::pango::EllipsizeMode::Middle)
                .xalign(0.0).build();
            title.add_css_class("heading");
            container.append(&title);
            let ext = target.extension().and_then(|e| e.to_str()).map(|s| s.to_lowercase()).unwrap_or_default();
            if target.is_file() && is_image_file(target) {
                let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).vexpand(true).hexpand(true).can_shrink(true).build();
                container.append(&pic);
                if let Some((_, w, h)) = gtk::gdk_pixbuf::Pixbuf::file_info(target) {
                    container.append(&dim_caption(&i18n::trf("dimensions_value", &[("w", &w.to_string()), ("h", &h.to_string())])));
                }
                let anim = if ext == "gif" { gtk::gdk_pixbuf::PixbufAnimation::from_file(target).ok().filter(|a| !a.is_static_image()) } else { None };
                if let Some(anim) = anim {
                    // GIF animado: avança os quadros com um temporizador que para quando o painel é trocado
                    let iter = anim.iter(None);
                    let weak = pic.downgrade();
                    fn step(iter: gtk::gdk_pixbuf::PixbufAnimationIter, weak: glib::WeakRef<gtk::Picture>, ticket: u64) {
                        let Some(pic) = weak.upgrade() else { return };
                        if PREVIEW_TICKET.with(|c| c.get()) != ticket { return; }
                        pic.set_paintable(Some(&gtk::gdk::Texture::for_pixbuf(&iter.pixbuf())));
                        let delay = iter.delay_time().map(|d| d.as_millis() as u64).unwrap_or(100).max(20);
                        glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
                            iter.advance(std::time::SystemTime::now());
                            step(iter, weak, ticket);
                        });
                    }
                    step(iter, weak, ticket);
                } else {
                    // decodifica em thread (redimensionada) e cria a textura na thread principal
                    let (path, weak) = (target.clone(), pic.downgrade());
                    glib::spawn_future_local(async move {
                        let res = gio::spawn_blocking(move || {
                            gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 900, 900, true).ok()
                                .map(|pb| (pb.read_pixel_bytes(), pb.width(), pb.height(), pb.rowstride() as usize, pb.has_alpha()))
                        }).await;
                        let Ok(Some((bytes, w, h, stride, alpha))) = res else { return };
                        let Some(pic) = weak.upgrade() else { return };
                        if PREVIEW_TICKET.with(|c| c.get()) != ticket { return; }
                        let fmt = if alpha { gtk::gdk::MemoryFormat::R8g8b8a8 } else { gtk::gdk::MemoryFormat::R8g8b8 };
                        pic.set_paintable(Some(&gtk::gdk::MemoryTexture::new(w, h, fmt, &bytes, stride)));
                    });
                }
            } else if target.is_file() && is_video_file(target) {
                let video = gtk::Video::for_filename(Some(target));
                video.set_vexpand(true);
                video.set_hexpand(true);
                video.set_autoplay(false);
                container.append(&video);
            } else {
                let icon = gtk::Image::from_gicon(&gio::File::for_path(target)
                    .query_info("standard::icon", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).ok()
                    .and_then(|i| i.icon()).unwrap_or_else(|| icons::themed(&["text-x-generic"], false).upcast()));
                icon.set_pixel_size(96);
                icon.set_vexpand(true);
                icon.set_valign(gtk::Align::Center);
                container.append(&icon);
            }
            for line in preview_info(target) { container.append(&dim_caption(&line)); }
        }
    }
    // Largura fixa: o conteúdo (imagem grande, nome longo, vídeo) não pode empurrar o painel nem a grade ao ser
    // carregado, senão as colunas dos ícones se refazem e tudo balança para o lado.
    let sw = gtk::ScrolledWindow::builder().child(&container).hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false).propagate_natural_height(false).min_content_width(320).hexpand(true).vexpand(true).build();
    preview_box.append(&sw);
}

fn refresh_preview_now(ui: &Rc<Ui>) {
    let pb = PREVIEW_BOX.with(|pb| pb.borrow().clone());
    if let Some(pbox) = pb {
        // painel oculto não gasta nada (nem decodifica, nem toca vídeo)
        if pbox.is_ancestor(&ui.win) && pbox.parent().map_or(false, |p| p.is_visible()) {
            update_preview_panel(&pbox, current(ui).as_ref());
        }
    }
}

fn schedule_status(ui: &Rc<Ui>) {
    if ui.status_pending.replace(true) { return; }
    let ui = ui.clone();
    glib::idle_add_local_once(move || {
        ui.status_pending.set(false);
        if let Some(t) = current(&ui) {
            ui.status.set_text(&status_text(if t.adv.showing() { &t.adv.sel } else { &t.sel }));
            refresh_preview_now(&ui);
        }
    });
}

// Tamanho padrão (unidade do slider) do tipo de visualização.
fn default_zoom(c: &Settings, list: bool, compact: bool) -> f64 {
    (if list { c.zoom_list } else if compact { c.zoom_compact } else { c.zoom_icons }).clamp(48.0, 192.0)
}

fn mode_name(t: &Tab) -> &'static str {
    if t.list_view.get() { "list" } else if t.compact.get() { "compact" } else { "grid" }
}

// Troca o tipo de visualização da aba; o zoom volta ao padrão do novo tipo (a menos que a pasta tenha um próprio).
fn set_view_mode(ui: &Rc<Ui>, t: &Rc<Tab>, list: bool, compact: bool) {
    t.list_view.set(list);
    t.compact.set(compact && !list);
    t.zoom.set(default_zoom(&Settings::load(), list, compact && !list));
    t.zoom_set.set(false);
    if current(ui).map_or(false, |c| Rc::ptr_eq(&c, t)) { sync_chrome(ui, t); }
    remember(ui, t);
}

thread_local! { static SAVE_FOLDERS: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) }; }

fn remember(ui: &Ui, t: &Tab) {
    if !ui.remember.get() { return; }
    if let Some(p) = tab_path(t) {
        ui.folders.borrow_mut().folders.insert(p.to_string_lossy().into_owned(), { let sp = t.sctl.spec.borrow(); FolderView { list_view: t.list_view.get(), compact: t.compact.get(), zoom: t.zoom_set.get().then(|| t.zoom.get()), sort: sp.role.clone(), desc: sp.desc, group: sp.group_key() } });
        // grava em disco (folders.toml) com um pequeno atraso: arrastar o controle de zoom gera muitas mudanças
        let snapshot = ui.folders.borrow().clone();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
            SAVE_FOLDERS.with(|s| s.borrow_mut().take());
            snapshot.save();
        });
        if let Some(old) = SAVE_FOLDERS.with(|s| s.borrow_mut().replace(id)) { old.remove(); }
    }
}

fn sync_chrome(ui: &Rc<Ui>, t: &Tab) {
    let split = t.group.upgrade().map_or(false, |g| g.panes.borrow().len() > 1);
    sorting::set_current(&t.sctl);
    ui.applying.set(true);
    t.stack.set_visible_child_name(mode_name(t));
    ui.b_mode.set_active(t.list_view.get());
    ui.b_compact.set_active(t.compact.get());
    if !split { ui.zoom.set_value(t.zoom.get()); }
    ui.b_search.set_active(t.adv.is_open());
    ui.b_split.set_active(split);
    ui.applying.set(false);
    if let Some(p) = tab_path(t) {
        crate::plugins::set_current_folder(Some(p.clone()));
        ui.win.set_title(Some(&if favorites::is_dir(&p) { i18n::tr("favorites") } else if crate::network::is_dir(&p) { i18n::tr("network") } else { p.to_string_lossy().into_owned() }));
        if let Some(l) = &ui.title_label { l.set_text(&ui.win.title().unwrap_or_default()); }
        // trilha do breadcrumb: mantém o caminho à frente ao voltar para um ancestral;
        // só reinicia quando a navegação sai da trilha (outra ramificação)
        let trail = {
            let mut tr = t.crumb_trail.borrow_mut();
            match &*tr {
                Some(deep) if p.starts_with(deep) => { *tr = Some(p.clone()); p.clone() }
                Some(deep) if deep.starts_with(&p) => deep.clone(),
                _ => { *tr = Some(p.clone()); p.clone() }
            }
        };
        let u = ui.clone();
        let go: Rc<dyn Fn(PathBuf)> = Rc::new(move |p| navigate(&u, &gio::File::for_path(p)));
        crumbs(ui, &ui.bc, &p, &trail, &go);
        if let Some(tree) = SIDE_TREE.with(|t| t.borrow().clone()) { tree.show_path(&p); }
    }
    schedule_status(ui);
}

fn dir_changed(ui: &Rc<Ui>, t: &Rc<Tab>) {
    t.adv.close(); // trocou de pasta: a busca avançada termina
    // a caixa de pesquisa rápida também: senão a pasta nova parece vazia/filtrada sem o usuário saber por quê
    let now = tab_path(t);
    crate::plugins::set_current_folder(now.clone());
    if *t.last_dir.borrow() != now {
        *t.last_dir.borrow_mut() = now;
        t.sbar.set_search_mode(false);
    }
    if let Some(f) = t.dir.file() {
        let mut h = t.hist.borrow_mut();
        if !h.moving {
            let p = h.pos;
            h.stack.truncate(p + 1);
            h.stack.push(f);
            h.pos = h.stack.len() - 1;
        }
    }
    if let (Some(g), Some(p)) = (t.group.upgrade(), tab_path(t)) {
        let is_active = g.panes.borrow().get(g.active.get()).map_or(true, |a| Rc::ptr_eq(a, t));
        if is_active { g.label.set_text(&folder_name(&p)); }
    }
    let cfg = Settings::load();
    ui.remember.set(cfg.remember_folder_views);
    let saved = if ui.remember.get() { tab_path(t).and_then(|p| ui.folders.borrow().folders.get(&*p.to_string_lossy()).cloned()) } else { None };
    if let Some(v) = &saved { t.list_view.set(v.list_view); t.compact.set(v.compact && !v.list_view); }
    {
        // ordenação/agrupamento da pasta (sem memória por pasta, volta ao padrão: nome, crescente, sem grupos)
        let spec = match &saved {
            Some(v) if !v.sort.is_empty() => sorting::Spec { role: v.sort.clone(), desc: v.desc, group: sorting::Spec::group_from_key(&v.group) },
            Some(v) => sorting::Spec { role: "text".into(), desc: v.desc, group: sorting::Spec::group_from_key(&v.group) },
            None => sorting::Spec::default(),
        };
        t.sctl.set_spec(spec);
    }
    // o zoom só é "da pasta" se foi alterado nela (e a memória por pasta estiver ligada); senão vale o padrão do tipo
    match saved.as_ref().and_then(|v| v.zoom) {
        Some(z) => { t.zoom.set(z.clamp(48.0, 192.0)); t.zoom_set.set(true); }
        None => { t.zoom.set(default_zoom(&cfg, t.list_view.get(), t.compact.get())); t.zoom_set.set(false); }
    }
    if current(ui).map_or(false, |c| Rc::ptr_eq(&c, t)) { sync_chrome(ui, t); }
    save_session(ui);
}

// Guarda as abas/painéis desta janela para "Restaurar as abas da última janela ao iniciar".
fn save_session(ui: &Ui) {
    if ui.restoring.get() { return; }
    let tabs: Vec<Vec<String>> = ui.groups.borrow().iter().map(|g| {
        g.panes.borrow().iter().filter_map(|t| tab_path(t)).map(|p| p.to_string_lossy().into_owned()).collect()
    }).filter(|v: &Vec<String>| !v.is_empty()).collect();
    if tabs.is_empty() { return; }
    let mut c = Settings::load();
    c.session_tabs = tabs;
    c.session_active = ui.nb.current_page().map(|i| i as usize).unwrap_or(0);
    c.save();
}

fn close_tab(ui: &Rc<Ui>, g: &Rc<Group>) {
    if ui.groups.borrow().len() <= 1 { ui.win.close(); return; }
    // fechar uma aba de fundo não pode tirar o usuário da aba atual: o clique no X
    // seleciona a aba antes de fechar, então o destino de volta é a aba anterior
    let stay = current_group(ui).filter(|c| !Rc::ptr_eq(c, g))
        .or_else(|| ui.prev_group.borrow().as_ref().and_then(|w| w.upgrade()).filter(|c| !Rc::ptr_eq(c, g)));
    // a aba que fecha não pode continuar capturando a digitação da que ficar na frente
    for p in g.panes.borrow().iter() { p.sbar.set_key_capture_widget(None::<&gtk::ApplicationWindow>); }
    if let Some(i) = ui.nb.page_num(&g.root) { ui.nb.remove_page(Some(i)); }
    ui.groups.borrow_mut().retain(|x| !Rc::ptr_eq(x, g));
    if let Some(c) = &stay {
        if let Some(i) = ui.nb.page_num(&c.root) { ui.nb.set_current_page(Some(i)); }
    }
    ui.nb.set_show_tabs(ui.groups.borrow().len() > 1);
    refresh_search_capture(ui);
    if let Some(c) = current(ui) { sync_chrome(ui, &c); }
    save_session(ui);
}

fn activate_pane(ui: &Rc<Ui>, g: &Rc<Group>, idx: usize) {
    g.active.set(idx);
    // limpa a captura de todas as abas/painéis, não só dos painéis desta aba
    refresh_search_capture(ui);
    if let Some(p) = g.panes.borrow().get(idx).and_then(|t| tab_path(t)) { g.label.set_text(&folder_name(&p)); }
    if let Some(t) = current(ui) { sync_chrome(ui, &t); }
}

fn toggle_split(ui: &Rc<Ui>) {
    let Some(g) = current_group(ui) else { return };
    let n = g.panes.borrow().len();
    if n == 1 {
        let first = g.panes.borrow()[0].clone();
        let path = tab_path(&first).unwrap_or_else(glib::home_dir);
        let second = new_pane(ui, &path.to_string_lossy(), &g);
        g.root.remove(&first.page);
        let paned = gtk::Paned::builder().start_child(&first.page).end_child(&second.page)
            .resize_start_child(true).resize_end_child(true).shrink_start_child(false).shrink_end_child(false)
            .wide_handle(true).hexpand(true).vexpand(true).build();
        paned.add_css_class("gv-paned");
        g.root.append(&paned);
        *g.paned.borrow_mut() = Some(paned.clone());
        g.panes.borrow_mut().push(second.clone());
        glib::idle_add_local_once(move || paned.set_position(paned.width() / 2));
        activate_pane(ui, &g, 1);
        dir_changed(ui, &second);
    } else {
        let keep = g.active.get().min(1);
        let kept = g.panes.borrow()[keep].clone();
        // o painel que sai da tela não pode continuar capturando a digitação (ele pode seguir vivo
        // por referências dos sinais mesmo fora da árvore de widgets)
        for p in g.panes.borrow().iter() {
            if !Rc::ptr_eq(p, &kept) { p.sbar.set_key_capture_widget(None::<&gtk::ApplicationWindow>); }
        }
        if let Some(paned) = g.paned.borrow_mut().take() {
            paned.set_start_child(None::<&gtk::Widget>);
            paned.set_end_child(None::<&gtk::Widget>);
            g.root.remove(&paned);
        }
        g.root.append(&kept.page);
        *g.panes.borrow_mut() = vec![kept];
        activate_pane(ui, &g, 0);
    }
}

fn new_pane(ui: &Rc<Ui>, path: &str, group: &Rc<Group>) -> Rc<Tab> {
    let dir = gtk::DirectoryList::new(Some(view::ATTRS), Some(&gio::File::for_path(path)));
    dir.set_monitored(true);
    let query = Rc::new(RefCell::new(String::new()));
    let show_hidden_f = ui.show_hidden.clone();
    let q = query.clone();
    let filter = gtk::CustomFilter::new(move |o| {
        let Some(i) = o.downcast_ref::<gio::FileInfo>() else { return false };
        let name = i.display_name();
        (show_hidden_f.get() || !name.starts_with('.')) && (q.borrow().is_empty() || name.to_lowercase().contains(q.borrow().as_str()))
    });
    let cfg0 = Settings::load();
    let sctl = sorting::SortCtl::new(cfg0.folders_first, cfg0.hidden_last);
    let filtered = gtk::FilterListModel::new(Some(dir.clone()), Some(filter.clone()));
    let sort_model = gtk::SortListModel::new(Some(filtered), Some(sctl.multi()));
    sctl.attach(&sort_model);
    let sel = gtk::MultiSelection::new(Some(sort_model));
    let list = gtk::ColumnView::new(None::<gtk::MultiSelection>);
    let name_col = view::name_column(&ui.zoom, &ui.hue, &sel, &ui.acts);
    list.append_column(&name_col);
    let (size_col, mod_col) = (view::size_column(), view::modified_column());
    list.append_column(&size_col);
    list.append_column(&mod_col);
    list.set_model(Some(&sel));
    list.set_header_factory(Some(&sctl.header_factory()));
    list.sort_by_column(Some(&name_col), gtk::SortType::Ascending);
    sctl.bind_list(&list, vec![(name_col.clone(), "text"), (size_col, "size"), (mod_col, "modificationtime")]);

    let grid = gtk::GridView::new(Some(sel.clone()), Some(view::grid_factory(&ui.zoom, &ui.hue, &sel, &ui.acts, &sctl)));
    grid.set_enable_rubberband(true);
    view::live_rubberband(&grid, &sel, None);
    grid.add_css_class("gv-grid");
    view::limit_columns(&grid, &ui.zoom, false);
    corners::register_grid(&grid);
    let open: Rc<dyn Fn(u32)> = {
        let (dir, sel, ui_w) = (dir.clone(), sel.clone(), Rc::downgrade(ui));
        Rc::new(move |pos| {
            if view::open_suppressed() { return; } // clique duplo no nome era para renomear
            let Some(info) = sel.item(pos).and_downcast::<gio::FileInfo>() else { return };
            let mut file = info.attribute_object("standard::file").and_downcast::<gio::File>();
            // na Rede o item é uma entrada (Bluetooth, SMB…): monta o endereço e navega para lá
            if let Some(id) = file.as_ref().and_then(|f| f.path()).and_then(|p| crate::network::entry_id(&p)) {
                if let Some(u) = ui_w.upgrade() { open_network_entry(&u, &id); }
                return;
            }
            // em Favoritos (e nos atalhos de montagem da Rede) o item é um atalho: abre o arquivo/pasta real
            if let Some(real) = file.as_ref().and_then(|f| f.path()).and_then(|p| favorites::real_target(&p).or_else(|| if crate::network::in_dir(&p) { std::fs::read_link(&p).ok() } else { None })) { file = Some(gio::File::for_path(real)); }
            let is_dir = info.file_type() == gio::FileType::Directory || file.as_ref().and_then(|f| f.path()).map_or(false, |p| p.is_dir());
            if !is_dir {
                if let (Some(u), Some(p)) = (ui_w.upgrade(), file.as_ref().and_then(|f| f.path())) {
                    open_file_path(&u, p);
                } else if let Some(f) = file {
                    let _ = gio::AppInfo::launch_default_for_uri(&f.uri(), gio::AppLaunchContext::NONE);
                }
                return;
            }
            if let Some(f) = file {
                // "Abrir cada pasta em sua própria janela"
                if Settings::load().open_folder_new_window {
                    if let (Some(u), Some(p)) = (ui_w.upgrade(), f.path()) {
                        if let Some(app) = u.win.application() { build(&app, Some(&p.to_string_lossy()), vec![]); return; }
                    }
                }
                dir.set_file(Some(&f));
            }
        })
    };
    let o = open.clone();
    grid.connect_activate(move |_, pos| o(pos));
    let o_list = open.clone();
    list.connect_activate(move |_, pos| o_list(pos));
    view::unselect_on_empty(&grid, &sel);
    view::install_empty_context_menu(&grid);
    list.set_enable_rubberband(true);
    let list_box = gtk::DrawingArea::new();
    list_box.set_can_target(false);
    list_box.set_hexpand(true);
    list_box.set_vexpand(true);
    list_box.set_halign(gtk::Align::Fill);
    list_box.set_valign(gtk::Align::Fill);
    list_box.add_css_class("gv-rubberbox");
    view::live_rubberband(&list, &sel, Some(&list_box));
    view::unselect_on_empty(&list, &sel);
    let stack = gtk::Stack::builder().vexpand(true).build();
    stack.add_css_class("gv-t-icons");
    stack.add_named(&view::scrolled(&grid), Some("grid"));
    let compact_grid = gtk::GridView::new(Some(sel.clone()), Some(view::compact_factory(&ui.zoom, &ui.hue, &sel, &ui.acts, &sctl)));
    compact_grid.set_enable_rubberband(true);
    view::live_rubberband(&compact_grid, &sel, None);
    compact_grid.add_css_class("gv-grid");
    view::limit_columns(&compact_grid, &ui.zoom, true);
    corners::register_grid(&compact_grid);
    view::unselect_on_empty(&compact_grid, &sel);
    view::install_empty_context_menu(&compact_grid);
    let o_compact = open.clone();
    compact_grid.connect_activate(move |_, pos| o_compact(pos));
    // clique simples para abrir e clique duplo no branco para ir à pasta principal (preferências)
    for w in [grid.upcast_ref::<gtk::Widget>(), list.upcast_ref(), compact_grid.upcast_ref()] {
        let (open, dir, weak) = (open.clone(), dir.clone(), w.downgrade());
        let press_at = Rc::new(Cell::new((0.0f64, 0.0f64)));
        let g = gtk::GestureClick::builder().button(1).propagation_phase(gtk::PropagationPhase::Capture).build();
        { let pa = press_at.clone(); g.connect_pressed(move |_, _, x, y| pa.set((x, y))); }
        g.connect_released(move |gest, n, x, y| {
            let Some(w) = weak.upgrade() else { return };
            let cfg = Settings::load();
            let (px, py) = press_at.get();
            if (x - px).abs() > 6.0 || (y - py).abs() > 6.0 { return; } // foi arrasto (rubberband/arquivo), não clique
            let picked = w.pick(x, y, gtk::PickFlags::DEFAULT);
            let icon = picked.as_ref().and_then(|p| {
                let mut cur: Option<gtk::Widget> = Some(p.clone());
                while let Some(c) = cur {
                    if let Ok(i) = c.clone().downcast::<crate::icon::FileIcon>() { return Some(i); }
                    cur = c.parent();
                }
                None
            });
            if n == 2 && cfg.double_click_blank_home && icon.is_none() {
                dir.set_file(Some(&gio::File::for_path(glib::home_dir())));
                return;
            }
            if n == 1 && cfg.single_click_open {
                // com Ctrl/Shift o clique é seleção múltipla, não abertura
                let mods = gest.current_event_state();
                if mods.contains(gdk::ModifierType::CONTROL_MASK) || mods.contains(gdk::ModifierType::SHIFT_MASK) { return; }
                if let Some(i) = icon {
                    let pos = i.pos();
                    // espera o clique terminar de selecionar antes de abrir
                    let open = open.clone();
                    glib::idle_add_local_once(move || open(pos));
                }
            }
        });
        w.add_controller(g);
    }
    let list_overlay = gtk::Overlay::new();
    list_overlay.set_child(Some(&view::scrolled(&list)));
    list_overlay.add_overlay(&list_box);
    stack.add_named(&list_overlay, Some("list"));
    stack.add_named(&view::scrolled(&compact_grid), Some("compact"));
    sctl.bind_grids(vec![grid.clone(), compact_grid.clone()], &sel);

    let sbar = gtk::SearchBar::new();
    sbar.set_show_close_button(true);
    let sentry = gtk::SearchEntry::new();
    crate::shortcuts::suspend_while_focused(&sentry);
    sbar.set_child(Some(&sentry));
    sbar.connect_entry(&sentry);
    {
        let (f, sb) = (filter.clone(), sbar.clone());
        sentry.connect_search_changed(move |e| {
            *query.borrow_mut() = e.text().to_lowercase();
            f.changed(gtk::FilterChange::Different);
            // apagou tudo: a caixa some sozinha (Esc ou o botão de fechar também a fecham)
            if e.text().is_empty() { sb.set_search_mode(false); }
        });
        // digitar direto na janela abre só este filtro simples por nome; a busca avançada é a do botão de pesquisar
        let se = sentry.clone();
        sbar.connect_notify_local(Some("search-mode-enabled"), move |b, _| {
            if !b.property::<bool>("search-mode-enabled") { se.set_text(""); }
        });
    }
    // busca avançada: precisa da aba (para pasta atual e modo de exibição), que só existe depois de criada
    let tab_cell: Rc<RefCell<Weak<Tab>>> = Rc::new(RefCell::new(Weak::new()));
    { let tc = tab_cell.clone(); crate::filednd::install_target(&stack, Rc::new(move || tc.borrow().upgrade().and_then(|t| tab_path(&t))), false); }
    let adv = {
        let (tc1, tc2, u1, u2) = (tab_cell.clone(), tab_cell.clone(), ui.clone(), ui.clone());
        search::AdvSearch::new(
            &stack,
            Rc::new(move || tc1.borrow().upgrade().and_then(|t| tab_path(&t))),
            ui.show_hidden.clone(),
            Rc::new(move || tc2.borrow().upgrade().map_or("grid", |t| mode_name(&t)).to_string()),
            Rc::new(move |p: PathBuf, reveal: bool| {
                if reveal {
                    // "Abrir pasta que contém": vai até a pasta e seleciona o arquivo
                    u1.b_search.set_active(false);
                    if let Some(parent) = p.parent() {
                        navigate(&u1, &gio::File::for_path(parent));
                        if let Some(t) = current(&u1) { *t.pending.borrow_mut() = vec![p]; t.fresh.set(true); }
                    }
                } else if p.is_dir() {
                    u1.b_search.set_active(false);
                    navigate(&u1, &gio::File::for_path(&p));
                } else {
                    let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&p).uri(), gio::AppLaunchContext::NONE);
                }
            }),
            Rc::new(move || u2.b_search.set_active(false)),
            ui.zoom.clone(),
            ui.hue.clone(),
        )
    };
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).vexpand(true).build();
    page.add_css_class("gv-area");
    page.add_css_class("view");
    page.set_overflow(gtk::Overflow::Hidden);
    page.append(&sbar);
    page.append(&adv.bar);
    page.append(&stack);

    let tab = Rc::new(Tab {
        page, group: Rc::downgrade(group), dir: dir.clone(), sel: sel.clone(), grid, compact_grid, list, stack, sbar, adv,
        hist: RefCell::new(Hist { stack: vec![], pos: 0, moving: false }),
        list_view: Cell::new(ui.b_mode.is_active()),
        compact: Cell::new(ui.b_compact.is_active() && !ui.b_mode.is_active()),
        zoom: Cell::new(ui.zoom.value()),
        zoom_set: Cell::new(false),
        pending: RefCell::new(vec![]), last_dir: RefCell::new(None), fresh: Cell::new(false), sctl: sctl.clone(), crumb_trail: RefCell::new(None),
        watch: RefCell::new(None), watch_src: RefCell::new(None), watch_changed: RefCell::new(Default::default()),
    });
    {
        // mudou a ordenação/agrupamento (menu ou cabeçalho da lista): lembra por pasta
        let (u, t) = (ui.clone(), Rc::downgrade(&tab));
        *sctl.on_user_change.borrow_mut() = Some(Rc::new(move || { if let Some(t) = t.upgrade() { remember(&u, &t); } }));
    }
    *tab_cell.borrow_mut() = Rc::downgrade(&tab);
    tab.stack.set_visible_child_name(mode_name(&tab));
    { let (u, t) = (ui.clone(), tab.clone()); dir.connect_file_notify(move |_| { dir_changed(&u, &t); arm_watchdog(&t); }); }
    arm_watchdog(&tab);
    { let u = ui.clone(); sel.connect_selection_changed(move |_, _, _| schedule_status(&u)); }
    { let u = ui.clone(); tab.adv.sel.connect_selection_changed(move |_, _, _| schedule_status(&u)); }
    {
        let (u, t) = (ui.clone(), Rc::downgrade(&tab));
        sel.connect_items_changed(move |_, _, _, _| {
            schedule_status(&u);
            if let Some(t) = t.upgrade() { apply_pending(&t); }
        });
    }
    {
        let (u, g, t) = (ui.clone(), Rc::downgrade(group), Rc::downgrade(&tab));
        let click = gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        click.connect_pressed(move |_, _, _, _| {
            let (Some(g), Some(t)) = (g.upgrade(), t.upgrade()) else { return };
            let idx = g.panes.borrow().iter().position(|p| Rc::ptr_eq(p, &t));
            if let Some(i) = idx { if g.active.get() != i { activate_pane(&u, &g, i); } }
        });
        tab.page.add_controller(click);
    }
    tab
}

fn new_tab(ui: &Rc<Ui>, path: &str, focus: bool) {
    let label = gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::End).width_chars(10).max_width_chars(20).build();
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.add_css_class("flat");
    let head = gtk::Box::builder().spacing(4).build();
    head.append(&label);
    head.append(&close);
    let root = gtk::Box::builder().hexpand(true).vexpand(true).build();
    let group = Rc::new(Group { root: root.clone(), label, panes: RefCell::new(vec![]), active: Cell::new(0), paned: RefCell::new(None) });
    let pane = new_pane(ui, path, &group);
    root.append(&pane.page);
    group.panes.borrow_mut().push(pane.clone());
    {
        // intercepta o clique no X antes do Notebook: sem isso ele seleciona a aba no
        // pressionar (e o arrastar de reordenar pode engolir o soltar), jogando o usuário
        // para a aba que ele só queria fechar
        let (u, g) = (ui.clone(), Rc::downgrade(&group));
        let legacy = gtk::EventControllerLegacy::new();
        legacy.set_propagation_phase(gtk::PropagationPhase::Capture);
        legacy.connect_event(move |_, ev| {
            match ev.event_type() {
                gtk::gdk::EventType::ButtonPress => {
                    if let Some(g) = g.upgrade() { close_tab(&u, &g); }
                    glib::Propagation::Stop
                }
                gtk::gdk::EventType::ButtonRelease => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        close.add_controller(legacy);
    }
    ui.groups.borrow_mut().push(group.clone());
    {
        // soltar arquivos sobre a aba (copiar/mover/link para a pasta daquela aba)
        let g = Rc::downgrade(&group);
        crate::filednd::install_target(&head, Rc::new(move || {
            let g = g.upgrade()?;
            let a = g.active.get();
            let p = g.panes.borrow().get(a).and_then(|t| tab_path(t));
            p
        }), true);
    }
    let idx = ui.nb.append_page(&root, Some(&head));
    ui.nb.set_tab_reorderable(&root, true);
    ui.nb.set_show_tabs(ui.groups.borrow().len() > 1);
    if focus {
        ui.nb.set_current_page(Some(idx));
        refresh_search_capture(ui);
    }
    dir_changed(ui, &pane);
    if !focus {
        // aba em segundo plano: dir_changed mexe no chrome da aba nova; devolve o da aba atual
        if let Some(t) = current(ui) { sync_chrome(ui, &t); }
        refresh_search_capture(ui);
    }
}

thread_local! { static SIDE_TREE: RefCell<Option<Rc<sidetree::SideTree>>> = const { RefCell::new(None) }; }

thread_local! { static GRID_KEY: RefCell<String> = RefCell::new(String::new()); }

// Mudou o tamanho padrão nas preferências: abas cujas pastas não têm zoom próprio seguem o novo padrão.
fn apply_default_zooms(ui: &Ui, cfg: &Settings) {
    for g in ui.groups.borrow().iter() {
        for t in g.panes.borrow().iter() {
            if !t.zoom_set.get() { t.zoom.set(default_zoom(cfg, t.list_view.get(), t.compact.get())); }
        }
    }
    if let Some(c) = current(ui) {
        ui.applying.set(true);
        ui.zoom.set_value(c.zoom.get());
        ui.applying.set(false);
    }
}

fn refresh_grids(ui: &Ui) {
    let cfg = Settings::load();
    crate::textstyle::apply(&cfg);
    crate::icon::apply_thumb_config(&cfg);
    view::HUE_RAINBOW.store(cfg.hue_rainbow, std::sync::atomic::Ordering::Relaxed);
    view::TEXT_BESIDE.store(cfg.text_beside_icons, std::sync::atomic::Ordering::Relaxed);
    view::TEXT_BESIDE.store(cfg.text_beside_icons, std::sync::atomic::Ordering::Relaxed);
    view::set_cell_sizes(&cfg);
    menu::apply_cfg(&cfg);
    // Só o que muda a aparência das células recria a grade. Botões da barra e menu superior não: antes cada
    // clique numa dessas opções refazia todos os itens da pasta (e as miniaturas) e causava lag.
    let mut k = cfg.clone();
    k.toolbar_hidden.clear();
    k.show_menubar = false;
    k.show_statusbar = true;
    k.shortcuts.clear();
    k.corner_mode.clear();
    k.corner_areas.clear();
    k.corner_blends.clear();
    k.hue_rainbow = true;
    k.zoom_icons = 0.0; k.zoom_compact = 0.0; k.zoom_list = 0.0; k.zoom = 0.0;
    let key = toml::to_string(&k).unwrap_or_default();
    let changed = GRID_KEY.with(|g| { let ch = *g.borrow() != key; if ch { *g.borrow_mut() = key; } ch });
    corners::apply_all(&cfg);
    apply_default_zooms(ui, &cfg);
    if !changed { apply_toolbar_visibility(); return; }
    for g in ui.groups.borrow().iter() {
        for t in g.panes.borrow().iter() {
            t.grid.set_factory(Some(&view::grid_factory(&ui.zoom, &ui.hue, &t.sel, &ui.acts, &t.sctl)));
            t.compact_grid.set_factory(Some(&view::compact_factory(&ui.zoom, &ui.hue, &t.sel, &ui.acts, &t.sctl)));
            if let Some(col) = t.list.columns().item(0).and_downcast::<gtk::ColumnViewColumn>() {
                col.set_fixed_width(if cfg.cell_w_list >= 64 { cfg.cell_w_list } else { 380 });
                col.set_factory(Some(&view::name_column(&ui.zoom, &ui.hue, &t.sel, &ui.acts).factory().unwrap()));
            }
        }
    }
    apply_toolbar_visibility();
}

fn apply_toolbar_visibility() {
    apply_toolbar_layout();
    let cfg = Settings::load();
    let is_on = |id: &str| !cfg.toolbar_hidden.iter().any(|x| x == id);
    TB_WIDGETS.with(|v| {
        for (id, w) in v.borrow().iter() {
            // um só botão alterna grade/lista: some só se as duas opções estiverem desligadas
            let on = if *id == "view-grid" { is_on("view-grid") || is_on("view-list") } else { is_on(id) };
            w.set_visible(on);
        }
    });
    MENUBAR.with(|m| { if let Some(mb) = m.borrow().as_ref() { mb.set_visible(cfg.show_menubar); } });
}

// Botão direito num breadcrumb: menu daquela pasta (a ação `win.crumb` recebe o verbo e o caminho).
// O menu é montado a cada abertura, para "Colar" seguir o que estiver copiado/recortado no momento.
fn install_crumb_menu(ui: &Rc<Ui>, b: &gtk::ToggleButton, path: PathBuf, is_current: bool, is_favorites: bool) {
    let popover = crate::ctxmenu::new_popover(b);
    { let pop = popover.clone(); b.connect_destroy(move |_| pop.unparent()); }
    let gesture = gtk::GestureClick::builder()
        .button(3)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let (u, pop) = (Rc::downgrade(ui), popover);
    gesture.connect_pressed(move |g, _n, x, y| {
        let Some(_u) = u.upgrade() else { return };
        g.set_state(gtk::EventSequenceState::Claimed);
        use crate::ctxmenu::Entry;
        let target = path.to_string_lossy().into_owned();
        let mk = |key: &str, ic: &[&str], verb: &str| {
            Entry::new(i18n::tr(key), menu::icon_for(ic), "win.crumb")
                .with_target((verb.to_string(), target.clone()).to_variant())
        };
        let sections = if is_favorites {
            // pasta virtual: nada de copiar/colar/propriedades do caminho interno do cache
            vec![vec![
                mk("open_tab", &["tab-new", "window-new"], "tab"),
                mk("open_window", &["window-new"], "window"),
            ]]
        } else {
            // "Colar" só quando há algo copiado que possa ir para esta pasta (não ela mesma, nem uma
            // subpasta dela, nem mover para onde o item já está)
            let can_paste = clip_get().map_or_else(clip_available, |(srcs, cut)| {
                srcs.iter().any(|s| !(cut && s.parent() == Some(path.as_path())) && !path.starts_with(s))
            });
            vec![
                vec![
                    mk("open", &["document-open"], "open").disabled(is_current),
                    mk("open_tab", &["tab-new", "window-new"], "tab"),
                    mk("open_window", &["window-new"], "window"),
                    mk("open_terminal", &["utilities-terminal", "terminal"], "terminal"),
                    mk("add_bookmark", &["bookmark-new"], "bookmark"),
                ],
                vec![
                    mk("copy", &["edit-copy"], "copy"),
                    mk("paste", &["edit-paste"], "paste").disabled(!can_paste),
                    mk("mn_paste_link", &["insert-link", "emblem-symbolic-link"], "paste-link").disabled(!can_paste),
                    mk("mn_copy_path", &["edit-copy", "insert-text"], "copy-path"),
                ],
                vec![mk("properties", &["document-properties"], "props")],
            ]
        };
        crate::ctxmenu::set_sections(&pop, sections);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.popup();
    });
    b.add_controller(gesture);
}

fn crumbs(ui: &Rc<Ui>, bx: &gtk::Box, path: &Path, trail: &Path, go: &Rc<dyn Fn(PathBuf)>) {
    while let Some(c) = bx.first_child() { bx.remove(&c); }
    if crate::network::is_dir(path) {
        // pasta virtual: mostra só "Rede", sem o caminho interno do cache
        let b = gtk::ToggleButton::new();
        b.add_css_class("flat");
        b.add_css_class("gv-crumb-current");
        b.set_active(true);
        let row = gtk::Box::builder().spacing(6).build();
        row.append(&gtk::Image::from_gicon(&icons::themed(&["network-workgroup-symbolic", "network-server-symbolic"], true)));
        row.append(&gtk::Label::new(Some(&i18n::tr("network"))));
        b.set_child(Some(&row));
        install_crumb_menu(ui, &b, path.to_path_buf(), true, true);
        bx.append(&b);
        return;
    }
    if favorites::is_dir(path) {
        // pasta virtual: mostra só "★ Favoritos", sem o caminho interno do cache
        let b = gtk::ToggleButton::new();
        b.add_css_class("flat");
        b.add_css_class("gv-crumb-current");
        b.set_active(true);
        let row = gtk::Box::builder().spacing(6).build();
        row.append(&gtk::Image::from_gicon(&icons::themed(&["starred-symbolic"], true)));
        row.append(&gtk::Label::new(Some(&i18n::tr("favorites"))));
        b.set_child(Some(&row));
        install_crumb_menu(ui, &b, path.to_path_buf(), true, true);
        bx.append(&b);
        return;
    }
    let shown = if trail.starts_with(path) { trail } else { path };
    let comps: Vec<_> = shown.components().collect();
    let mut acc = PathBuf::new();
    for comp in comps.iter() {
        acc.push(comp);
        let label = match comp {
            std::path::Component::RootDir => "/".to_string(),
            c => c.as_os_str().to_string_lossy().into_owned(),
        };
        let last = acc == path;
        let b = gtk::ToggleButton::with_label(&label);
        b.add_css_class("flat");
        if last {
            b.set_active(true);
            b.add_css_class("gv-crumb-current");
        } else if acc.starts_with(path) {
            b.add_css_class("gv-crumb-forward"); // à frente do atual: continua clicável para avançar de volta
        }
        b.set_tooltip_text(Some(&acc.to_string_lossy()));
        let (g, target) = (go.clone(), acc.clone());
        b.connect_clicked(move |b| {
            if last { b.set_active(true); } else { g(target.clone()); }
        });
        install_crumb_menu(ui, &b, acc.clone(), last, false);
        // soltar arquivos sobre o breadcrumb copia/move/link para aquela pasta, como na lateral
        { let target = acc.clone(); crate::filednd::install_target(&b, Rc::new(move || Some(target.clone())), true); }
        bx.append(&b);
    }
}

fn status_text(sel: &gtk::MultiSelection) -> String {
    let bits = sel.selection();
    let selected = bits.size() > 0;
    let positions: Vec<u32> = if selected { (0..bits.size() as u32).map(|i| bits.nth(i)).collect() } else { (0..sel.n_items()).collect() };
    let (mut dirs, mut files, mut bytes) = (0usize, 0usize, 0u64);
    for p in positions {
        let Some(i) = sel.item(p).and_downcast::<gio::FileInfo>() else { continue };
        if i.file_type() == gio::FileType::Directory { dirs += 1; } else { files += 1; bytes += i.size().max(0) as u64; }
    }
    let mut parts = vec![];
    if selected {
        if dirs > 0 { parts.push(i18n::trn("selected_folders", dirs as u64)); }
        if files > 0 { parts.push(i18n::trn("selected_files", files as u64)); }
        if dirs > 0 && files > 0 { parts.push(i18n::trn("selected_total", (dirs + files) as u64)); }
    } else {
        if dirs > 0 { parts.push(i18n::trn("count_folders", dirs as u64)); }
        if files > 0 { parts.push(i18n::trn("count_files", files as u64)); }
        if parts.is_empty() { return i18n::tr("empty_folder"); }
    }
    let mut t = parts.join(", ");
    if files > 0 { t += &format!(" ({})", glib::format_size_full(bytes, glib::FormatSizeFlags::IEC_UNITS)); }
    t
}

const SIDE_HIDE: &[&str] = &["sidebar-hide-symbolic", "go-first-symbolic", "go-previous-symbolic"];
const SIDE_SHOW: &[&str] = &["sidebar-show-symbolic", "go-last-symbolic", "go-next-symbolic"];

thread_local! {
    static BTNS: RefCell<Vec<(gtk::Button, &'static [&'static str])>> = RefCell::new(vec![]);
    static TB_WIDGETS: RefCell<Vec<(&'static str, gtk::Widget)>> = RefCell::new(vec![]);
    static MENUBAR: RefCell<Option<gtk::Box>> = RefCell::new(None);
    static SIDE_REFRESH: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

fn refresh_sidebar_hook() {
    let f = SIDE_REFRESH.with(|c| c.borrow().clone());
    if let Some(f) = f { f(); }
}

// Registra um widget da barra de ferramentas para as opções "mostrar/ocultar" das preferências.
fn tb_register(id: &'static str, w: &impl IsA<gtk::Widget>) {
    TB_WIDGETS.with(|v| v.borrow_mut().push((id, w.clone().upcast())));
}

const TB_LEFT_DEFAULT: [&str; 9] = ["go-previous", "go-next", "go-up", "refresh", "computer", "home", "toggle-location", "new-folder", "open-terminal"];
const TB_RIGHT_DEFAULT: [&str; 7] = ["search", "hidden", "view-compact", "view-grid", "split", "thumbnails", "prefs"];

thread_local! { static TB_BOXES: RefCell<Option<(gtk::Box, gtk::Box)>> = const { RefCell::new(None) }; }

fn tb_widget(id: &str) -> Option<gtk::Widget> {
    TB_WIDGETS.with(|v| v.borrow().iter().find(|(i, _)| *i == id).map(|(_, w)| w.clone()))
}

fn tb_id_of(w: &gtk::Widget) -> Option<&'static str> {
    TB_WIDGETS.with(|v| v.borrow().iter().find(|(_, x)| x == w).map(|(i, _)| *i))
}

fn tb_ids_in(b: &gtk::Box) -> Vec<String> {
    let mut out = vec![];
    let mut c = b.first_child();
    while let Some(w) = c { if let Some(id) = tb_id_of(&w) { out.push(id.to_string()); } c = w.next_sibling(); }
    out
}

// Posiciona os botões conforme a ordem salva (ou a padrão). Idempotente: só mexe se algo estiver fora do lugar.
fn apply_toolbar_layout() {
    let cfg = Settings::load();
    let Some((left, right)) = TB_BOXES.with(|b| b.borrow().clone()) else { return };
    let norm = |saved: &Vec<String>, default: &[&str]| -> Vec<String> {
        if saved.is_empty() { default.iter().map(|s| s.to_string()).collect() } else { saved.clone() }
    };
    let (mut l, mut r) = (norm(&cfg.toolbar_left, &TB_LEFT_DEFAULT), norm(&cfg.toolbar_right, &TB_RIGHT_DEFAULT));
    if cfg.toolbar_left.is_empty() && cfg.toolbar_right.is_empty() { /* padrão */ }
    // botões que não estão em nenhuma lista salva (versões novas) voltam ao lado de origem, no fim
    for d in TB_LEFT_DEFAULT { if !l.iter().chain(r.iter()).any(|x| x == d) { l.push(d.to_string()); } }
    for d in TB_RIGHT_DEFAULT { if !l.iter().chain(r.iter()).any(|x| x == d) { r.push(d.to_string()); } }
    for (b, ids) in [(&left, &l), (&right, &r)] {
        let known: Vec<String> = ids.iter().filter(|i| tb_widget(i).is_some()).cloned().collect();
        if tb_ids_in(b) == known { continue; }
        let mut prev: Option<gtk::Widget> = None;
        for id in &known {
            let Some(w) = tb_widget(id) else { continue };
            if w.parent().as_ref() != Some(b.upcast_ref::<gtk::Widget>()) {
                if let Some(p) = w.parent().and_downcast::<gtk::Box>() { p.remove(&w); }
                b.insert_child_after(&w, prev.as_ref());
            } else {
                b.reorder_child_after(&w, prev.as_ref());
            }
            prev = Some(w);
        }
    }
}

fn save_toolbar_layout() {
    let Some((left, right)) = TB_BOXES.with(|b| b.borrow().clone()) else { return };
    let mut c = Settings::load();
    c.toolbar_left = tb_ids_in(&left);
    c.toolbar_right = tb_ids_in(&right);
    c.save();
}

fn tb_mark(w: &gtk::Widget, side: Option<bool>) {
    w.remove_css_class("gv-drop-left");
    w.remove_css_class("gv-drop-right");
    match side { Some(true) => w.add_css_class("gv-drop-right"), Some(false) => w.add_css_class("gv-drop-left"), None => {} }
}

// Arrastar e soltar dos botões da barra: reordena e passa de um lado para o outro (esquerda/direita).
fn setup_toolbar_dnd(left_w: &impl IsA<gtk::Widget>, right_w: &impl IsA<gtk::Widget>) {
    let valid = |v: Option<&glib::Value>| v.and_then(|v| v.get::<String>().ok()).and_then(|s| s.strip_prefix("toolbar\n").map(str::to_string));
    let widgets: Vec<(&'static str, gtk::Widget)> = TB_WIDGETS.with(|v| v.borrow().clone());
    for (id, w) in widgets {
        let src = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
        let payload = format!("toolbar\n{id}");
        src.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&payload.to_value())));
        { let wk = w.downgrade(); src.connect_drag_begin(move |s, _| { if let Some(w) = wk.upgrade() { s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 0, 0); } }); }
        w.add_controller(src);
        let dt = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
        dt.set_preload(true);
        {
            let wk = w.downgrade();
            dt.connect_motion(move |t, x, _| {
                let Some(w) = wk.upgrade() else { return gdk::DragAction::empty() };
                if valid(t.value().as_ref()).is_none() { tb_mark(&w, None); return gdk::DragAction::empty(); }
                tb_mark(&w, Some(x > w.width() as f64 / 2.0));
                gdk::DragAction::MOVE
            });
        }
        { let wk = w.downgrade(); dt.connect_leave(move |_| { if let Some(w) = wk.upgrade() { tb_mark(&w, None); } }); }
        {
            let wk = w.downgrade();
            dt.connect_drop(move |_, v, x, _| {
                let Some(target) = wk.upgrade() else { return false };
                tb_mark(&target, None);
                let Some(dragged_id) = valid(Some(v)) else { return false };
                let (Some(dragged), Some(tbox)) = (tb_widget(&dragged_id), target.parent().and_downcast::<gtk::Box>()) else { return false };
                if dragged == target { return true; }
                let after = x > target.width() as f64 / 2.0;
                let sibling = if after { Some(target.clone()) } else { target.prev_sibling() };
                glib::idle_add_local_once(move || {
                    if dragged.parent().as_ref() == Some(tbox.upcast_ref::<gtk::Widget>()) { tbox.reorder_child_after(&dragged, sibling.as_ref()); }
                    else {
                        if let Some(p) = dragged.parent().and_downcast::<gtk::Box>() { p.remove(&dragged); }
                        tbox.insert_child_after(&dragged, sibling.as_ref());
                    }
                    save_toolbar_layout();
                });
                true
            });
        }
        w.add_controller(dt);
    }
    // soltar numa parte vazia da área leva o botão para o fim do lado correspondente
    for area in [left_w.as_ref().clone(), right_w.as_ref().clone()] {
        let dt = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
        let is_left = area == left_w.as_ref().clone();
        dt.connect_drop(move |_, v, _, _| {
            let Some(id) = valid(Some(v)) else { return false };
            let Some(w) = tb_widget(&id) else { return false };
            let Some((l, r)) = TB_BOXES.with(|b| b.borrow().clone()) else { return false };
            let dest = if is_left { l } else { r };
            glib::idle_add_local_once(move || {
                if let Some(p) = w.parent().and_downcast::<gtk::Box>() { p.remove(&w); }
                dest.append(&w);
                save_toolbar_layout();
            });
            true
        });
        area.add_controller(dt);
    }
}

fn paint_icon(b: &gtk::Button, names: &[&str]) {
    b.set_child(Some(&gtk::Image::from_gicon(&icons::themed(names, false))));
}

fn register(b: &gtk::Button, names: &'static [&'static str]) {
    paint_icon(b, names);
    BTNS.with(|v| v.borrow_mut().push((b.clone(), names)));
}

fn refresh_button_icons() {
    BTNS.with(|v| { for (b, n) in v.borrow().iter() { paint_icon(b, n); } });
}

fn set_icons(b: &gtk::ToggleButton, names: &'static [&'static str], tip: &str) {
    let btn: &gtk::Button = b.upcast_ref();
    paint_icon(btn, names);
    BTNS.with(|v| { for e in v.borrow_mut().iter_mut() { if &e.0 == btn { e.1 = names; } } });
    b.set_tooltip_text(Some(tip));
}

fn reparent(w: &impl IsA<gtk::Widget>, to: &gtk::Box) {
    if let Some(p) = w.parent().and_downcast::<gtk::Box>() { p.remove(w); }
    to.append(w);
}

fn flat_btn(names: &'static [&'static str], f: Rc<dyn Fn()>) -> gtk::Button {
    let b = gtk::Button::new();
    register(&b, names);
    b.add_css_class("flat");
    b.connect_clicked(move |_| f());
    b
}

fn toggle_btn(names: &'static [&'static str], tip: &str) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::builder().tooltip_text(tip).build();
    register(b.upcast_ref(), names);
    b.add_css_class("flat");
    b
}


// ---- Gerenciamento de mídias (montar/abrir/detectar conteúdo/fechar ao desmontar) ----

fn mount_is_removable(m: &gio::Mount) -> bool {
    m.volume().and_then(|v| v.drive()).map_or(false, |d| d.is_removable() || d.can_eject())
}

fn automount_volume(ui: &Rc<Ui>, v: &gio::Volume) {
    if !Settings::load().media_automount || v.get_mount().is_some() || !v.can_mount() { return; }
    if !v.drive().map_or(false, |d| d.is_removable() || d.can_eject()) { return; }
    let op = gtk::MountOperation::new(Some(&ui.win));
    v.clone().mount(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, |_| {});
}

// Mídia removível montada: detecta o conteúdo e sugere aplicativo, ou abre a pasta em nova aba.
fn media_mounted(ui: &Rc<Ui>, m: &gio::Mount) {
    let cfg = Settings::load();
    if !mount_is_removable(m) { return; }
    let Some(root) = m.root().path() else { return };
    let open_folder = {
        let (u, r) = (ui.clone(), root.clone());
        Rc::new(move || new_tab(&u, &r.to_string_lossy(), true))
    };
    if !cfg.media_detect_content {
        if cfg.media_auto_open { open_folder(); }
        return;
    }
    let (u, name, root2) = (ui.clone(), m.name().to_string(), root.clone());
    m.clone().guess_content_type(false, None::<&gio::Cancellable>, move |res| {
        let types = res.unwrap_or_default();
        let found = types.iter().find_map(|t| {
            let app = gio::AppInfo::recommended_for_type(t).into_iter().next()?;
            Some((t.to_string(), app))
        });
        let cfg = Settings::load();
        match found {
            Some((ct, app)) => {
                let launch = {
                    let (app, root) = (app.clone(), root2.clone());
                    Rc::new(move || { let _ = app.launch(&[gio::File::for_path(&root)], gio::AppLaunchContext::NONE); })
                };
                if cfg.media_autorun_ask {
                    let content = gio::content_type_get_description(&ct).to_string();
                    let win = gtk::Window::builder().transient_for(&u.win).modal(true)
                        .title(i18n::tr("media_content_title")).default_width(440).resizable(false).build();
                    let root_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12)
                        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
                    let h = gtk::Label::builder()
                        .label(i18n::trf("media_content_q", &[("name", &name), ("content", &content), ("app", &app.name())]))
                        .xalign(0.0).wrap(true).build();
                    h.add_css_class("heading");
                    root_box.append(&h);
                    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
                    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
                    let folder = gtk::Button::with_label(&i18n::tr("media_open_folder"));
                    let ok = gtk::Button::with_label(&i18n::tr("open"));
                    ok.add_css_class("suggested-action");
                    { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
                    { let (w, u, r) = (win.clone(), u.clone(), root2.clone());
                      folder.connect_clicked(move |_| { w.close(); new_tab(&u, &r.to_string_lossy(), true); }); }
                    { let w = win.clone(); ok.connect_clicked(move |_| { w.close(); launch(); }); }
                    btns.append(&cancel);
                    btns.append(&folder);
                    btns.append(&ok);
                    root_box.append(&btns);
                    win.set_child(Some(&root_box));
                    win.present();
                } else {
                    launch();
                }
            }
            None => if cfg.media_auto_open { new_tab(&u, &root2.to_string_lossy(), true); },
        }
    });
}

// Dispositivo desmontado/ejetado: fecha abas/painéis que estavam dentro dele.
fn close_under(ui: &Rc<Ui>, root: &Path) {
    if !Settings::load().media_close_on_unmount { return; }
    let groups: Vec<Rc<Group>> = ui.groups.borrow().clone();
    for g in groups {
        let panes: Vec<Rc<Tab>> = g.panes.borrow().clone();
        let inside: Vec<bool> = panes.iter().map(|t| tab_path(t).map_or(false, |p| p.starts_with(root))).collect();
        if inside.iter().all(|i| *i) {
            if ui.groups.borrow().len() <= 1 {
                // última aba da janela: volta à pasta principal em vez de fechar o programa
                if let Some(t) = panes.first() { t.dir.set_file(Some(&gio::File::for_path(glib::home_dir()))); }
            } else {
                close_tab(ui, &g);
            }
        } else if inside.iter().any(|i| *i) {
            // painel duplo com um lado no dispositivo: desfaz a divisão mantendo o outro lado
            if let Some(cur) = current_group(ui) {
                if Rc::ptr_eq(&cur, &g) {
                    let keep = inside.iter().position(|i| !*i).unwrap_or(0);
                    g.active.set(keep);
                    toggle_split(ui);
                }
            }
        }
    }
}

fn is_cinnamon_wayland() -> bool {
    let wayland = gtk::gdk::Display::default()
        .map_or(false, |d| d.backend().is_wayland());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    wayland && desktop.contains("cinnamon")
}

// Layout dos botões da janela no Cinnamon ("menu:minimize,maximize,close" etc.)
fn cinnamon_button_layout() -> (Vec<String>, Vec<String>) {
    let layout = gio::SettingsSchemaSource::default()
        .and_then(|src| src.lookup("org.cinnamon.desktop.wm.preferences", true))
        .map(|_| gio::Settings::new("org.cinnamon.desktop.wm.preferences").string("button-layout").to_string())
        .filter(|l| l.contains(':'))
        .unwrap_or_else(|| ":minimize,maximize,close".into());
    let mut parts = layout.splitn(2, ':');
    let parse = |s: &str| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>();
    (parse(parts.next().unwrap_or("")), parse(parts.next().unwrap_or("")))
}

fn window_button(win: &gtk::ApplicationWindow, id: &str) -> Option<gtk::Button> {
    let (icon, tip) = match id {
        "minimize" => ("window-minimize-symbolic", i18n::tr("win_minimize")),
        "maximize" => ("window-maximize-symbolic", i18n::tr("win_maximize")),
        "close" => ("window-close-symbolic", i18n::tr("win_close")),
        _ => return None, // menu/spacer: sem equivalente direto
    };
    let b = gtk::Button::from_icon_name(icon);
    // classes padrão do GTK (titlebutton + close/minimize/maximize) para o tema conseguir
    // estilizar como os windowcontrols dele; gv-win-* para ajuste fino só do Gaveta
    b.add_css_class("titlebutton");
    b.add_css_class(id);
    b.add_css_class("gv-winbtn");
    b.add_css_class(&format!("gv-win-{id}"));
    b.set_tooltip_text(Some(&tip));
    let w = win.clone();
    let id = id.to_string();
    b.connect_clicked(move |_| match id.as_str() {
        "minimize" => w.minimize(),
        "maximize" => if w.is_maximized() { w.unmaximize() } else { w.maximize() },
        _ => w.close(),
    });
    Some(b)
}

pub fn build(app: &gtk::Application, arg: Option<&str>, select: Vec<PathBuf>) {
    let cfg = Settings::load();
    crate::icon::apply_thumb_config(&cfg);
    view::HUE_RAINBOW.store(cfg.hue_rainbow, std::sync::atomic::Ordering::Relaxed);
    view::TEXT_BESIDE.store(cfg.text_beside_icons, std::sync::atomic::Ordering::Relaxed);
    view::set_cell_sizes(&cfg);
    {
        let mut k = cfg.clone();
        k.toolbar_hidden.clear();
        k.show_menubar = false;
        k.show_statusbar = true;
        k.shortcuts.clear();
        k.corner_mode.clear();
        k.corner_areas.clear();
    k.corner_blends.clear();
        k.hue_rainbow = true;
        k.zoom_icons = 0.0; k.zoom_compact = 0.0; k.zoom_list = 0.0; k.zoom = 0.0;
        GRID_KEY.with(|g| *g.borrow_mut() = toml::to_string(&k).unwrap_or_default());
    }
    i18n::init(&cfg.language);
    icons::set_symbolic(cfg.symbolic_buttons, cfg.symbolic_sidebar);
    menu::apply_cfg(&cfg);
    crate::plugins::init(&cfg);
    crate::settings::apply_theme(&cfg.gtk_theme);
    let m = cfg.mosaic_now();
    crate::icon::set_mosaic(m.x, m.y, m.size);
    let path = arg.map(String::from)
        .or_else(|| cfg.start_in_selected_folder.then(|| cfg.start_folder.trim().to_string()).filter(|p| Path::new(p).is_dir()))
        .or_else(|| cfg.start_in_last_folder.then(|| cfg.last_folder.clone()).filter(|p| Path::new(p).is_dir()))
        .unwrap_or_else(|| glib::home_dir().to_string_lossy().into_owned());
    let path = path.as_str();
    if let Some(d) = gdk::Display::default() {
        let css = gtk::CssProvider::new();
        css.load_from_string(&format!("{CSS}\n{}", view::hue_css()));
        gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let win = gtk::ApplicationWindow::builder().application(app)
        .default_width(cfg.window_width).default_height(cfg.window_height).maximized(cfg.maximized).title(path).build();
    win.add_css_class("gv-window");
    crate::filednd::track_modifiers(&win);
    // Cinnamon no Wayland não fornece decoração do servidor: sem barra própria, o GTK desenha uma
    // genérica, mais alta e com botões fora do layout do tema. Com HeaderBar própria, os botões
    // seguem o button-layout do Cinnamon e a altura é a da barra do tema GTK.
    let title_label = if cfg.own_titlebar_wayland && is_cinnamon_wayland() {
        let label = gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::Middle).build();
        label.add_css_class("title");
        let bar = gtk::HeaderBar::builder().show_title_buttons(false).title_widget(&label).build();
        bar.add_css_class("gv-titlebar");
        let (left, right) = cinnamon_button_layout();
        for id in &left { if let Some(b) = window_button(&win, id) { bar.pack_start(&b); } }
        for id in right.iter().rev() { if let Some(b) = window_button(&win, id) { bar.pack_end(&b); } }
        win.set_titlebar(Some(&bar));
        Some(label)
    } else { None };

    let zoom = gtk::Adjustment::new(default_zoom(&cfg, cfg.list_view, false), 48.0, 192.0, 4.0, 16.0, 0.0);
    let hue = gtk::Adjustment::new(0.0, 0.0, 360.0, 1.0, 15.0, 0.0);
    // tooltip b_search
    let b_search = toggle_btn(&["system-search-symbolic", "edit-find-symbolic"], &i18n::tr("tip_search"));
    // tooltip b_hidden
    let b_hidden = toggle_btn(&["view-reveal-symbolic", "view-conceal-symbolic"], &i18n::tr("tip_hidden"));
    b_hidden.set_active(cfg.show_hidden);
    // tooltip b_mode
    let b_mode = toggle_btn(&["view-list-symbolic", "view-list-bullet-symbolic"], &i18n::tr("tip_mode"));
    // tooltip b_compact
    let b_compact = toggle_btn(&["view-compact-symbolic", "view-grid-symbolic"], &i18n::tr("tip_compact"));
    // tooltip b_split
    let b_split = toggle_btn(&["view-dual-symbolic", "view-paged-symbolic"], &i18n::tr("tip_split"));
    b_mode.set_active(cfg.list_view);
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).margin_start(8).build();
    status.add_css_class("gv-t-icons");
    let nb = gtk::Notebook::builder().scrollable(true).hexpand(true).vexpand(true).show_tabs(false).build();
    nb.set_show_border(false);
    let ui = Rc::new(Ui {
        win: win.clone(), nb: nb.clone(), groups: RefCell::new(vec![]), zoom: zoom.clone(), hue: hue.clone(),
        acts: Rc::new(RefCell::new(actions::load(cfg.nemo_compat))), bc: gtk::Box::new(gtk::Orientation::Horizontal, 0), status: status.clone(),
        b_mode: b_mode.clone(), b_compact: b_compact.clone(), b_search: b_search.clone(), b_split: b_split.clone(), folders: RefCell::new(FolderViews::load()),
        remember: Cell::new(cfg.remember_folder_views), applying: Cell::new(false), status_pending: Cell::new(false), show_hidden: Rc::new(Cell::new(cfg.show_hidden)), undo_stack: RefCell::new(vec![]), redo_stack: RefCell::new(vec![]), restoring: Cell::new(false), title_label, prev_group: RefCell::new(None),
    });

    // ações unificadas diretamente em `win`
    {
        let act = gio::SimpleAction::new("new-window", None);
        act.connect_activate(|_, _| {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).spawn();
            }
        });
        win.add_action(&act);
    }
    {
        let w = win.clone();
        let act = gio::SimpleAction::new("quit", None);
        act.connect_activate(move |_, _| w.close());
        win.add_action(&act);
    }
    {
        let act = gio::SimpleAction::new("toggle-menubar", None);
        act.connect_activate(|_, _| {
            let mut c = Settings::load();
            c.show_menubar = !c.show_menubar;
            c.save();
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("new-folder", None);
        act.connect_activate(move |_, _| {
            wa::new_folder(&u);
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("new-document", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                if let Some(base_dir) = t.dir.file().and_then(|f| f.path()) {
                    let tpl_dir = glib::user_special_dir(glib::UserDirectory::Templates)
                        .unwrap_or_else(|| glib::home_dir().join("Modelos"));
                    let first_tpl = std::fs::read_dir(&tpl_dir)
                        .ok()
                        .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.is_file()));
                    let (stem, ext) = if let Some(ref tp) = first_tpl {
                        let s = tp.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| "Documento".into());
                        let e = tp.extension().map(|x| format!(".{}", x.to_string_lossy())).unwrap_or_default();
                        (s, e)
                    } else {
                        ("Documento vazio".to_string(), ".txt".to_string())
                    };
                    let mut candidate = base_dir.join(format!("{stem}{ext}"));
                    let mut n = 1u32;
                    while candidate.exists() {
                        candidate = base_dir.join(format!("{stem} ({n}){ext}"));
                        n += 1;
                    }
                    if let Some(tp) = first_tpl {
                        let _ = std::fs::copy(&tp, &candidate);
                    } else {
                        let _ = std::fs::write(&candidate, "");
                    }
                    reload(&t);
                }
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("select-all", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                if t.adv.showing() { t.adv.sel.select_all(); } else { t.sel.select_all(); }
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("invert-selection", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                let sel = if t.adv.showing() { &t.adv.sel } else { &t.sel };
                let total = sel.n_items();
                for idx in 0..total {
                    if sel.is_selected(idx) {
                        sel.unselect_item(idx);
                    } else {
                        sel.select_item(idx, false);
                    }
                }
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("zoom-in", None);
        act.connect_activate(move |_, _| {
            let v = (u.zoom.value() + 12.0).min(u.zoom.upper());
            u.zoom.set_value(v);
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("zoom-out", None);
        act.connect_activate(move |_, _| {
            let v = (u.zoom.value() - 12.0).max(u.zoom.lower());
            u.zoom.set_value(v);
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("zoom-reset", None);
        act.connect_activate(move |_, _| {
            let z = current(&u).map_or(48.0, |t| default_zoom(&Settings::load(), t.list_view.get(), t.compact.get()));
            u.zoom.set_value(z);
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("view-grid", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                set_view_mode(&u, &t, false, false);
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("view-list", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                set_view_mode(&u, &t, true, false);
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("view-compact", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) { set_view_mode(&u, &t, false, true); }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("go-home", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                let _ = &t;
                navigate(&u, &gio::File::for_path(glib::home_dir()));
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("go-desktop", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                let p = glib::user_special_dir(glib::UserDirectory::Desktop)
                    .unwrap_or_else(|| glib::home_dir().join("Desktop"));
                let _ = &t;
                navigate(&u, &gio::File::for_path(p));
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("go-root", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                let _ = &t;
                navigate(&u, &gio::File::for_path("/"));
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("go-trash", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                let trash_dir = glib::user_data_dir().join("Trash").join("files");
                if trash_dir.exists() {
                    let _ = &t;
                    navigate(&u, &gio::File::for_path(trash_dir));
                }
            }
        });
        win.add_action(&act);
    }
    {
        let act = gio::SimpleAction::new("find", None);
        let u = ui.clone();
        act.connect_activate(move |_, _| u.b_search.set_active(!u.b_search.is_active()));
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("add-bookmark", None);
        act.connect_activate(move |_, _| {
            if let Some(t) = current(&u) {
                if let Some(p) = t.dir.file().and_then(|f| f.path()) {
                    let mut bd = crate::bookmarks::BookmarksData::load();
                    if bd.add_bookmark(&p) { refresh_sidebar_hook(); }
                }
            }
        });
        win.add_action(&act);
    }
    {
        let u = ui.clone();
        let act = gio::SimpleAction::new("plugin-action", Some(&String::static_variant_type()));
        let u2 = u.clone();
        act.connect_activate(move |_, param| {
            let Some(s) = param.and_then(|v| v.get::<String>()) else { return };
            let Some((pid, mid)) = s.split_once('\t') else { return };
            let Some(t) = current(&u2) else { return };
            crate::plugins::run_action(pid, mid, selected_paths(&t), tab_path(&t));
        });
        win.add_action(&act);
        let w = win.downgrade();
        crate::plugins::add_open_handler(move |p, only_active| {
            let Some(w) = w.upgrade() else { return false };
            if !p.is_dir() || (only_active && !w.is_active()) { return false; }
            let _ = gtk::prelude::WidgetExt::activate_action(&w, "win.open-path", Some(&p.to_string_lossy().to_string().to_variant()));
            true
        });
        let act = gio::SimpleAction::new("open-path", Some(&String::static_variant_type()));
        act.connect_activate(move |_, param| {
            if let Some(p_str) = param.and_then(|v| v.get::<String>()) {
                if let Some(t) = current(&u) {
                    t.dir.set_file(Some(&gio::File::for_path(p_str)));
                    reload(&t);
                }
            }
        });
        win.add_action(&act);
    }
    {
        let w = win.clone();
        let act = gio::SimpleAction::new("about", None);
        act.connect_activate(move |_, _| crate::menubar::show_about(&w));
        win.add_action(&act);
    }
    

    {
        let u = ui.clone();
        { let u = ui.clone(); b_hidden.connect_toggled(move |b| { if u.applying.get() { return; } let en = b.is_active(); u.show_hidden.set(en); { let mut c = Settings::load(); c.show_hidden = en; c.save(); } if let Some(t) = current(&u) { reload(&t); } }); }
        { let u = ui.clone(); b_compact.connect_toggled(move |b| { if u.applying.get() { return; } let Some(t) = current(&u) else { return }; set_view_mode(&u, &t, false, b.is_active()); }); }
        b_mode.connect_toggled(move |b| {
            if u.applying.get() { return; }
            let Some(t) = current(&u) else { return };
            set_view_mode(&u, &t, b.is_active(), false);
        });
        let u = ui.clone();
        zoom.connect_value_changed(move |a| {
            if u.applying.get() { return; }
            if let Some(t) = current(&u) { t.zoom.set(a.value()); t.zoom_set.set(true); remember(&u, &t); }
        });
        let u = ui.clone();
        b_search.connect_toggled(move |b| {
            if u.applying.get() { return; }
            if let Some(t) = current(&u) { if b.is_active() { t.adv.open(); } else { t.adv.close(); } }
        });
        let u = ui.clone();
        let u2 = ui.clone();
        b_split.connect_toggled(move |_| { if !u2.applying.get() { toggle_split(&u2); } });
        nb.connect_switch_page(move |_, page, _| {
            if let Some(prev) = current_group(&u) { *u.prev_group.borrow_mut() = Some(Rc::downgrade(&prev)); }
            let g = u.groups.borrow().iter().find(|g| g.root.upcast_ref::<gtk::Widget>() == page).cloned();
            let t = g.and_then(|g| g.panes.borrow().get(g.active.get()).cloned());
            // durante o sinal a página atual do Notebook pode ainda ser a anterior: usa a página
            // recebida para passar a captura da pesquisa rápida ao painel ativo da aba que entra
            set_search_capture(&u, t.as_ref());
            if let Some(t) = t { sync_chrome(&u, &t); }
        });
    }

    let refresh: Rc<dyn Fn()> = { let u = ui.clone(); Rc::new(move || refresh_grids(&u)) };
    let paths: Rc<RefCell<Vec<Option<PathBuf>>>> = Rc::new(RefCell::new(vec![]));
    let side = gtk::ListBox::new();
    side.add_css_class("navigation-sidebar");
    let on_icons: Rc<dyn Fn()> = {
        let (s, p) = (side.clone(), paths.clone());
        Rc::new(move || { refresh_button_icons(); sidebar::populate(&s, &p); })
    };
    let on_menu: Rc<dyn Fn()> = {
        let u = ui.clone();
        Rc::new(move || {
            let c = Settings::load();
            menu::apply_cfg(&c);
            *u.acts.borrow_mut() = actions::load(c.nemo_compat);
        })
    };
    let open_prefs: Rc<dyn Fn()> = {
        let (w, r, i, m) = (win.clone(), refresh.clone(), on_icons.clone(), on_menu.clone());
        Rc::new(move || prefs::open(&w, r.clone(), i.clone(), m.clone()))
    };
    let new_tab_here: Rc<dyn Fn()> = {
        let u = ui.clone();
        Rc::new(move || {
            let p = current(&u).and_then(|t| tab_path(&t)).unwrap_or_else(glib::home_dir);
            new_tab(&u, &p.to_string_lossy(), true);
        })
    };
    let close_current: Rc<dyn Fn()> = {
        let u = ui.clone();
        Rc::new(move || { if let Some(g) = current_group(&u) { close_tab(&u, &g); } })
    };
    let b_newtab = gtk::Button::builder().tooltip_text(&i18n::tr("tip_new_tab")).build();
    register(&b_newtab, &["tab-new-symbolic", "list-add-symbolic"]);
    b_newtab.add_css_class("flat");
    { let f = new_tab_here.clone(); b_newtab.connect_clicked(move |_| f()); }
    nb.set_action_widget(&b_newtab, gtk::PackType::End);

    let back: Rc<dyn Fn()> = { let u = ui.clone(); Rc::new(move || go_hist(&u, -1)) };
    let fwd: Rc<dyn Fn()> = { let u = ui.clone(); Rc::new(move || go_hist(&u, 1)) };
    let up: Rc<dyn Fn()> = { let u = ui.clone(); Rc::new(move || go_up(&u)) };
    let nav = gtk::Box::builder().spacing(2).build();
    let b_tb_back = flat_btn(&["go-previous-symbolic"], back.clone());
    b_tb_back.set_tooltip_text(Some(&i18n::tr("tb_back")));
    let b_tb_fwd = flat_btn(&["go-next-symbolic"], fwd.clone());
    b_tb_fwd.set_tooltip_text(Some(&i18n::tr("tb_forward")));
    let b_tb_up = flat_btn(&["go-up-symbolic"], up.clone());
    b_tb_up.set_tooltip_text(Some(&i18n::tr("tb_up")));
    let b_tb_refresh = {
        let u = ui.clone();
        let b = flat_btn(&["view-refresh-symbolic"], Rc::new(move || {
            if let Some(t) = current(&u) { reload(&t); }
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_refresh")));
        b
    };
    let b_tb_computer = {
        let u = ui.clone();
        let b = flat_btn(&["computer-symbolic", "drive-harddisk-symbolic"], Rc::new(move || {
            navigate(&u, &gio::File::for_path("/"));
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_computer")));
        b
    };
    let b_tb_home = {
        let u = ui.clone();
        let b = flat_btn(&["user-home-symbolic", "go-home-symbolic"], Rc::new(move || {
            navigate(&u, &gio::File::for_path(glib::home_dir()));
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_home")));
        b
    };
    let b_tb_new_folder = {
        let u = ui.clone();
        let b = flat_btn(&["folder-new-symbolic"], Rc::new(move || {
            wa::new_folder(&u);
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_new_folder")));
        b
    };
    let b_tb_terminal = {
        let u = ui.clone();
        let b = flat_btn(&["utilities-terminal-symbolic", "terminal-symbolic"], Rc::new(move || {
            if let Some(t) = current(&u) {
                let sel = selected_paths(&t);
                let dir_path = match sel.as_slice() { [p] if p.is_dir() => Some(p.clone()), _ => tab_path(&t) };
                if let Some(dir_path) = dir_path { open_terminal_in(&dir_path); }
            }
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_terminal")));
        b
    };
    let b_tb_thumbs = {
        let u = ui.clone();
        let b = flat_btn(&["image-x-generic-symbolic", "folder-pictures-symbolic"], Rc::new(move || {
            let mut c = Settings::load();
            c.show_thumbnails = !c.show_thumbnails;
            c.save();
            refresh_grids(&u);
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_thumbnails")));
        b
    };
    nav.add_css_class("gv-area");
    tb_register("go-previous", &b_tb_back);
    tb_register("go-next", &b_tb_fwd);
    tb_register("go-up", &b_tb_up);
    tb_register("refresh", &b_tb_refresh);
    tb_register("computer", &b_tb_computer);
    tb_register("home", &b_tb_home);
    tb_register("new-folder", &b_tb_new_folder);
    tb_register("open-terminal", &b_tb_terminal);
    tb_register("thumbnails", &b_tb_thumbs);
    tb_register("search", &b_search);
    tb_register("view-grid", &b_mode);
    tb_register("view-compact", &b_compact);
    tb_register("split", &b_split);

    let bc_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).child(&ui.bc).build();
    let entry = gtk::Entry::new();
    crate::shortcuts::suspend_while_focused(&entry);
    let pstack = gtk::Stack::builder().hexpand(true).build();
    // abrir a caixa de caminho: foco e texto todo selecionado (Ctrl+V troca o caminho inteiro, como no Nemo).
    // Adiado para o próximo ciclo: no duplo clique, o soltar do botão cairia no campo e desfaria a seleção.
    let show_entry = {
        let (ps, ent, u) = (pstack.clone(), entry.clone(), ui.clone());
        Rc::new(move || {
            if let Some(p) = current(&u).and_then(|t| tab_path(&t)) { ent.set_text(&p.to_string_lossy()); }
            ps.set_visible_child_name("entry");
            let ent = ent.clone();
            glib::idle_add_local_once(move || { ent.grab_focus(); ent.select_region(0, -1); });
        })
    };
    // fechar a caixa devolve o foco à visão de arquivos (senão ele fica no campo escondido)
    let hide_entry = {
        let (ps, u) = (pstack.clone(), ui.clone());
        Rc::new(move || {
            ps.set_visible_child_name("crumbs");
            if let Some(t) = current(&u) {
                if let Some(w) = t.stack.visible_child() { w.grab_focus(); }
            }
        })
    };
    let b_tb_loc = {
        let (ps, show, hide) = (pstack.clone(), show_entry.clone(), hide_entry.clone());
        let b = flat_btn(&["edit-symbolic", "folder-symbolic"], Rc::new(move || {
            if ps.visible_child_name().as_deref() == Some("entry") { hide(); } else { show(); }
        }));
        b.set_tooltip_text(Some(&i18n::tr("tb_location")));
        b
    };
    for w in [&b_tb_back, &b_tb_fwd, &b_tb_up, &b_tb_refresh, &b_tb_computer, &b_tb_home, &b_tb_loc, &b_tb_new_folder, &b_tb_terminal] {
        nav.append(w);
    }
    tb_register("toggle-location", &b_tb_loc);
    pstack.add_named(&bc_scroll, Some("crumbs"));
    pstack.add_named(&entry, Some("entry"));
    pstack.add_css_class("gv-area");
    {
        let click = gtk::GestureClick::new();
        let show = show_entry.clone();
        click.connect_pressed(move |_, n, _, _| { if n == 2 { show(); } });
        pstack.add_controller(click);
        let (hide, u) = (hide_entry.clone(), ui.clone());
        entry.connect_activate(move |e| {
            navigate(&u, &gio::File::for_path(e.text().as_str()));
            hide();
        });
        let hide = hide_entry.clone();
        let esc = gtk::EventControllerKey::new();
        esc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape { hide(); glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        entry.add_controller(esc);
    }

    let views = gtk::Box::builder().spacing(2).halign(gtk::Align::End).build();
    for b in [&b_search, &b_hidden, &b_compact, &b_mode, &b_split] { views.append(b); }
    views.append(&b_tb_thumbs);
    let b_prefs = flat_btn(&["preferences-system-symbolic"], open_prefs.clone());
    views.append(&b_prefs);
    tb_register("hidden", &b_hidden);
    tb_register("prefs", &b_prefs);
    views.add_css_class("gv-area");

    let sb_cbs = sidebar::SidebarCallbacks {
        open_current: {
            let u = ui.clone();
            Rc::new(move |p| navigate(&u, &gio::File::for_path(p)))
        },
        open_new_tab: {
            let u = ui.clone();
            Rc::new(move |p| new_tab(&u, &p.to_string_lossy(), false))
        },
        open_new_window: Rc::new(|p| {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg(p).spawn();
            }
        }),
        refresh_sidebar: {
            let (s, p) = (side.clone(), paths.clone());
            Rc::new(move || sidebar::populate(&s, &p))
        },
    };
    sidebar::populate_with_callbacks(&side, &paths, Some(sb_cbs.clone()));
    {
        let (s, p) = (side.clone(), paths.clone());
        SIDE_REFRESH.with(|c| *c.borrow_mut() = Some(Rc::new(move || sidebar::populate(&s, &p))));
    }
    {
        // lateral acompanha os plugins (ativar/desativar, entradas dinâmicas como contas montadas)
        let (s, p) = (side.downgrade(), paths.clone());
        crate::plugins::subscribe(move || { let Some(s) = s.upgrade() else { return false }; sidebar::populate(&s, &p); true });
    }
    {
        let (w_ref, s_ref, p_ref) = (win.clone(), side.clone(), paths.clone());
        let act = gio::SimpleAction::new("edit-bookmarks", None);
        act.connect_activate(move |_, _| {
            let (s, p) = (s_ref.clone(), p_ref.clone());
            crate::bmeditor::open(&w_ref, Rc::new(move || sidebar::populate(&s, &p)));
        });
        win.add_action(&act);
    }

    let mon = gio::VolumeMonitor::get();
    {
        let (s1, p1, c1, u) = (side.clone(), paths.clone(), sb_cbs.clone(), ui.clone());
        mon.connect_mount_added(move |_, m| {
            sidebar::populate_with_callbacks(&s1, &p1, Some(c1.clone()));
            media_mounted(&u, m);
        });
    }
    {
        let (s2, p2, c2, u) = (side.clone(), paths.clone(), sb_cbs, ui.clone());
        mon.connect_mount_removed(move |_, m| {
            sidebar::populate_with_callbacks(&s2, &p2, Some(c2.clone()));
            if let Some(root) = m.root().path() { close_under(&u, &root); }
        });
    }
    {
        let u = ui.clone();
        mon.connect_volume_added(move |_, v| automount_volume(&u, v));
    }
    // mídia já inserida na inicialização também monta sozinha (se a preferência estiver ligada)
    for v in mon.volumes() { automount_volume(&ui, &v); }
    std::mem::forget(mon);
    {
        let u = ui.clone();
        side.connect_row_activated(move |_, row| {
            if let Some(Some(p)) = paths.borrow().get(row.index() as usize) { navigate(&u, &gio::File::for_path(p)); }
        });
    }
    let side_scroll = gtk::ScrolledWindow::builder().child(&side).width_request(200).vexpand(true).build();
    side_scroll.add_css_class("gv-area");
    side_scroll.add_css_class("gv-t-side");
    side_scroll.add_css_class("view");
    let b_side = toggle_btn(SIDE_HIDE, &i18n::tr("tip_side_hide"));
    b_side.set_active(true);
    let b_tree = toggle_btn(&["view-list-tree-symbolic", "view-tree-symbolic", "format-indent-more-symbolic"], &i18n::tr("tip_tree"));
    // modo árvore da lateral (raiz em "Pessoal" e no sistema de arquivos)
    {
        let u = ui.clone();
        let go: Rc<dyn Fn(PathBuf)> = Rc::new(move |p| navigate(&u, &gio::File::for_path(p)));
        let tree = sidetree::SideTree::new(go, ui.show_hidden.clone());
        let (sc, plain, u2) = (side_scroll.clone(), side.clone(), ui.clone());
        let apply = move |on: bool, tree: &Rc<sidetree::SideTree>| {
            if on {
                sc.set_child(Some(&tree.list));
                SIDE_TREE.with(|t| *t.borrow_mut() = Some(tree.clone()));
                if let Some(p) = current(&u2).and_then(|t| tab_path(&t)) { tree.show_path(&p); }
            } else {
                sc.set_child(Some(&plain));
                SIDE_TREE.with(|t| *t.borrow_mut() = None);
            }
        };
        if cfg.sidebar_tree { b_tree.set_active(true); apply(true, &tree); }
        b_tree.connect_toggled(move |b| {
            apply(b.is_active(), &tree);
            let mut c = Settings::load();
            c.sidebar_tree = b.is_active();
            c.save();
        });
    }
    let side_btns = gtk::Box::builder().spacing(2).build();
    side_btns.append(&b_side);
    side_btns.append(&b_tree);
    side_btns.add_css_class("gv-area");

    let scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&zoom));
    scale.set_width_request(150);
    scale.set_draw_value(false);
    scale.add_css_class("gv-zoom");
    {
        let tip_label = gtk::Label::new(None);
        let tip = gtk::Popover::builder().autohide(false).can_target(false).position(gtk::PositionType::Top).child(&tip_label).build();
        tip.set_parent(&scale);
        let t = tip.clone();
        scale.connect_destroy(move |_| t.unparent());
        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let sc = scale.clone();
        zoom.connect_value_changed(move |a| {
            tip_label.set_text(&format!("{} px", a.value() as i32));
            let span = (a.upper() - a.page_size() - a.lower()).max(1.0);
            let x = ((a.value() - a.lower()) / span * (sc.width() as f64 - 18.0) + 9.0) as i32;
            tip.set_pointing_to(Some(&gdk::Rectangle::new(x, 0, 1, sc.height())));
            tip.popup();
            if let Some(id) = timer.borrow_mut().take() { id.remove(); }
            let (t, tm) = (tip.clone(), timer.clone());
            *timer.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                t.popdown();
                tm.borrow_mut().take();
            }));
        });
    }
    let zoom_frame = gtk::Frame::new(None);
    zoom_frame.set_child(Some(&scale));
    let b_prev = toggle_btn(&["sidebar-show-right-symbolic", "document-preview-symbolic", "view-reveal-symbolic", "document-properties-symbolic"], &i18n::tr("tip_preview"));
    let zoom_box = gtk::Box::builder().spacing(6).halign(gtk::Align::End).build();
    zoom_box.append(&zoom_frame);
    zoom_box.append(&b_prev);
    let preview = gtk::Box::builder().width_request(320).vexpand(true).hexpand(false).build();
    preview.add_css_class("gv-t-icons");
    preview.append(&gtk::Label::builder().label(i18n::tr("preview_stub")).hexpand(true).wrap(true).build());
    preview.add_css_class("gv-area");
    preview.add_css_class("view");
    PREVIEW_BOX.with(|p| *p.borrow_mut() = Some(preview.clone()));

    let menubar = {
        let (u1, u2) = (ui.clone(), ui.clone());
        let (bs, bt, bp, bh) = (b_side.clone(), b_tree.clone(), b_prev.clone(), b_hidden.clone());
        let checked: Rc<dyn Fn(&str) -> bool> = Rc::new(move |k| match k {
            "hidden" => bh.is_active(),
            "sidebar" => bs.is_active(),
            "tree" => bt.is_active(),
            "preview" => bp.is_active(),
            "thumbs" => Settings::load().show_thumbnails,
            "menubar" => Settings::load().show_menubar,
            "statusbar" => Settings::load().show_statusbar,
            "split" => u2.b_split.is_active(),
            "view:list" => current(&u2).map_or(false, |t| t.list_view.get()),
            "view:compact" => current(&u2).map_or(false, |t| t.compact.get()),
            "view:grid" => current(&u2).map_or(true, |t| !t.list_view.get() && !t.compact.get()),
            _ => false,
        });
        crate::menubar::build(crate::menubar::Hooks { state: Rc::new(move || wa::menu_state(&u1)), checked })
    };
    menubar.add_css_class("gv-t-menu");
    menubar.set_visible(cfg.show_menubar);
    MENUBAR.with(|m| *m.borrow_mut() = Some(menubar.clone()));
    let act = |name: &str, f: Rc<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        win.add_action(&a);
    };
    { let mb = menubar.clone(); act("menubar", Rc::new(move || {
        let on = !mb.is_visible();
        mb.set_visible(on);
        let mut c = Settings::load();
        c.show_menubar = on;
        c.save();
    })); }
    { let w = win.clone(); act("close", Rc::new(move || w.close())); }
    let clip_set = |cut: bool| -> Rc<dyn Fn()> {
        let u = ui.clone();
        Rc::new(move || {
            if let Some(t) = current(&u) {
                let p = selected_paths(&t);
                set_clip(&u, p, cut);
            }
        })
    };
    let paste: Rc<dyn Fn()> = {
        let u = ui.clone();
        Rc::new(move || {
            if let Some(dest) = current(&u).and_then(|t| tab_path(&t)) { paste_into(&u, dest); }
        })
    };
    {
        // soltar arquivos (vindos da própria view, da lateral ou de outro programa): copia ou move
        let u = ui.clone();
        let a = gio::SimpleAction::new("drop-files", Some(&glib::VariantTy::new("(bsas)").unwrap()));
        a.connect_activate(move |_, v| {
            let Some((mv, dest, srcs)) = v.and_then(|v| v.get::<(bool, String, Vec<String>)>()) else { return };
            let dest = PathBuf::from(dest);
            let srcs: Vec<PathBuf> = srcs.into_iter().map(PathBuf::from).filter(|s| {
                // não faz sentido mover para onde já está, nem uma pasta para dentro dela mesma
                !(mv && s.parent() == Some(dest.as_path())) && !dest.starts_with(s)
            }).collect();
            if srcs.is_empty() { return; }
            // sem recarregar a pasta: o monitor do DirectoryList já atualiza a lista, sem piscar;
            // o que foi copiado/movido fica selecionado na pasta de destino (se ela estiver numa aba/painel)
            let (u2, d2) = (u.clone(), dest.clone());
            let on_done: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(move |paths| select_in_views_of(&u2, &d2, paths));
            transfer_recorded(&u, srcs, dest, mv, on_done);
        });
        win.add_action(&a);
    }
    {
        // Ctrl+Shift ao soltar: cria links simbólicos em `dest` e os seleciona (se a pasta estiver aberta)
        let u = ui.clone();
        let a = gio::SimpleAction::new("drop-link", Some(&glib::VariantTy::new("(sas)").unwrap()));
        a.connect_activate(move |_, v| {
            let Some((dest, srcs)) = v.and_then(|v| v.get::<(String, Vec<String>)>()) else { return };
            let dest = PathBuf::from(dest);
            let srcs: Vec<PathBuf> = srcs.into_iter().map(PathBuf::from).collect();
            let made = wa::create_links(&srcs, &dest);
            if !made.is_empty() {
                record_undo(&u, UndoOp { kind: UndoKind::Link, pairs: srcs.iter().cloned().zip(made.iter().cloned()).collect(), created_dir: false });
                select_in_views_of(&u, &dest, made);
            }
        });
        win.add_action(&a);
    }
    {
        // soltar URI remota (imagem/link do navegador): baixa para a pasta de destino e seleciona
        let u = ui.clone();
        let a = gio::SimpleAction::new("drop-urls", Some(&glib::VariantTy::new("(sas)").unwrap()));
        a.connect_activate(move |_, v| {
            let Some((dest, uris)) = v.and_then(|v| v.get::<(String, Vec<String>)>()) else { return };
            if uris.is_empty() { return; }
            download_recorded(&u, uris, PathBuf::from(dest), true);
        });
        win.add_action(&a);
    }
    {
        // Ordenar por / Agrupar por (menu Exibir e menu da área vazia): valem para a aba ativa e ficam lembrados por pasta
        let str_act = |name: &str, f: Rc<dyn Fn(&Rc<sorting::SortCtl>, String)>| {
            let u = ui.clone();
            let a = gio::SimpleAction::new(name, Some(&String::static_variant_type()));
            a.connect_activate(move |_, p| {
                let Some(s) = p.and_then(|v| v.get::<String>()) else { return };
                let Some(t) = current(&u) else { return };
                f(&t.sctl, s);
            });
            win.add_action(&a);
        };
        str_act("sort-role", Rc::new(|c, s| c.set_role(&s)));
        str_act("sort-order", Rc::new(|c, s| c.set_desc(s == "desc")));
        str_act("group-by", Rc::new(|c, s| c.set_group(sorting::Spec::group_from_key(&s))));
        let u = ui.clone();
        act("sort-folders-first", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let on = !t.sctl.folders_first.get();
            t.sctl.set_folders_first(on);
            let mut c = Settings::load(); c.folders_first = on; c.save();
        }));
        let u = ui.clone();
        act("sort-hidden-last", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let on = !t.sctl.hidden_last.get();
            t.sctl.set_hidden_last(on);
            let mut c = Settings::load(); c.hidden_last = on; c.save();
        }));
    }
    act("copy", clip_set(false));
    act("cut", clip_set(true));
    act("paste", paste);
    {
        let u = ui.clone();
        act("paste-link", Rc::new(move || {
            if let Some(dest) = current(&u).and_then(|t| tab_path(&t)) { paste_link_into(&u, dest); }
        }));
    }
    {
        // menu de contexto do breadcrumb: alvo = (verbo, caminho daquela pasta)
        let u = ui.clone();
        let a = gio::SimpleAction::new("crumb", Some(&glib::VariantTy::new("(ss)").unwrap()));
        a.connect_activate(move |_, v| {
            let Some((verb, path)) = v.and_then(|v| v.get::<(String, String)>()) else { return };
            let p = PathBuf::from(path);
            match verb.as_str() {
                "open" => navigate(&u, &gio::File::for_path(&p)),
                "tab" => { if favorites::is_dir(&p) { favorites::sync(); } new_tab(&u, &p.to_string_lossy(), false); }
                "window" => {
                    if favorites::is_dir(&p) { favorites::sync(); }
                    if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).arg(&p).spawn(); }
                }
                "terminal" => open_terminal_in(&p),
                "bookmark" => {
                    let mut bd = crate::bookmarks::BookmarksData::load();
                    if bd.add_bookmark(&p) { refresh_sidebar_hook(); }
                }
                "copy" => set_clip(&u, vec![p], false),
                "paste" => paste_into(&u, p),
                "paste-link" => paste_link_into(&u, p),
                "copy-path" => {
                    if let Some(d) = gdk::Display::default() { d.clipboard().set_text(&p.to_string_lossy()); }
                }
                "props" => {
                    let u2 = u.clone();
                    props::open(u.win.upcast_ref(), vec![p], Rc::new(move || {
                        if let Some(t) = current(&u2) { reload(&t); }
                    }));
                }
                _ => {}
            }
        });
        win.add_action(&a);
    }
    { let u = ui.clone(); act("trash", Rc::new(move || trash_selected(&u))); }
    {
        // tecla Delete: vai à lixeira, ou exclui de vez se "Ignorar a Lixeira…" estiver ligado
        let u = ui.clone();
        act("delete-key", Rc::new(move || {
            if Settings::load().delete_key_bypasses_trash {
                if let Some(t) = current(&u) {
                    let p = selected_paths(&t);
                    if !p.is_empty() && !remove_from_favorites(&t, &p) { confirm_delete(&u, p, &i18n::tr("cannot_undo")); }
                }
            } else {
                trash_selected(&u);
            }
        }));
    }
    { let u = ui.clone(); act("undo", Rc::new(move || do_undo_redo(&u, true))); }
    { let u = ui.clone(); act("redo", Rc::new(move || do_undo_redo(&u, false))); }
    {
        let u = ui.clone();
        act("delete", Rc::new(move || {
            if let Some(t) = current(&u) {
                let p = selected_paths(&t);
                if !p.is_empty() && !remove_from_favorites(&t, &p) { confirm_delete(&u, p, &i18n::tr("cannot_undo")); }
            }
        }));
    }
    {
        let u = ui.clone();
        act("rename", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let p = selected_paths(&t);
            if p.is_empty() { return; }
            // um item só: o nome vira um campo de edição no próprio lugar; vários: renomeação em lote
            if let [one] = p.as_slice() { if !t.adv.showing() { wa::inline_rename(&u, &t, one.clone()); return; } }
            // Renomear em massa com o monitor ligado gera 2 eventos por arquivo (temporário +
            // final): a vista repinta/reordena a cada um (a tela pisca) e a rajada já deixou o
            // monitor do DirectoryList morto, congelando a vista até o F5. Então desliga o
            // monitor dos painéis que mostram a pasta só durante a renomeação; religar recarrega
            // a pasta uma única vez, sem reload() extra por cima.
            let parent = p.first().and_then(|x| x.parent().map(|d| d.to_path_buf()));
            let panes: Vec<Rc<Tab>> = u.groups.borrow().iter().flat_map(|g| g.panes.borrow().clone())
                .filter(|t| tab_path(t) == parent).collect();
            let suspended = Rc::new(Cell::new(false));
            let on_start: Rc<dyn Fn()> = {
                let (panes, suspended) = (panes.clone(), suspended.clone());
                Rc::new(move || {
                    if suspended.replace(true) { return; }
                    for t in &panes { t.dir.set_monitored(false); }
                })
            };
            let restore: Rc<dyn Fn()> = {
                let (panes, suspended) = (panes.clone(), suspended.clone());
                Rc::new(move || {
                    if !suspended.replace(false) { return; }
                    for t in &panes { t.dir.set_monitored(true); }
                })
            };
            let (tab, u2, restore_done) = (t.clone(), u.clone(), restore.clone());
            bulk::open(u.win.upcast_ref(), p, on_start, Rc::new(move |pairs| {
                restore_done();
                record_undo(&u2, UndoOp { kind: UndoKind::Rename, pairs: pairs.clone(), created_dir: false });
                select_after(&tab, pairs.into_iter().map(|(_, d)| d).collect());
            }), restore);
        }));
    }
    {
        let u = ui.clone();
        act("compress", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let p = selected_paths(&t);
            if p.is_empty() { return; }
            let tab = t.clone();
            archive::compress(u.win.upcast_ref(), p, Rc::new(move |paths| { reload(&tab); select_after(&tab, paths); }));
        }));
    }
    {
        let u = ui.clone();
        let to_folder = false;
        act("extract", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let p = selected_paths(&t);
            if p.is_empty() { return; }
            let tab = t.clone();
            archive::extract(u.win.upcast_ref(), p, to_folder, Rc::new(move |paths| { reload(&tab); select_after(&tab, paths); }));
        }));
    }
    {
        let u = ui.clone();
        act("extract-to", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let p = selected_paths(&t);
            if p.is_empty() { return; }
            let tab = t.clone();
            archive::extract(u.win.upcast_ref(), p, true, Rc::new(move |paths| { reload(&tab); select_after(&tab, paths); }));
        }));
    }
    { let u = ui.clone(); act("split", Rc::new(move || toggle_split(&u))); }
    {
        let u = ui.clone();
        act("open", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let ps = selected_paths(&t);
            if let [p] = ps.as_slice() {
                if let Some(id) = crate::network::entry_id(p) { open_network_entry(&u, &id); return; }
                if p.is_dir() { navigate(&u, &gio::File::for_path(p)); return; }
            }
            for p in ps.iter().filter(|p| !p.is_dir()) {
                let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(p).uri(), gio::AppLaunchContext::NONE);
            }
        }));
    }
    {
        // Abrir com um aplicativo da lista do submenu (alvo = id do .desktop)
        let u = ui.clone();
        let a = gio::SimpleAction::new("open-with", Some(&String::static_variant_type()));
        a.connect_activate(move |_, v| {
            let Some(id) = v.and_then(|v| v.get::<String>()) else { return };
            let Some(t) = current(&u) else { return };
            let ps = selected_paths(&t);
            if let Some(app) = openwith::app_by_id(&id) { openwith::launch(Some(u.win.upcast_ref()), &app, &ps); }
        });
        win.add_action(&a);
    }
    {
        let u = ui.clone();
        act("open-with-other", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let ps = selected_paths(&t);
            openwith::dialog(u.win.upcast_ref(), ps);
        }));
    }
    {
        let u = ui.clone();
        act("run-terminal", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            for p in selected_paths(&t).iter().take(1) { run_in_terminal(p); }
        }));
    }
    {
        let u = ui.clone();
        act("open-tab", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            for p in selected_paths(&t).iter().filter(|p| p.is_dir()) { new_tab(&u, &p.to_string_lossy(), false); }
        }));
    }
    {
        let u = ui.clone();
        {
        let u = ui.clone();
        act("open-terminal", Rc::new(move || {
            if let Some(t) = current(&u) {
                let sel = selected_paths(&t);
                let dir_path = match sel.as_slice() { [p] if p.is_dir() => Some(p.clone()), _ => tab_path(&t) };
                if let Some(dir_path) = dir_path { open_terminal_in(&dir_path); }
            }
        }));
    }
    {
        let u = ui.clone();
        act("copy-to", Rc::new(move || {
            if let Some(t) = current(&u) {
                let p = selected_paths(&t);
                set_clip(&u, p, false);
            }
        }));
    }
    {
        let u = ui.clone();
        act("move-to", Rc::new(move || {
            if let Some(t) = current(&u) {
                let p = selected_paths(&t);
                set_clip(&u, p, true);
            }
        }));
    }
    act("props", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let mut p = selected_paths(&t);
            if p.is_empty() { if let Some(d) = tab_path(&t) { p = vec![d]; } }
            if p.is_empty() { return; }
            let tab = t.clone();
            props::open(u.win.upcast_ref(), p, Rc::new(move || reload(&tab)));
        }));
    }
    act("new-tab", new_tab_here.clone());
    act("close-tab", close_current);
    act("prefs", open_prefs.clone());
    act("back", back);
    act("forward", fwd);
    act("up", up);
    {
        let u = ui.clone();
        {
        let bh = b_hidden.clone();
        act("toggle-hidden", Rc::new(move || bh.set_active(!bh.is_active())));
    }
    act("refresh", Rc::new(move || {
            if let Some(t) = current(&u) {
                reload(&t);
            }
        }));
    }
    crate::shortcuts::apply(app);

    let top_sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
    let bot_sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
    status.set_valign(gtk::Align::Center);
    let bot_members: Vec<gtk::Widget> = vec![side_btns.clone().upcast(), status.clone().upcast(), zoom_box.clone().upcast()];
    let bottom_h = Rc::new(Cell::new(cfg.bottom_height));
    let apply: Rc<dyn Fn(i32)> = {
        let mm = bot_members.clone();
        Rc::new(move |h: i32| { for w in &mm { w.set_height_request(h); } })
    };
    if cfg.bottom_height > 0 { apply(cfg.bottom_height); }
    let handle = || {
        let hd = gtk::Box::builder().height_request(3).margin_bottom(3).hexpand(true).build();
        hd.set_cursor_from_name(Some("ns-resize"));
        let start = Rc::new(Cell::new(0));
        let drag = gtk::GestureDrag::new();
        {
            let (s, bh, w) = (start.clone(), bottom_h.clone(), bot_members[0].clone());
            drag.connect_drag_begin(move |_, _, _| s.set(if bh.get() > 0 { bh.get() } else { w.height() }));
        }
        {
            let (s, bh, ap) = (start.clone(), bottom_h.clone(), apply.clone());
            drag.connect_drag_update(move |_, _, dy| {
                let h = (s.get() as f64 - dy).clamp(28.0, 96.0) as i32;
                bh.set(h);
                ap(h);
            });
        }
        hd.add_controller(drag);
        let reset = gtk::GestureClick::new();
        {
            let (bh, ap) = (bottom_h.clone(), apply.clone());
            reset.connect_pressed(move |_, n, _, _| { if n == 2 { bh.set(0); ap(-1); } });
        }
        hd.add_controller(reset);
        hd
    };
    // cada área vai dentro de um ShapedBin: com os cantos "do tema" ele não altera nada; com cantos personalizados
    // recorta a área com a forma do preset escolhido
    let nav_w = corners::ShapedBin::new(&nav, "toolbar");
    let pstack_w = corners::ShapedBin::new(&pstack, "pathbar");
    let views_w = corners::ShapedBin::new(&views, "views");
    let side_scroll_w = corners::ShapedBin::new(&side_scroll, "sidebar");
    let side_btns_w = corners::ShapedBin::new(&side_btns, "sidebar_buttons");
    let preview_w = corners::ShapedBin::new(&preview, "preview");
    let nb_w = corners::ShapedBin::new(&nb, "files");
    let zoom_w = corners::ShapedBin::new(&zoom_box, "zoom");
    corners::apply_all(&cfg);
    TB_BOXES.with(|b| *b.borrow_mut() = Some((nav.clone(), views.clone())));
    apply_toolbar_layout();
    setup_toolbar_dnd(&nav_w, &views_w);
    let vbox = || gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(0).build();
    let hbox = || gtk::Box::builder().spacing(6).build();
    let (nav_left, nav_main, btns_left, btns_main) = (hbox(), hbox(), hbox(), hbox());
    nav_left.append(&nav_w);
    btns_left.append(&side_btns_w);
    let left = vbox();
    left.append(&nav_left);
    left.append(&side_scroll_w);
    left.append(&handle());
    left.append(&btns_left);
    let (views_main, views_right, zoom_main, zoom_right) = (hbox(), hbox(), hbox(), hbox());
    views_main.append(&views_w);
    zoom_main.append(&zoom_w);
    let (top_mid, bot_mid) = (hbox(), hbox());
    top_mid.append(&nav_main);
    top_mid.append(&pstack_w);
    top_mid.append(&views_main);
    bot_mid.append(&btns_main);
    bot_mid.append(&status);
    bot_mid.append(&zoom_main);
    for w in [nav_w.upcast_ref::<gtk::Widget>(), pstack_w.upcast_ref(), views_w.upcast_ref()] { top_sg.add_widget(w); }
    for w in [side_btns_w.upcast_ref::<gtk::Widget>(), status.upcast_ref(), zoom_w.upcast_ref()] { bot_sg.add_widget(w); }
    for w in [nav.upcast_ref::<gtk::Widget>(), pstack.upcast_ref(), views.upcast_ref(), side_scroll.upcast_ref(),
              nb.upcast_ref(), preview.upcast_ref(), side_btns.upcast_ref()] {
        w.set_overflow(gtk::Overflow::Hidden);
    }
    let mid = vbox();
    mid.append(&top_mid);
    mid.append(&nb_w);
    mid.append(&handle());
    mid.append(&bot_mid);
    let right = vbox();
    right.append(&views_right);
    right.append(&preview_w);
    right.append(&handle());
    right.append(&zoom_right);
    right.set_visible(false);
    for w in [nav_left.upcast_ref::<gtk::Widget>(), top_mid.upcast_ref(), views_right.upcast_ref()] { w.set_margin_bottom(6); }
    for w in [side_scroll_w.upcast_ref::<gtk::Widget>(), nb_w.upcast_ref(), preview_w.upcast_ref()] { w.set_margin_bottom(3); }
    let inner = gtk::Paned::builder().start_child(&mid).end_child(&right).wide_handle(true)
        .resize_start_child(true).resize_end_child(false).shrink_start_child(false).shrink_end_child(false).build();
    let outer = gtk::Paned::builder().start_child(&left).end_child(&inner).position(210).wide_handle(true)
        .resize_start_child(false).shrink_start_child(false).shrink_end_child(false).vexpand(true).build();
    inner.add_css_class("gv-paned");
    outer.add_css_class("gv-paned");
    {
        let (l, o, last) = (left.clone(), outer.clone(), Rc::new(Cell::new(210)));
        let (n, nl, nm, sb, bl, bm) = (nav_w.clone(), nav_left.clone(), nav_main.clone(), side_btns_w.clone(), btns_left.clone(), btns_main.clone());
        b_side.connect_toggled(move |b| {
            let on = b.is_active();
            set_icons(b, if on { SIDE_HIDE } else { SIDE_SHOW }, &if on { i18n::tr("tip_side_hide") } else { i18n::tr("tip_side_show") });
            if !on { last.set(o.position()); }
            l.set_visible(on);
            reparent(&n, if on { &nl } else { &nm });
            reparent(&sb, if on { &bl } else { &bm });
            if on { o.set_position(last.get()); }
        });
    }
    {
        let (r, v, z, u_prev) = (right.clone(), views_w.clone(), zoom_w.clone(), ui.clone());
        let (vm, vr, zm, zr) = (views_main.clone(), views_right.clone(), zoom_main.clone(), zoom_right.clone());
        b_prev.connect_toggled(move |b| {
            let on = b.is_active();
            r.set_visible(on);
            reparent(&v, if on { &vr } else { &vm });
            reparent(&z, if on { &zr } else { &zm });
            if on { refresh_preview_now(&u_prev); }
            else { PREVIEW_BOX.with(|p| { if let Some(pb) = p.borrow().as_ref() { while let Some(c) = pb.first_child() { pb.remove(&c); } } }); }
        });
    }
    if !cfg.show_sidebar { b_side.set_active(false); }
    if cfg.show_preview { b_prev.set_active(true); }

    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6)
        .margin_start(6).margin_end(6).margin_top(6).margin_bottom(6).build();
    root.append(&menubar);
    root.append(&outer);
    {
        let bh = bottom_h.clone();
        let (u, bs, bp, mb) = (ui.clone(), b_side.clone(), b_prev.clone(), menubar.clone());
        win.connect_close_request(move |w| {
            let mut c = Settings::load();
            c.maximized = w.is_maximized();
            if !c.maximized { let (ww, hh) = w.default_size(); c.window_width = ww; c.window_height = hh; }
            c.zoom = u.zoom.value();
            c.bottom_height = bh.get();
            c.list_view = u.b_mode.is_active();
            c.show_sidebar = bs.is_active();
            c.show_preview = bp.is_active();
            c.show_menubar = mb.is_visible();
            if let Some(p) = current(&u).and_then(|t| tab_path(&t)) { c.last_folder = p.to_string_lossy().into_owned(); }
            c.save();
            u.folders.borrow().save(); // memória de modo e zoom por pasta
            glib::Propagation::Proceed
        });
    }
    wa::register(&ui, &win, wa::Handles {
        b_side: b_side.clone(), b_prev: b_prev.clone(), b_tree: b_tree.clone(), b_loc: b_tb_loc.clone(), b_thumbs: b_tb_thumbs.clone(),
        status: status.clone(), open_prefs: open_prefs.clone(),
    });
    win.set_child(Some(&root));
    refresh_grids(&ui);
    let session: Vec<Vec<String>> = if arg.is_none() && cfg.restore_tabs {
        cfg.session_tabs.iter()
            .map(|g| g.iter().filter(|p| Path::new(p).is_dir()).cloned().collect::<Vec<_>>())
            .filter(|g| !g.is_empty()).collect()
    } else { vec![] };
    if !session.is_empty() {
        ui.restoring.set(true);
        for group in &session {
            new_tab(&ui, &group[0], true);
            if group.len() > 1 {
                toggle_split(&ui);
                navigate(&ui, &gio::File::for_path(&group[1]));
                if let Some(g) = current_group(&ui) { activate_pane(&ui, &g, 0); }
            }
        }
        let active = cfg.session_active.min(session.len() - 1);
        ui.nb.set_current_page(Some(active as u32));
        refresh_search_capture(&ui);
        if let Some(c) = current(&ui) { sync_chrome(&ui, &c); }
        ui.restoring.set(false);
        save_session(&ui);
    } else {
        new_tab(&ui, path, true);
        if cfg.always_dual_pane { toggle_split(&ui); if let Some(g) = current_group(&ui) { activate_pane(&ui, &g, 0); } }
    }
    if !select.is_empty() { if let Some(t) = current(&ui) { select_after(&t, select); } }
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_arg_by_terminal() {
        assert_eq!(exec_arg_for("konsole").as_deref(), Some("-e"));
        assert_eq!(exec_arg_for("/usr/bin/gnome-terminal").as_deref(), Some("--"));
        assert_eq!(exec_arg_for("xfce4-terminal").as_deref(), Some("-x"));
        assert_eq!(exec_arg_for("mate-terminal").as_deref(), Some("-x"));
        assert_eq!(exec_arg_for("kitty"), None);
        assert_eq!(exec_arg_for("xdg-terminal-exec"), None);
        // terminal desconhecido (ex.: o configurado na sessão) cai no "-e" de sempre
        assert_eq!(exec_arg_for("velocitty").as_deref(), Some("-e"));
    }

    #[test]
    fn undo_redo_rename_swap_and_partial() {
        let dir = std::env::temp_dir().join(format!("gaveta-undo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        // troca feita pela renomeação em lote: a→b e b→a (conteúdos trocados)
        std::fs::write(&a, "era-b").unwrap();
        std::fs::write(&b, "era-a").unwrap();
        let op = UndoOp { kind: UndoKind::Rename, pairs: vec![(a.clone(), b.clone()), (b.clone(), a.clone())], created_dir: false };
        let (done, failed, _, errors) = apply_undo_op(&op, true).expect("desfazer a troca");
        assert!(failed.is_none() && errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "era-a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "era-b");
        let (_, failed, _, errors) = apply_undo_op(&done, false).expect("refazer a troca");
        assert!(failed.is_none() && errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "era-b");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "era-a");

        // parcial: um destino ocupado por fora fica na pilha, o outro desfaz
        let (c, d, e) = (dir.join("c.txt"), dir.join("d.txt"), dir.join("e.txt"));
        std::fs::write(&c, "c").unwrap();
        std::fs::write(&e, "e").unwrap(); // ocupando o destino do desfazer de e→d... pares abaixo
        let op = UndoOp { kind: UndoKind::Rename, pairs: vec![(c.clone(), d.clone()), (e.clone(), dir.join("f.txt"))], created_dir: false };
        // estado após renomear: d (era c) e f (era e); um novo e.txt apareceu por fora
        std::fs::rename(&c, &d).unwrap();
        std::fs::rename(&e, dir.join("f.txt")).unwrap();
        std::fs::write(&e, "novo").unwrap();
        let (done, failed, _, errors) = apply_undo_op(&op, true).expect("desfazer parcial");
        assert_eq!(done.pairs.len(), 1);
        assert_eq!(failed.expect("falho continua na pilha").pairs.len(), 1);
        assert_eq!(errors.len(), 1);
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "c");
        assert_eq!(std::fs::read_to_string(&e).unwrap(), "novo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ini_value_reads_sections() {
        let kde = "[General]\nTerminalApplication=flatpak run org.exemplo.Terminal\nTerminalService=org.exemplo.Terminal.desktop\n[Outro]\nTerminalApplication=errado\n";
        assert_eq!(ini_value(kde, Some("General"), "TerminalApplication").as_deref(), Some("flatpak run org.exemplo.Terminal"));
        assert_eq!(ini_value(kde, Some("General"), "TerminalService").as_deref(), Some("org.exemplo.Terminal.desktop"));
        assert_eq!(ini_value(kde, Some("General"), "NaoExiste"), None);
        let helpers = "WebBrowser=firefox\nTerminalEmulator=xfce4-terminal\n";
        assert_eq!(ini_value(helpers, None, "TerminalEmulator").as_deref(), Some("xfce4-terminal"));
    }

    #[test]
    fn split_cmd_keeps_fixed_args() {
        assert_eq!(split_cmd("flatpak run org.exemplo.Terminal"),
            Some(("flatpak".to_string(), vec!["run".to_string(), "org.exemplo.Terminal".to_string()])));
        assert_eq!(split_cmd("konsole"), Some(("konsole".to_string(), vec![])));
        assert_eq!(split_cmd(""), None);
    }
}
