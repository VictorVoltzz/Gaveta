// Busca avançada (como a do Nemo): "Pesquisar por arquivos" (nome) + "Contendo" (conteúdo), cada campo com
// maiúsculas/minúsculas e expressão regular; a de nome também pode ser recursiva. Resultados em lista com as
// colunas Nome, Local e Data de modificação, todas ordenáveis. A busca roda numa thread e entrega em lotes.
use crate::i18n;
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use regex::{Regex, RegexBuilder};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};

struct Hit { path: PathBuf, is_dir: bool, mtime: i64 }

struct Query {
    name: Matcher,
    content: Matcher,
    recursive: bool,
    hidden: bool,
}

#[derive(Clone)]
enum Matcher { Any, Text { needle: String, case: bool }, Rx(Regex) }

impl Matcher {
    fn is_any(&self) -> bool { matches!(self, Matcher::Any) }
    fn test(&self, hay: &str) -> bool {
        match self {
            Matcher::Any => true,
            Matcher::Text { needle, case: true } => hay.contains(needle.as_str()),
            Matcher::Text { needle, case: false } => hay.to_lowercase().contains(needle.as_str()),
            Matcher::Rx(r) => r.is_match(hay),
        }
    }
}

fn matcher(text: &str, case: bool, regex: bool) -> Result<Matcher, regex::Error> {
    if text.is_empty() { return Ok(Matcher::Any); }
    if regex { return RegexBuilder::new(text).case_insensitive(!case).build().map(Matcher::Rx); }
    Ok(Matcher::Text { needle: if case { text.to_string() } else { text.to_lowercase() }, case })
}

fn file_matches_content(p: &Path, m: &Matcher) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(p) else { return false };
    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 { return false; }
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    // lê só o começo primeiro: binário (byte nulo) é descartado sem ler o resto
    let mut buf = vec![0u8; 8192];
    let Ok(n) = f.read(&mut buf) else { return false };
    buf.truncate(n);
    if buf.contains(&0) { return false; }
    if f.read_to_end(&mut buf).is_err() { return false; }
    m.test(&String::from_utf8_lossy(&buf))
}

fn run(root: PathBuf, q: Query, cancel: Arc<AtomicBool>, tx: futures_channel::mpsc::UnboundedSender<Vec<Hit>>) {
    let mut stack = vec![root];
    let mut batch: Vec<Hit> = vec![];
    let mut last = Instant::now();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if cancel.load(Ordering::Relaxed) { return; }
            let name = e.file_name().to_string_lossy().into_owned();
            if !q.hidden && name.starts_with('.') { continue; }
            let Ok(ft) = e.file_type() else { continue };
            let path = e.path();
            let is_dir = ft.is_dir();
            if is_dir && q.recursive { stack.push(path.clone()); } // symlinks de pasta não são seguidos (evita ciclos)
            if !q.name.test(&name) { continue; }
            if !q.content.is_any() && (is_dir || !file_matches_content(&path, &q.content)) { continue; }
            let mtime = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            batch.push(Hit { path, is_dir: is_dir && !ft.is_symlink() || is_dir, mtime });
            if batch.len() >= 60 || last.elapsed() > Duration::from_millis(150) {
                if tx.unbounded_send(std::mem::take(&mut batch)).is_err() { return; }
                last = Instant::now();
            }
        }
    }
    if !batch.is_empty() { let _ = tx.unbounded_send(batch); }
}

fn info_for(h: &Hit) -> gio::FileInfo {
    let info = gio::FileInfo::new();
    let name = h.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    info.set_name(&name);
    info.set_display_name(&name);
    info.set_is_symlink(false); // exigido por FileIcon::bind_info
    info.set_file_type(if h.is_dir { gio::FileType::Directory } else { gio::FileType::Regular });
    let icon: gio::Icon = if h.is_dir { gio::ThemedIcon::new("folder").upcast() } else {
        let (ct, _) = gio::content_type_guess(Some(&h.path), &[]);
        // o tipo MIME é o que habilita a miniatura (FileIcon::bind_info só gera para itens com content-type)
        info.set_content_type(&ct);
        gio::content_type_get_icon(&ct)
    };
    info.set_icon(&icon);
    if let Ok(dt) = glib::DateTime::from_unix_local(h.mtime) { info.set_modification_date_time(&dt); }
    if let Ok(m) = std::fs::metadata(&h.path) { info.set_size(m.len() as i64); }
    info.set_attribute_object("standard::file", &gio::File::for_path(&h.path));
    info
}

