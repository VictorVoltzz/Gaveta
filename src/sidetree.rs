// Modo árvore da lateral: pastas expansíveis a partir de "Pessoal" e do sistema de arquivos (raiz).
// Carrega os filhos só quando o nó é aberto; ao navegar, expande até a pasta atual e a seleciona.
use gtk::{gio, glib, prelude::*};
use std::{cell::{Cell, RefCell}, collections::HashSet, path::{Path, PathBuf}, rc::Rc};

pub struct SideTree {
    pub list: gtk::ListBox,
    rows: RefCell<Vec<PathBuf>>,        // caminho de cada linha, na ordem
    expanded: RefCell<HashSet<PathBuf>>,
    current: RefCell<Option<PathBuf>>,
    go: Rc<dyn Fn(PathBuf)>,
    show_hidden: Rc<Cell<bool>>,
}

fn roots() -> Vec<(PathBuf, String, &'static str)> {
    let mut v = vec![
        (glib::home_dir(), crate::i18n::tr("home"), "user-home-symbolic"),
        (PathBuf::from("/"), crate::i18n::tr("filesystem"), "drive-harddisk-symbolic"),
    ];
    for m in gio::VolumeMonitor::get().mounts() {
        if m.is_shadowed() { continue; }
        if let Some(p) = m.default_location().path() {
            if !v.iter().any(|(r, _, _)| *r == p) { v.push((p, m.name().to_string(), "drive-removable-media-symbolic")); }
        }
    }
    v
}

fn subdirs(p: &Path, show_hidden: bool) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(p) else { return vec![] };
    let mut v: Vec<PathBuf> = rd.flatten().filter(|e| {
        let name = e.file_name();
        if !show_hidden && name.to_string_lossy().starts_with('.') { return false; }
        e.file_type().map_or(false, |t| t.is_dir() || (t.is_symlink() && e.path().is_dir()))
    }).map(|e| e.path()).collect();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    v
}

impl SideTree {
    pub fn new(go: Rc<dyn Fn(PathBuf)>, show_hidden: Rc<Cell<bool>>) -> Rc<SideTree> {
        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        list.set_selection_mode(gtk::SelectionMode::Single);
        let t = Rc::new(SideTree {
            list, rows: RefCell::new(vec![]), expanded: RefCell::new(HashSet::new()), current: RefCell::new(None), go, show_hidden,
        });
        // começa com Pessoal aberto
        t.expanded.borrow_mut().insert(glib::home_dir());
        let w = Rc::downgrade(&t);
        t.list.connect_row_activated(move |_, row| {
            let Some(t) = w.upgrade() else { return };
            let p = t.rows.borrow().get(row.index() as usize).cloned();
            if let Some(p) = p { (t.go)(p); }
        });
        t.rebuild();
        t
    }

    fn rebuild(self: &Rc<Self>) {
        let old: Vec<gtk::ListBoxRow> = (0..).map_while(|i| self.list.row_at_index(i)).collect();
        for r in old { self.list.remove(&r); }
        self.rows.borrow_mut().clear();
        for (p, name, icon) in roots() { self.add(&p, 0, Some((name, icon))); }
        self.mark_current();
    }

