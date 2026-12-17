// Editor de marcadores (Marcadores ▸ Editar marcadores): locais, marcadores e categorias da lateral.
// Categorias aparecem como cabeçalhos em destaque; arrastar um marcador para dentro de uma categoria o move,
// arrastar um cabeçalho reordena a categoria. A caixa de seleção de cada linha mostra/oculta a categoria ou o
// item na lateral sem apagar nada. Locais fixos (inclusive a Rede e a Lixeira) não podem ser removidos aqui,
// só ocultados; remover continua valendo para marcadores e categorias próprias.
use crate::{bookmarks::{self, BookmarksData}, categories, i18n::tr, icons};
use gtk::{gdk, glib, prelude::*};
use std::{cell::{Cell, RefCell}, path::{Path, PathBuf}, rc::Rc};

#[derive(Clone, PartialEq)]
enum Sel { Header(String), Bookmark(usize) }

#[derive(Clone)]
enum Meta {
    Header { section: String, label: gtk::Label },
    Place { name: String, path: String },
    Bookmark { idx: usize, label: gtk::Label },
}

fn mark(row: &gtk::ListBoxRow, after: Option<bool>) {
    row.remove_css_class("gv-drop-before");
    row.remove_css_class("gv-drop-after");
    match after { Some(true) => row.add_css_class("gv-drop-after"), Some(false) => row.add_css_class("gv-drop-before"), None => {} }
}

// Arrasta esta linha com `payload`; aceita soltar cargas para as quais `accepts` devolve true.
fn attach_dnd(row: &gtk::ListBoxRow, payload: Option<String>, accepts: Rc<dyn Fn(&str) -> bool>, on_drop: Rc<dyn Fn(String, bool)>) {
    if let Some(payload) = payload {
        let src = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
        src.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&payload.to_value())));
        { let r = row.downgrade(); src.connect_drag_begin(move |s, _| { if let Some(r) = r.upgrade() { s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&r))), 0, 0); } }); }
        row.add_controller(src);
    }
    let dt = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    dt.set_preload(true);
    {
        let (r, acc) = (row.downgrade(), accepts.clone());
        dt.connect_motion(move |t, _, y| {
            let Some(r) = r.upgrade() else { return gdk::DragAction::empty() };
            let ok = t.value().and_then(|v| v.get::<String>().ok()).map_or(false, |s| acc(&s));
            if !ok { mark(&r, None); return gdk::DragAction::empty(); }
            mark(&r, Some(y > r.height() as f64 / 2.0));
            gdk::DragAction::MOVE
        });
    }
    { let r = row.downgrade(); dt.connect_leave(move |_| { if let Some(r) = r.upgrade() { mark(&r, None); } }); }
    {
        let r = row.downgrade();
        dt.connect_drop(move |_, v, _, y| {
            let Some(r) = r.upgrade() else { return false };
            mark(&r, None);
            let Some(s) = v.get::<String>().ok().filter(|s| accepts(s)) else { return false };
            let after = y > r.height() as f64 / 2.0;
            let od = on_drop.clone();
            glib::idle_add_local_once(move || od(s, after));
            true
        });
    }
    row.add_controller(dt);
}

fn place_dirs() -> Vec<(String, PathBuf, &'static str)> {
    let home = glib::home_dir();
    let mut v = vec![(tr("home"), home.clone(), "user-home-symbolic")];
    let bd = BookmarksData::load();
    if bookmarks::favorites_available() || !bd.favorites.is_empty() {
        v.push((tr("favorites"), crate::favorites::dir(), "starred-symbolic"));
    }
    for (key, d, ic, alts) in [
        ("desktop", glib::UserDirectory::Desktop, "user-desktop-symbolic", &["Desktop"][..]),
        ("documents", glib::UserDirectory::Documents, "folder-documents-symbolic", &["Documentos", "Documents"][..]),
        ("downloads", glib::UserDirectory::Downloads, "folder-download-symbolic", &["Downloads"][..]),
        ("music", glib::UserDirectory::Music, "folder-music-symbolic", &["Música", "Músicas", "Music"][..]),
        ("pictures", glib::UserDirectory::Pictures, "folder-pictures-symbolic", &["Imagens", "Pictures"][..]),
        ("videos", glib::UserDirectory::Videos, "folder-videos-symbolic", &["Vídeos", "Videos"][..]),
    ] {
        let cfg = glib::user_special_dir(d).filter(|p| *p != home && p.exists());
        if let Some(p) = cfg.or_else(|| alts.iter().map(|a| home.join(a)).find(|c| c.exists())) { v.push((tr(key), p, ic)); }
    }
    v.push((tr("trash_bin"), glib::user_data_dir().join("Trash").join("files"), "user-trash-symbolic"));
    v
}