fn path_of(info: &gio::FileInfo) -> Option<PathBuf> {
    info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path())
}

fn location_text(p: &Path) -> String {
    let parent = p.parent().unwrap_or(Path::new("/"));
    let home = glib::home_dir();
    match parent.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.to_string_lossy()),
        Err(_) => parent.to_string_lossy().into_owned(),
    }
}

pub struct AdvSearch {
    pub bar: gtk::Box,
    pub results: gtk::ScrolledWindow,
    pub sel: gtk::MultiSelection,
    store: gio::ListStore,
    name_entry: gtk::Entry,
    content_entry: gtk::Entry,
    name_case: gtk::ToggleButton,
    name_rx: gtk::ToggleButton,
    content_case: gtk::ToggleButton,
    content_rx: gtk::ToggleButton,
    recursive: gtk::ToggleButton,
    status: gtk::Label,
    stack: gtk::Stack,
    restore: Rc<dyn Fn() -> String>,
    root: Rc<dyn Fn() -> Option<PathBuf>>,
    show_hidden: Rc<Cell<bool>>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
    debounce: RefCell<Option<glib::SourceId>>,
    generation: Cell<u64>,
    open: bool_cell::Flag,
}

mod bool_cell { pub type Flag = std::cell::Cell<bool>; }

fn toggle(label: &str, tip: &str) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::with_label(label);
    b.set_tooltip_text(Some(tip));
    b.add_css_class("flat");
    b
}