    fn add(self: &Rc<Self>, path: &Path, depth: usize, root: Option<(String, &'static str)>) {
        let expanded = self.expanded.borrow().contains(path);
        let name = root.as_ref().map(|r| r.0.clone()).unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let icon = root.as_ref().map_or("folder-symbolic", |r| r.1);
        let row = gtk::ListBoxRow::new();
        let b = gtk::Box::builder().spacing(6).margin_top(3).margin_bottom(3).margin_start(6 + depth as i32 * 14).margin_end(6).build();
        let arrow = gtk::Image::from_gicon(&crate::icons::themed(&[if expanded { "pan-down-symbolic" } else { "pan-end-symbolic" }], true));
        arrow.set_pixel_size(12);
        let click = gtk::GestureClick::builder().button(1).build();
        {
            let (w, p) = (Rc::downgrade(self), path.to_path_buf());
            click.connect_pressed(move |g, _, _, _| {
                g.set_state(gtk::EventSequenceState::Claimed); // não ativa a linha (não navega): só abre/fecha
                let (w, p) = (w.clone(), p.clone());
                glib::idle_add_local_once(move || {
                    let Some(t) = w.upgrade() else { return };
                    { let mut e = t.expanded.borrow_mut(); if !e.remove(&p) { e.insert(p.clone()); } }
                    t.rebuild();
                });
            });
        }
        arrow.add_controller(click);
        let img = gtk::Image::from_gicon(&crate::icons::themed(&[icon], true));
        img.set_pixel_size(16);
        b.append(&arrow);
        b.append(&img);
        b.append(&gtk::Label::builder().label(&name).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
        row.set_child(Some(&b));
        // soltar arquivos sobre a linha copia/move para a pasta; parado sobre ela durante o arrasto,
        // a linha expande sozinha (se a preferência estiver ligada), como no Nemo
        {
            let dest = path.to_path_buf();
            crate::filednd::install_target(&row, Rc::new(move || Some(dest.clone())), true);
            let (w, p) = (Rc::downgrade(self), path.to_path_buf());
            let hover = gtk::DropControllerMotion::new();
            let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
            let t2 = timer.clone();
            hover.connect_enter(move |_, _, _| {
                if !crate::settings::Settings::load().expand_rows_on_drag { return; }
                let (w, p) = (w.clone(), p.clone());
                *t2.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                    if let Some(t) = w.upgrade() {
                        if t.expanded.borrow_mut().insert(p) { t.rebuild(); }
                    }
                }));
            });
            let t3 = timer.clone();
            hover.connect_leave(move |_| {
                if let Some(id) = t3.borrow_mut().take() { id.remove(); }
            });
            row.add_controller(hover);
        }
        self.list.append(&row);
        self.rows.borrow_mut().push(path.to_path_buf());
        if expanded {
            for c in subdirs(path, self.show_hidden.get()) { self.add(&c, depth + 1, None); }
        }
    }

    fn mark_current(&self) {
        let cur = self.current.borrow().clone();
        let idx = cur.and_then(|c| self.rows.borrow().iter().position(|p| *p == c));
        match idx.and_then(|i| self.list.row_at_index(i as i32)) {
            Some(r) => { self.list.select_row(Some(&r)); self.scroll_to(&r); }
            None => self.list.unselect_all(),
        }
    }

    // rola a ScrolledWindow até a linha (o Viewport da lista fica dentro dela)
    fn scroll_to(&self, row: &gtk::ListBoxRow) {
        let (l, r) = (self.list.clone(), row.clone());
        glib::idle_add_local_once(move || {
            let Some(sw) = l.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
            let Some(b) = r.compute_bounds(&l) else { return };
            let adj = sw.vadjustment();
            let (top, bottom) = (b.y() as f64, (b.y() + b.height()) as f64);
            if top < adj.value() { adj.set_value(top - 8.0); }
            else if bottom > adj.value() + adj.page_size() { adj.set_value(bottom - adj.page_size() + 8.0); }
        });
    }

    // Abre os ancestrais da pasta e a seleciona.
    pub fn show_path(self: &Rc<Self>, p: &Path) {
        *self.current.borrow_mut() = Some(p.to_path_buf());
        let base = roots().into_iter().map(|r| r.0).filter(|r| p.starts_with(r)).max_by_key(|r| r.components().count());
        if let Some(base) = base {
            let mut e = self.expanded.borrow_mut();
            let mut cur = p.parent();
            while let Some(c) = cur { if c.starts_with(&base) { e.insert(c.to_path_buf()); } cur = c.parent(); }
        }
        self.rebuild();
    }
}