fn device_dirs() -> Vec<(String, PathBuf, &'static str)> {
    let mut v = vec![(tr("filesystem"), PathBuf::from("/"), "drive-harddisk-symbolic")];
    for m in gtk::gio::VolumeMonitor::get().mounts() {
        if m.is_shadowed() { continue; }
        if let Some(p) = m.default_location().path() { v.push((m.name().to_string(), p, "drive-removable-media-symbolic")); }
    }
    v
}

fn base(p: &str) -> String { Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string()) }

fn item_row(icon: &str, text: &str) -> (gtk::ListBoxRow, gtk::Label, gtk::CheckButton) {
    let row = gtk::ListBoxRow::new();
    let hb = gtk::Box::builder().spacing(8).margin_start(8).margin_end(8).margin_top(5).margin_bottom(5).build();
    let chk = gtk::CheckButton::new();
    chk.set_tooltip_text(Some(&tr("show_in_sidebar")));
    let img = gtk::Image::from_gicon(&icons::themed(&[icon], true));
    img.set_pixel_size(16);
    let l = gtk::Label::builder().label(text).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    hb.append(&chk);
    hb.append(&img);
    hb.append(&l);
    row.set_child(Some(&hb));
    (row, l, chk)
}

fn header_row(title: &str) -> (gtk::ListBoxRow, gtk::Label, gtk::CheckButton) {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("gv-cat-header");
    let hb = gtk::Box::builder().spacing(8).margin_start(8).margin_end(8).margin_top(6).margin_bottom(6).build();
    let chk = gtk::CheckButton::new();
    chk.set_tooltip_text(Some(&tr("show_in_sidebar")));
    let img = gtk::Image::from_gicon(&icons::themed(&["view-list-symbolic", "folder-symbolic"], true));
    img.set_pixel_size(16);
    let l = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    l.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(title)));
    hb.append(&chk);
    hb.append(&img);
    hb.append(&l);
    row.set_child(Some(&hb));
    (row, l, chk)
}