impl AdvSearch {
    // `open_item(caminho, mostrar_na_pasta)`; `request_close`: o Esc nos campos pede para fechar a busca.
    pub fn new(
        stack: &gtk::Stack,
        root: Rc<dyn Fn() -> Option<PathBuf>>,
        show_hidden: Rc<Cell<bool>>,
        restore: Rc<dyn Fn() -> String>,
        open_item: Rc<dyn Fn(PathBuf, bool)>,
        request_close: Rc<dyn Fn()>,
        zoom: gtk::Adjustment,
        hue: gtk::Adjustment,
    ) -> Rc<AdvSearch> {
        let grid = gtk::Grid::builder().row_spacing(6).column_spacing(6).margin_start(8).margin_end(8).margin_top(8).margin_bottom(6).build();
        let mk_entry = || { let e = gtk::Entry::builder().hexpand(true).build(); e.set_icon_from_icon_name(gtk::EntryIconPosition::Secondary, Some("system-search-symbolic")); crate::shortcuts::suspend_while_focused(&e); e };
        let (name_entry, content_entry) = (mk_entry(), mk_entry());
        let lbl = |k: &str| gtk::Label::builder().label(i18n::tr(k)).xalign(1.0).build();
        let (name_case, name_rx, content_case, content_rx) = (
            toggle("Aa", &i18n::tr("tip_case")), toggle(".*", &i18n::tr("tip_regex")),
            toggle("Aa", &i18n::tr("tip_case")), toggle(".*", &i18n::tr("tip_regex")),
        );
        let recursive = toggle("", &i18n::tr("tip_recursive"));
        recursive.set_child(Some(&gtk::Image::from_gicon(&crate::icons::themed(&["go-down-symbolic", "pan-down-symbolic"], true))));
        recursive.set_active(true); // como no Nemo, a busca recursiva já vem ligada
        grid.attach(&lbl("adv_search_files"), 0, 0, 1, 1);
        grid.attach(&name_entry, 1, 0, 1, 1);
        grid.attach(&name_case, 2, 0, 1, 1);
        grid.attach(&name_rx, 3, 0, 1, 1);
        grid.attach(&recursive, 4, 0, 1, 1);
        grid.attach(&lbl("adv_containing"), 0, 1, 1, 1);
        grid.attach(&content_entry, 1, 1, 1, 1);
        grid.attach(&content_case, 2, 1, 1, 1);
        grid.attach(&content_rx, 3, 1, 1, 1);
        let status = gtk::Label::builder().xalign(0.0).margin_start(10).margin_bottom(4).build();
        status.add_css_class("dim-label");
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bar.append(&grid);
        bar.append(&status);
        bar.set_visible(false);

        // lista de resultados
        let store = gio::ListStore::new::<gio::FileInfo>();
        let sort_model = gtk::SortListModel::new(Some(store.clone()), None::<gtk::Sorter>);
        let selection = gtk::MultiSelection::new(Some(sort_model.clone()));
        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.set_show_row_separators(false);
        sort_model.set_sorter(view.sorter().as_ref());
        let cmp_str = |f: fn(&gio::FileInfo) -> String| {
            gtk::CustomSorter::new(move |a, b| {
                let (a, b) = (a.downcast_ref::<gio::FileInfo>().map(f).unwrap_or_default(), b.downcast_ref::<gio::FileInfo>().map(f).unwrap_or_default());
                a.to_lowercase().cmp(&b.to_lowercase()).into()
            })
        };
        let popover = crate::ctxmenu::new_popover(&view);
        let current: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let group = gio::SimpleActionGroup::new();
        for (name, reveal) in [("open", false), ("reveal", true)] {
            let (cur, cb) = (current.clone(), open_item.clone());
            let a = gio::SimpleAction::new(name, None);
            a.connect_activate(move |_, _| { if let Some(p) = cur.borrow().clone() { cb(p, reveal); } });
            group.add_action(&a);
        }
        view.insert_action_group("res", Some(&group));
        let pop_destroy = popover.clone();
        view.connect_destroy(move |_| pop_destroy.unparent());

        // botão direito: menu de contexto completo dos selecionados (o mesmo da lista principal,
        // via ações win.* que leem a seleção da busca) + "Abrir pasta que contém"
        let attach_menu = {
            let (pop, cur, sel) = (popover.clone(), current.clone(), selection.clone());
            Rc::new(move |cell: &gtk::Widget, info: &gio::FileInfo| {
                let (pop, cur, sel, p) = (pop.clone(), cur.clone(), sel.clone(), path_of(info));
                let g = gtk::GestureClick::builder().button(3).build();
                let cell_w = cell.downgrade();
                g.connect_pressed(move |g, _, x, y| {
                    let (Some(p), Some(cell)) = (p.clone(), cell_w.upgrade()) else { return };
                    g.set_state(gtk::EventSequenceState::Claimed);
                    // clicar com o direito fora da seleção seleciona só este item, como na lista
                    let pos = (0..sel.n_items()).find(|&i| sel.item(i).and_downcast::<gio::FileInfo>()
                        .and_then(|i| path_of(&i)).as_ref() == Some(&p));
                    if let Some(pos) = pos { if !sel.is_selected(pos) { sel.select_item(pos, true); } }
                    *cur.borrow_mut() = Some(p);
                    let bits = sel.selection();
                    let files: Vec<gio::FileInfo> = (0..bits.size() as u32)
                        .filter_map(|n| sel.item(bits.nth(n)).and_downcast::<gio::FileInfo>()).collect();
                    let mut sections = crate::menu::build(&files, &[]);
                    if files.len() == 1 {
                        use crate::{ctxmenu::Entry, menu::icon_for};
                        if let Some(first) = sections.first_mut() {
                            first.push(Entry::new(i18n::tr("open_containing"), icon_for(&["folder-open", "folder"]), "res.reveal"));
                        }
                    }
                    crate::ctxmenu::set_sections(&pop, sections);
                    if let Some(b) = cell.compute_bounds(pop.parent().as_ref().unwrap_or(&cell)) {
                        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new((b.x() + x as f32) as i32, (b.y() + y as f32) as i32, 1, 1)));
                    }
                    pop.popup();
                });
                cell.add_controller(g);
            })
        };

        let column = |title: String, expand: bool, sorter: gtk::CustomSorter, build: Rc<dyn Fn(&gtk::ListItem) -> gtk::Widget>, bind: Rc<dyn Fn(&gtk::Widget, &gio::FileInfo)>| {
            let f = gtk::SignalListItemFactory::new();
            let b2 = build.clone();
            f.connect_setup(move |_, item| { let item = item.downcast_ref::<gtk::ListItem>().unwrap(); item.set_child(Some(&b2(item))); });
            let am = attach_menu.clone();
            f.connect_bind(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                let (Some(w), Some(info)) = (item.child(), item.item().and_downcast::<gio::FileInfo>()) else { return };
                bind(&w, &info);
                // o gesto antigo (de outro item) continua anexado: o caminho vem do `current` atualizado a cada clique
                am(&w, &info);
            });
            f.connect_unbind(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                if let Some(icon) = item.child().and_then(|w| w.first_child()).and_downcast::<crate::icon::FileIcon>() { icon.cancel(); }
                if let Some(w) = item.child() { for c in w.observe_controllers().iter::<glib::Object>().flatten() { if let Some(g) = c.downcast_ref::<gtk::GestureClick>() { if g.button() == 3 { w.remove_controller(g); } } } }
            });
            let col = gtk::ColumnViewColumn::new(Some(&title), Some(f));
            col.set_sorter(Some(&sorter));
            col.set_expand(expand);
            col.set_resizable(true);
            view.append_column(&col);
        };
        column(i18n::tr("col_name"), true, cmp_str(|i| i.display_name().to_string()),
            {
                // mesmo ícone da lista principal: miniaturas e tamanho que acompanha o zoom
                let (zoom, hue) = (zoom.clone(), hue.clone());
                Rc::new(move |_| {
                    let b = gtk::Box::builder().spacing(8).build();
                    let icon = crate::icon::FileIcon::new_list(&zoom, &hue);
                    icon.set_valign(gtk::Align::Center);
                    b.append(&icon);
                    b.append(&gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
                    b.upcast()
                })
            },
            Rc::new(|w, info| {
                if let (Some(icon), Some(l)) = (w.first_child().and_downcast::<crate::icon::FileIcon>(), w.last_child().and_downcast::<gtk::Label>()) {
                    icon.bind_info(info);
                    l.set_text(&info.display_name());
                }
            }));
        column(i18n::tr("col_location"), true, cmp_str(|i| path_of(i).map(|p| location_text(&p)).unwrap_or_default()),
            Rc::new(|_| gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build().upcast()),
            Rc::new(|w, info| { if let Some(l) = w.downcast_ref::<gtk::Label>() { l.set_text(&path_of(info).map(|p| location_text(&p)).unwrap_or_default()); } }));
        let by_date = gtk::CustomSorter::new(|a, b| {
            let t = |o: &glib::Object| o.downcast_ref::<gio::FileInfo>().and_then(|i| i.modification_date_time()).map_or(0, |d| d.to_unix());
            t(a).cmp(&t(b)).into()
        });
        column(i18n::tr("col_mod_date"), false, by_date,
            Rc::new(|_| gtk::Label::builder().xalign(0.0).build().upcast()),
            Rc::new(|w, info| { if let Some(l) = w.downcast_ref::<gtk::Label>() { l.set_text(&i18n::format_date(info.modification_date_time())); } }));
        {
            let (sel, cb) = (selection.clone(), open_item.clone());
            view.connect_activate(move |_, pos| {
                if let Some(p) = sel.item(pos).and_downcast::<gio::FileInfo>().and_then(|i| path_of(&i)) { cb(p, false); }
            });
        }
        let results = gtk::ScrolledWindow::builder().child(&view).vexpand(true).build();

        let s = Rc::new(AdvSearch {
            bar, results, sel: selection, store, name_entry, content_entry, name_case, name_rx, content_case, content_rx, recursive, status,
            stack: stack.clone(), restore, root, show_hidden,
            cancel: RefCell::new(None), debounce: RefCell::new(None), generation: Cell::new(0), open: Cell::new(false),
        });
        // refaz a busca ao mudar texto ou opções (com pequena pausa), Enter busca na hora, Esc fecha
        for e in [&s.name_entry, &s.content_entry] {
            let w = Rc::downgrade(&s);
            e.connect_changed(move |_| if let Some(s) = w.upgrade() { s.schedule(300); });
            let w = Rc::downgrade(&s);
            e.connect_activate(move |_| if let Some(s) = w.upgrade() { s.schedule(0); });
            let key = gtk::EventControllerKey::new();
            let rc = request_close.clone();
            key.connect_key_pressed(move |_, k, _, _| { if k == gtk::gdk::Key::Escape { rc(); glib::Propagation::Stop } else { glib::Propagation::Proceed } });
            e.add_controller(key);
        }
        for b in [&s.name_case, &s.name_rx, &s.content_case, &s.content_rx, &s.recursive] {
            let w = Rc::downgrade(&s);
            b.connect_toggled(move |_| if let Some(s) = w.upgrade() { s.schedule(0); });
        }
        s
    }

    pub fn is_open(&self) -> bool { self.open.get() }

    // Resultados visíveis (busca aberta e com consulta): é a seleção deles que vale para
    // Ctrl+A, copiar, excluir, legenda etc., não a da pasta escondida atrás.
    pub fn showing(&self) -> bool {
        self.open.get() && self.stack.visible_child_name().as_deref() == Some("search")
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let bits = self.sel.selection();
        (0..bits.size() as u32)
            .filter_map(|n| self.sel.item(bits.nth(n)).and_downcast::<gio::FileInfo>())
            .filter_map(|i| path_of(&i))
            .collect()
    }

    // Refaz a busca (ex. depois de excluir/renomear um resultado, para ele sair da lista).
    pub fn refresh(self: &Rc<Self>) { if self.showing() { self.schedule(0); } }

    pub fn open(&self) {
        self.open.set(true);
        self.bar.set_visible(true);
        self.name_entry.grab_focus();
    }

    pub fn close(&self) {
        if !self.open.replace(false) { return; }
        self.stop();
        self.bar.set_visible(false);
        self.name_entry.set_text("");
        self.content_entry.set_text("");
        self.status.set_text("");
        self.store.remove_all();
        self.stack.set_visible_child_name(&(self.restore)());
    }

    fn stop(&self) {
        if let Some(c) = self.cancel.borrow_mut().take() { c.store(true, Ordering::Relaxed); }
        if let Some(id) = self.debounce.borrow_mut().take() { id.remove(); }
        self.generation.set(self.generation.get() + 1);
    }

    fn schedule(self: &Rc<Self>, delay_ms: u64) {
        if let Some(id) = self.debounce.borrow_mut().take() { id.remove(); }
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
            if let Some(s) = w.upgrade() { s.debounce.borrow_mut().take(); s.start(); }
        });
        *self.debounce.borrow_mut() = Some(id);
    }

    fn start(self: &Rc<Self>) {
        if let Some(c) = self.cancel.borrow_mut().take() { c.store(true, Ordering::Relaxed); }
        self.store.remove_all();
        let (name_t, content_t) = (self.name_entry.text().to_string(), self.content_entry.text().to_string());
        if name_t.is_empty() && content_t.is_empty() {
            self.status.set_text("");
            self.stack.set_visible_child_name(&(self.restore)()); // sem consulta: volta a mostrar a pasta
            return;
        }
        let (name, content) = (
            matcher(&name_t, self.name_case.is_active(), self.name_rx.is_active()),
            matcher(&content_t, self.content_case.is_active(), self.content_rx.is_active()),
        );
        // expressão inválida: marca o campo e não busca
        for (e, r) in [(&self.name_entry, name.is_ok()), (&self.content_entry, content.is_ok())] {
            if r { e.remove_css_class("error"); } else { e.add_css_class("error"); }
        }
        let (Ok(name), Ok(content), Some(root)) = (name, content, (self.root)()) else { return };
        let q = Query { name, content, recursive: self.recursive.is_active(), hidden: self.show_hidden.get() };
        self.stack.add_named_if_missing(&self.results);
        self.stack.set_visible_child_name("search");
        let gen = self.generation.get() + 1;
        self.generation.set(gen);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = Some(cancel.clone());
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<Vec<Hit>>();
        std::thread::spawn(move || run(root, q, cancel, tx));
        self.status.set_text(&i18n::tr("searching"));
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Some(batch) = rx.next().await {
                let Some(s) = w.upgrade() else { return };
                if s.generation.get() != gen { return; }
                let items: Vec<gio::FileInfo> = batch.iter().map(info_for).collect();
                s.store.extend_from_slice(&items);
                s.status.set_text(&i18n::trf("search_found", &[("n", &s.store.n_items().to_string())]));
            }
            if let Some(s) = w.upgrade() {
                if s.generation.get() == gen {
                    let n = s.store.n_items();
                    s.status.set_text(&if n == 0 { i18n::tr("search_none") } else { i18n::trf("search_done", &[("n", &n.to_string())]) });
                }
            }
        });
    }
}

trait StackExt { fn add_named_if_missing(&self, w: &gtk::ScrolledWindow); }
impl StackExt for gtk::Stack {
    fn add_named_if_missing(&self, w: &gtk::ScrolledWindow) {
        if w.parent().is_none() { self.add_named(w, Some("search")); }
    }
}