pub fn open(parent: &impl IsA<gtk::Window>, on_change: Rc<dyn Fn()>) {
    let parent: gtk::Window = parent.as_ref().clone();
    let win = gtk::Window::builder().transient_for(&parent).modal(true).title(tr("edit_bookmarks")).default_width(780).default_height(480).build();

    let data = Rc::new(RefCell::new(BookmarksData::load()));
    let list_box = gtk::ListBox::new();
    list_box.add_css_class("navigation-sidebar");
    let scroll = gtk::ScrolledWindow::builder().child(&list_box).width_request(280).vexpand(true).build();

    let name_entry = gtk::Entry::builder().hexpand(true).build();
    let loc_entry = gtk::Entry::builder().hexpand(true).build();
    let right = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).hexpand(true).margin_start(14).margin_end(14).margin_top(6).build();
    for (title, e) in [(tr("bm_name"), &name_entry), (tr("bm_location"), &loc_entry)] {
        let l = gtk::Label::builder().label(title).xalign(0.0).build();
        l.add_css_class("heading");
        right.append(&l);
        right.append(e);
    }
    let split = gtk::Box::builder().spacing(12).vexpand(true).hexpand(true).build();
    split.append(&scroll);
    split.append(&right);

    let b_add = gtk::Button::with_label(&tr("add_category"));
    let b_top = gtk::Button::with_label(&tr("move_to_category_top"));
    let b_bot = gtk::Button::with_label(&tr("move_to_category_bottom"));
    let b_goto = gtk::Button::with_label(&tr("go_to"));
    let b_del = gtk::Button::with_label(&tr("remove"));
    let b_close = gtk::Button::with_label(&tr("close"));
    let row1 = gtk::Box::builder().spacing(10).homogeneous(true).build();
    for b in [&b_add, &b_top, &b_bot] { row1.append(b); }
    let row2 = gtk::Box::builder().spacing(10).homogeneous(true).build();
    for b in [&b_goto, &b_del, &b_close] { row2.append(b); }

    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_start(14).margin_end(14).margin_top(14).margin_bottom(14).build();
    root.append(&split);
    root.append(&row1);
    root.append(&row2);
    win.set_child(Some(&root));

    let meta: Rc<RefCell<Vec<Meta>>> = Rc::new(RefCell::new(vec![]));
    let rebuild_cell: Rc<RefCell<Option<Rc<dyn Fn(Option<Sel>)>>>> = Rc::new(RefCell::new(None));
    let syncing = Rc::new(Cell::new(false));

    let rebuild: Rc<dyn Fn(Option<Sel>)> = {
        let (lb, d, meta, rc, oc, sf) = (list_box.clone(), data.clone(), meta.clone(), rebuild_cell.clone(), on_change.clone(), syncing.clone());
        Rc::new(move |select: Option<Sel>| {
            sf.set(true);
            lb.remove_all();
            let mut m: Vec<Meta> = vec![];
            let mut to_select: Option<i32> = None;
            let dd = d.borrow();
            let call_rb = { let rc = rc.clone(); Rc::new(move |s: Option<Sel>| { let f = rc.borrow().clone(); if let Some(f) = f { f(s); } }) };
            let reload = { let d = d.clone(); move || { *d.borrow_mut() = BookmarksData::load(); } };
            for sec in dd.section_order() {
                let title = match sec.as_str() {
                    "places" => tr("places"), "bookmarks" => tr("bookmarks"), "devices" => tr("devices"), "network" => tr("network"),
                    s => bookmarks::category_of_section(s).map(|c| dd.category_name(c)).unwrap_or_default(),
                };
                let (hrow, hl, hchk) = header_row(&title);
                hchk.set_active(dd.section_visible(&sec));
                {
                    let (d2, oc2, sec2) = (d.clone(), oc.clone(), sec.clone());
                    hchk.connect_toggled(move |c| { d2.borrow_mut().set_section_visible(&sec2, c.is_active()); oc2(); });
                }
                // arrastar o cabeçalho reordena a seção; soltar um marcador nele o põe no topo da categoria
                {
                    let (d2, call, oc2, sec2) = (d.clone(), call_rb.clone(), oc.clone(), sec.clone());
                    let editable = sec == "bookmarks" || bookmarks::category_of_section(&sec).is_some();
                    let accepts: Rc<dyn Fn(&str) -> bool> = Rc::new(move |s| s.starts_with("sec\n") || (editable && s.starts_with("bm\n")));
                    attach_dnd(&hrow, Some(format!("sec\n{sec}")), accepts, Rc::new(move |payload, after| {
                        if let Some(src) = payload.strip_prefix("sec\n") {
                            d2.borrow_mut().reorder_sections(src, &sec2, after);
                            call(Some(Sel::Header(src.to_string())));
                        } else if let Some(i) = payload.strip_prefix("bm\n").and_then(|i| i.parse::<usize>().ok()) {
                            let cat = if sec2 == "bookmarks" { String::new() } else { bookmarks::category_of_section(&sec2).unwrap_or("").to_string() };
                            let first = { let dd = d2.borrow(); dd.bookmarks.iter().position(|b| dd.effective_category(&b.category) == cat) };
                            d2.borrow_mut().move_bookmark(i, &cat, first);
                            let new_idx = { let dd = d2.borrow(); dd.bookmarks.iter().position(|b| dd.effective_category(&b.category) == cat).unwrap_or(0) };
                            call(Some(Sel::Bookmark(new_idx)));
                        }
                        oc2();
                    }));
                }
                if select == Some(Sel::Header(sec.clone())) { to_select = Some(m.len() as i32); }
                lb.append(&hrow);
                m.push(Meta::Header { section: sec.clone(), label: hl });
                if sec == "places" || sec == "devices" || sec == "network" {
                    // locais fixos: dá para ocultar, nunca remover (a Rede inclusive, para não se perder)
                    let items = match sec.as_str() {
                        "places" => place_dirs(),
                        "devices" => device_dirs(),
                        _ => vec![(tr("network"), crate::network::dir(), "network-workgroup-symbolic")],
                    };
                    for (name, p, ic) in items {
                        let (r, _, chk) = item_row(ic, &name);
                        let path = p.to_string_lossy().into_owned();
                        chk.set_active(dd.sidebar_item_visible(&path));
                        {
                            let (d2, oc2, path2) = (d.clone(), oc.clone(), path.clone());
                            chk.connect_toggled(move |c| { d2.borrow_mut().set_sidebar_item_visible(&path2, c.is_active()); oc2(); });
                        }
                        lb.append(&r);
                        m.push(Meta::Place { name, path });
                    }
                    continue;
                }
                let cat = if sec == "bookmarks" { String::new() } else { bookmarks::category_of_section(&sec).unwrap_or("").to_string() };
                for (idx, bm) in dd.bookmarks.iter().enumerate().filter(|(_, b)| dd.effective_category(&b.category) == cat) {
                    let lbl = if bm.label.is_empty() { base(&bm.path) } else { bm.label.clone() };
                    let (row, l, chk) = item_row("folder-symbolic", &lbl);
                    chk.set_active(bm.enabled);
                    {
                        let (d2, oc2, path2) = (d.clone(), oc.clone(), bm.path.clone());
                        chk.connect_toggled(move |c| { d2.borrow_mut().set_sidebar_item_visible(&path2, c.is_active()); oc2(); });
                    }
                    {
                        let (d2, call, oc2, cat2) = (d.clone(), call_rb.clone(), oc.clone(), cat.clone());
                        let accepts: Rc<dyn Fn(&str) -> bool> = Rc::new(|s| s.starts_with("bm\n"));
                        attach_dnd(&row, Some(format!("bm\n{idx}")), accepts, Rc::new(move |payload, after| {
                            let Some(src) = payload.strip_prefix("bm\n").and_then(|i| i.parse::<usize>().ok()) else { return };
                            let before = if after { if idx + 1 < d2.borrow().bookmarks.len() { Some(idx + 1) } else { None } } else { Some(idx) };
                            d2.borrow_mut().move_bookmark(src, &cat2, before);
                            // a posição final do item movido: ele ficou logo antes de `before` (ou no fim)
                            let new_idx = match before { Some(b) => if b > src { b - 1 } else { b }, None => d2.borrow().bookmarks.len() - 1 };
                            call(Some(Sel::Bookmark(new_idx)));
                            oc2();
                        }));
                    }
                    if select == Some(Sel::Bookmark(idx)) { to_select = Some(m.len() as i32); }
                    lb.append(&row);
                    m.push(Meta::Bookmark { idx, label: l });
                }
            }
            drop(dd);
            let _ = reload;
            *meta.borrow_mut() = m;
            sf.set(false);
            match to_select.and_then(|i| lb.row_at_index(i)) { Some(r) => lb.select_row(Some(&r)), None => lb.unselect_all() }
            // `unselect_all` não dispara "row-selected" quando nada estava selecionado: atualiza os campos de qualquer jeito
            let sel = lb.selected_row();
            if sel.is_none() { lb.emit_by_name::<()>("selected-rows-changed", &[]); }
        })
    };
    *rebuild_cell.borrow_mut() = Some(rebuild.clone());
    rebuild(None);

    let selected_meta = {
        let (lb, meta) = (list_box.clone(), meta.clone());
        move || -> Option<Meta> { lb.selected_row().and_then(|r| meta.borrow().get(r.index() as usize).cloned()) }
    };

    // campos e botões conforme a linha selecionada
    let refresh_ui = {
        let (sm, ne, le, sf, d) = (selected_meta.clone(), name_entry.clone(), loc_entry.clone(), syncing.clone(), data.clone());
        let (bt, bb, bg, bd) = (b_top.clone(), b_bot.clone(), b_goto.clone(), b_del.clone());
        Rc::new(move || {
            sf.set(true);
            let m = sm();
            let (name, path, name_ok, loc_ok, is_bm, goto, del) = match &m {
                Some(Meta::Header { section, .. }) => {
                    let custom = bookmarks::category_of_section(section);
                    let n = match section.as_str() {
                        "places" => tr("places"), "bookmarks" => tr("bookmarks"), "devices" => tr("devices"), "network" => tr("network"),
                        _ => custom.map(|c| d.borrow().category_name(c)).unwrap_or_default(),
                    };
                    (n, String::new(), custom.is_some(), false, false, false, custom.is_some())
                }
                Some(Meta::Place { name, path }) => (name.clone(), path.clone(), false, false, false, true, false),
                Some(Meta::Bookmark { idx, .. }) => {
                    let dd = d.borrow();
                    let b = dd.bookmarks.get(*idx);
                    (b.map(|b| if b.label.is_empty() { base(&b.path) } else { b.label.clone() }).unwrap_or_default(), b.map(|b| b.path.clone()).unwrap_or_default(), true, true, true, true, true)
                }
                None => (String::new(), String::new(), false, false, false, false, false),
            };
            ne.set_text(&name); le.set_text(&path);
            ne.set_sensitive(name_ok); le.set_sensitive(loc_ok);
            bt.set_sensitive(is_bm); bb.set_sensitive(is_bm); bg.set_sensitive(goto); bd.set_sensitive(del);
            sf.set(false);
        })
    };
    refresh_ui();
    { let r = refresh_ui.clone(); list_box.connect_selected_rows_changed(move |_| r()); }

    // editar nome/local grava na hora
    {
        let (sm, d, sf, oc) = (selected_meta.clone(), data.clone(), syncing.clone(), on_change.clone());
        let (ne, le) = (name_entry.clone(), loc_entry.clone());
        let save_edit = Rc::new(move || {
            if sf.get() { return; }
            match sm() {
                Some(Meta::Bookmark { idx, label }) => {
                    let (n, p) = (ne.text().to_string(), le.text().trim().to_string());
                    { let mut dd = d.borrow_mut(); if let Some(b) = dd.bookmarks.get_mut(idx) { b.label = n.clone(); if !p.is_empty() { b.path = p; } } dd.save(); }
                    label.set_text(&n);
                    oc();
                }
                Some(Meta::Header { section, label }) => {
                    let Some(id) = bookmarks::category_of_section(&section) else { return };
                    let n = ne.text().to_string();
                    if n.trim().is_empty() { return; }
                    { let mut dd = d.borrow_mut(); dd.rename_category(id, &n); }
                    label.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&n)));
                    oc();
                }
                _ => {}
            }
        });
        let s1 = save_edit.clone();
        name_entry.connect_changed(move |_| s1());
        loc_entry.connect_changed(move |_| save_edit());
    }

    {
        let (w, rb, d, oc) = (win.clone(), rebuild.clone(), data.clone(), on_change.clone());
        b_add.connect_clicked(move |_| {
            let (rb, d, oc) = (rb.clone(), d.clone(), oc.clone());
            categories::add(&w, Rc::new(move |id| {
                *d.borrow_mut() = BookmarksData::load();
                rb(Some(Sel::Header(bookmarks::section_id(&id))));
                oc();
            }));
        });
    }
    for (btn, top) in [(&b_top, true), (&b_bot, false)] {
        let (sm, d, rb, oc) = (selected_meta.clone(), data.clone(), rebuild.clone(), on_change.clone());
        btn.connect_clicked(move |_| {
            if let Some(Meta::Bookmark { idx, .. }) = sm() {
                let at = d.borrow_mut().bookmark_to_edge(idx, top);
                rb(Some(Sel::Bookmark(at)));
                oc();
            }
        });
    }
    {
        let (sm, d, p_win, oc) = (selected_meta.clone(), data.clone(), parent.clone(), on_change.clone());
        b_goto.connect_clicked(move |_| {
            let path = match sm() {
                Some(Meta::Place { path, .. }) => Some(path),
                Some(Meta::Bookmark { idx, .. }) => d.borrow().bookmarks.get(idx).map(|b| b.path.clone()),
                _ => None,
            };
            if let Some(p) = path { let _ = p_win.activate_action("win.open-path", Some(&p.to_variant())); oc(); }
        });
    }
    {
        let (sm, d, rb, oc, w) = (selected_meta.clone(), data.clone(), rebuild.clone(), on_change.clone(), win.clone());
        b_del.connect_clicked(move |_| match sm() {
            Some(Meta::Bookmark { idx, .. }) => {
                { let mut dd = d.borrow_mut(); if idx < dd.bookmarks.len() { dd.bookmarks.remove(idx); dd.save(); } }
                rb(None);
                oc();
            }
            Some(Meta::Header { section, .. }) => {
                let Some(id) = bookmarks::category_of_section(&section).map(str::to_string) else { return };
                let (d, rb, oc) = (d.clone(), rb.clone(), oc.clone());
                categories::remove(&w, &id, Rc::new(move || { *d.borrow_mut() = BookmarksData::load(); rb(None); oc(); }));
            }
            _ => {}
        });
    }
    { let w = win.clone(); b_close.connect_clicked(move |_| w.close()); }
    win.present();
}
