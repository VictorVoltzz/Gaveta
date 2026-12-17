use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::{Cell, RefCell}, path::PathBuf, rc::Rc};

#[derive(Clone)]
pub struct SidebarCallbacks {
    pub open_current: Rc<dyn Fn(PathBuf)>,
    pub open_new_tab: Rc<dyn Fn(PathBuf)>,
    pub open_new_window: Rc<dyn Fn(PathBuf)>,
    pub refresh_sidebar: Rc<dyn Fn()>,
}

pub fn populate(list: &gtk::ListBox, paths: &Rc<RefCell<Vec<Option<PathBuf>>>>) {
    populate_with_callbacks(list, paths, None);
}

struct Item {
    label: String,
    icon: Option<gio::Icon>,
    path: PathBuf,
    relabel: bool, // aceita apelido só-de-exibição (locais fixos, favoritos e dispositivos)
}

fn item_row(shown: &str, icon: Option<gio::Icon>, hue: f32, bright: f32) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let b = gtk::Box::builder().spacing(8).margin_top(4).margin_bottom(4).margin_start(8).margin_end(8).build();
    let img = gtk::Image::builder().pixel_size(if crate::icons::is_symbolic(true) { 16 } else { 20 }).build();
    if let Some(i) = icon { img.set_from_gicon(&i); }
    b.append(&crate::huebin::HueBin::new(&img, hue, bright));
    b.append(&gtk::Label::builder().label(shown).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
    row.set_child(Some(&b));
    row
}

// Cabeçalho de seção: clicável, com seta para baixo (aberta) ou para a direita (recolhida).
fn header_row(list: &gtk::ListBox, paths: &Rc<RefCell<Vec<Option<PathBuf>>>>, id: &str, title: &str, collapsed: bool) -> gtk::ListBoxRow {
    let id: String = id.to_string();
    let row = gtk::ListBoxRow::new();
    unsafe { row.set_data("gv-section", id.clone()); }
    row.set_activatable(false);
    row.set_selectable(false);
    row.set_cursor_from_name(Some("pointer"));
    let b = gtk::Box::builder().spacing(6).margin_top(4).margin_bottom(4).margin_start(8).margin_end(8).build();
    let arrow = gtk::Image::from_gicon(&crate::icons::themed(&[if collapsed { "pan-end-symbolic" } else { "pan-down-symbolic" }], true));
    arrow.set_pixel_size(12);
    arrow.add_css_class("dim-label");
    let l = gtk::Label::builder().label(title).xalign(0.0).hexpand(true).build();
    l.add_css_class("dim-label");
    b.append(&arrow);
    b.append(&l);
    row.set_child(Some(&b));
    let click = gtk::GestureClick::builder().button(1).build();
    let (list_w, paths_c) = (list.downgrade(), paths.clone());
    let (list, paths) = (list.downgrade(), paths.clone());
    let id_click = id.clone();
    click.connect_released(move |_, _, _, _| {
        let (list, paths, id) = (list.clone(), paths.clone(), id_click.clone());
        // adia: o cabeçalho clicado é destruído pela remontagem da lista
        glib::idle_add_local_once(move || {
            let Some(list) = list.upgrade() else { return };
            let mut bd = crate::bookmarks::BookmarksData::load();
            bd.toggle_collapsed(&id);
            populate_with_callbacks(&list, &paths, None);
        });
    });
    row.add_controller(click);

    // arrastar o cabeçalho reordena as seções inteiras (mesmo recolhidas)
    let payload = format!("__section__\n{id}");
    let src = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    src.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&payload.to_value())));
    { let r = row.downgrade(); src.connect_drag_begin(move |s, _| { if let Some(r) = r.upgrade() { s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&r))), 0, 0); } }); }
    row.add_controller(src);
    let dt = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    dt.set_preload(true);
    let is_section = |v: Option<&glib::Value>| v.and_then(|v| v.get::<String>().ok()).and_then(|s| s.strip_prefix("__section__\n").map(str::to_string));
    {
        let r = row.downgrade();
        dt.connect_motion(move |t, _, y| {
            let Some(r) = r.upgrade() else { return gdk::DragAction::empty() };
            if is_section(t.value().as_ref()).is_none() { mark_drop(&r, None); return gdk::DragAction::empty(); }
            mark_drop(&r, Some(y > r.height() as f64 / 2.0));
            gdk::DragAction::MOVE
        });
    }
    { let r = row.downgrade(); dt.connect_leave(move |_| { if let Some(r) = r.upgrade() { mark_drop(&r, None); } }); }
    {
        let (r, l, p, id) = (row.downgrade(), list_w.clone(), paths_c.clone(), id.clone());
        dt.connect_drop(move |_, v, _, y| {
            let Some(r) = r.upgrade() else { return false };
            mark_drop(&r, None);
            let Some(src_id) = is_section(Some(v)) else { return false };
            let after = y > r.height() as f64 / 2.0;
            let (l, p, id) = (l.clone(), p.clone(), id.clone());
            glib::idle_add_local_once(move || {
                let Some(l) = l.upgrade() else { return };
                let mut bd = crate::bookmarks::BookmarksData::load();
                bd.reorder_sections(&src_id, &id, after);
                populate_with_callbacks(&l, &p, None);
            });
            true
        });
    }
    row.add_controller(dt);
    row
}

fn mark_drop(row: &gtk::ListBoxRow, after: Option<bool>) {
    row.remove_css_class("gv-drop-before");
    row.remove_css_class("gv-drop-after");
    match after {
        Some(true) => row.add_css_class("gv-drop-after"),
        Some(false) => row.add_css_class("gv-drop-before"),
        None => {}
    }
}

// Arrastar e soltar para reorganizar os itens da própria seção.
fn attach_dnd(row: &gtk::ListBoxRow, list: &gtk::ListBox, paths: &Rc<RefCell<Vec<Option<PathBuf>>>>, section: &str, path: &str, shown: Rc<Vec<String>>) {
    let section: String = section.to_string();
    let payload = format!("{section}\n{path}");
    let src = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    src.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&payload.to_value())));
    {
        let r = row.downgrade();
        src.connect_drag_begin(move |s, _| {
            if let Some(r) = r.upgrade() { s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&r))), 0, 0); }
        });
    }
    row.add_controller(src);
    { let p = PathBuf::from(path); crate::filednd::install_target(row, Rc::new(move || Some(p.clone())), true); } // soltar arquivos na pasta

    let dt = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    dt.set_preload(true);
    let same_section = { let section = section.clone(); move |v: Option<&glib::Value>| v.and_then(|v| v.get::<String>().ok()).map_or(false, |s| s.split_once('\n').map_or(false, |(sec, _)| sec == section)) };
    {
        let r = row.downgrade();
        dt.connect_motion(move |t, _, y| {
            let Some(r) = r.upgrade() else { return gdk::DragAction::empty() };
            if !same_section(t.value().as_ref()) { mark_drop(&r, None); return gdk::DragAction::empty(); }
            mark_drop(&r, Some(y > r.height() as f64 / 2.0));
            gdk::DragAction::MOVE
        });
    }
    { let r = row.downgrade(); dt.connect_leave(move |_| { if let Some(r) = r.upgrade() { mark_drop(&r, None); } }); }
    {
        let (r, l, p, dst, section) = (row.downgrade(), list.downgrade(), paths.clone(), path.to_string(), section.clone());
        dt.connect_drop(move |_, v, _, y| {
            let Some(r) = r.upgrade() else { return false };
            mark_drop(&r, None);
            let Some((sec, src_path)) = v.get::<String>().ok().and_then(|s| s.split_once('\n').map(|(a, b)| (a.to_string(), b.to_string()))) else { return false };
            if sec != section { return false; }
            let after = y > r.height() as f64 / 2.0;
            let (l, p, shown, dst, section) = (l.clone(), p.clone(), shown.clone(), dst.clone(), section.clone());
            glib::idle_add_local_once(move || {
                let Some(l) = l.upgrade() else { return };
                let mut bd = crate::bookmarks::BookmarksData::load();
                bd.reorder(&section, &shown, &src_path, &dst, after);
                populate_with_callbacks(&l, &p, None);
            });
            true
        });
    }
    row.add_controller(dt);
}

pub fn populate_with_callbacks(
    list: &gtk::ListBox,
    paths: &Rc<RefCell<Vec<Option<PathBuf>>>>,
    cbs: Option<SidebarCallbacks>,
) {
    // Remove só as linhas (row_at_index): `first_child` e até `remove_all` também percorrem o popover do menu,
    // que é filho da lista, e acabavam em "Tried to remove non-child" num laço infinito.
    let old_rows: Vec<gtk::ListBoxRow> = (0..).map_while(|i| list.row_at_index(i)).collect();
    for r in old_rows { list.remove(&r); }
    crate::favorites::sync();
    crate::network::sync();
    let bdata = crate::bookmarks::BookmarksData::load();
    crate::panelmenu::update(&bdata);
    let ic = |n: &str| Some(crate::icons::themed(&[n], true).upcast::<gio::Icon>());
    let home = glib::home_dir();
    let tr = crate::i18n::tr;

    // ---- Locais (Favoritos entra aqui, como um local com estrela) ----
    let mut places = vec![Item { label: tr("home"), icon: ic("user-home-symbolic"), path: home.clone(), relabel: true }];
    if crate::bookmarks::favorites_available() || !bdata.favorites.is_empty() {
        places.push(Item { label: tr("favorites"), icon: Some(crate::icons::themed(&["starred-symbolic", "emblem-favorite-symbolic", "bookmark-new-symbolic"], true).upcast::<gio::Icon>()), path: crate::favorites::dir(), relabel: true });
    }
    for (key, d, i, alts) in [
        ("desktop", glib::UserDirectory::Desktop, "user-desktop-symbolic", &["Área de trabalho", "Desktop"][..]),
        ("documents", glib::UserDirectory::Documents, "folder-documents-symbolic", &["Documentos", "Documents"][..]),
        ("downloads", glib::UserDirectory::Downloads, "folder-download-symbolic", &["Downloads", "Transferências"][..]),
        ("music", glib::UserDirectory::Music, "folder-music-symbolic", &["Música", "Músicas", "Music"][..]),
        ("pictures", glib::UserDirectory::Pictures, "folder-pictures-symbolic", &["Imagens", "Pictures"][..]),
        ("videos", glib::UserDirectory::Videos, "folder-videos-symbolic", &["Vídeos", "Videos"][..]),
    ] {
        let cfg = glib::user_special_dir(d).filter(|p| *p != home && p.exists());
        if let Some(p) = cfg.or_else(|| alts.iter().map(|a| home.join(a)).find(|c| c.exists())) {
            places.push(Item { label: tr(key), icon: ic(i), path: p, relabel: true });
        }
    }

    // Lixeira: local padrão, no fim dos Locais (a pasta é criada se ainda não existir)
    let trash = glib::user_data_dir().join("Trash").join("files");
    let _ = std::fs::create_dir_all(&trash);
    places.push(Item { label: tr("trash_bin"), icon: ic("user-trash-symbolic"), path: trash, relabel: true });

    // ---- Marcadores e categorias próprias (a ordem é a da própria lista) ----
    let bm_items = |cat: &str| -> Vec<Item> {
        bdata.bookmarks.iter().filter(|bm| bm.enabled && bdata.effective_category(&bm.category) == cat && PathBuf::from(&bm.path).exists()).map(|bm| {
            let p = PathBuf::from(&bm.path);
            let label = if bm.label.is_empty() { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| bm.path.clone()) } else { bm.label.clone() };
            Item { label, icon: ic("folder-symbolic"), path: p, relabel: false }
        }).collect()
    };

    // ---- Dispositivos ----
    let mut devices = vec![Item { label: tr("filesystem"), icon: ic("drive-harddisk-symbolic"), path: PathBuf::from("/"), relabel: true }];
    for m in gio::VolumeMonitor::get().mounts() {
        if m.is_shadowed() { continue; }
        if let Some(p) = m.default_location().path() {
            devices.push(Item { label: m.name().to_string(), icon: Some(if crate::icons::is_symbolic(true) { m.symbolic_icon() } else { m.icon() }), path: p, relabel: true });
        }
    }

    let mut paths_mut = paths.borrow_mut();
    paths_mut.clear();
    let mut dev_rows: Vec<(usize, PathBuf)> = vec![];
    let network = vec![Item { label: tr("network"), icon: Some(crate::icons::themed(&["network-workgroup-symbolic", "network-server-symbolic", "folder-remote-symbolic"], true).upcast::<gio::Icon>()), path: crate::network::dir(), relabel: true }];
    let mut sections: Vec<(String, String, Vec<Item>)> = vec![("places".into(), tr("places"), places), ("bookmarks".into(), tr("bookmarks"), bm_items("")), ("devices".into(), tr("devices"), devices), ("network".into(), tr("network"), network)];
    for c in &bdata.categories { sections.push((crate::bookmarks::section_id(&c.id), c.name.clone(), bm_items(&c.id))); }
    for (sid, title, items) in crate::plugins::sidebar_sections() {
        sections.push((sid, title, items.into_iter().map(|s| Item { icon: Some(s.gicon()), label: s.label, path: s.path, relabel: false }).collect()));
    }
    let order = bdata.section_order();
    sections.sort_by_key(|(id, _, _)| order.iter().position(|s| s == id).unwrap_or(usize::MAX));
    for (id, title, mut items) in sections {
        let id: String = id;
        if !bdata.section_visible(&id) { continue; }
        items.retain(|it| !bdata.sidebar_hidden.contains(&it.path.to_string_lossy().into_owned()));
        // categorias próprias aparecem mesmo vazias (dá para renomear/remover pelo botão direito)
        if items.is_empty() && crate::bookmarks::category_of_section(&id).is_none() { continue; }
        if let Some(order) = bdata.sidebar_order.get(&id) {
            // ordem manual; o que não estiver na lista mantém a ordem padrão, no fim
            items.sort_by_key(|it| order.iter().position(|p| *p == it.path.to_string_lossy()).unwrap_or(usize::MAX));
        }
        let collapsed = bdata.sidebar_collapsed.iter().any(|s| *s == id);
        list.append(&header_row(list, paths, &id, &title, collapsed));
        paths_mut.push(None);
        if collapsed { continue; }
        let shown: Rc<Vec<String>> = Rc::new(items.iter().map(|it| it.path.to_string_lossy().into_owned()).collect());
        for it in items {
            let key = it.path.to_string_lossy().into_owned();
            let label = if it.relabel { bdata.sidebar_labels.get(&key).cloned().unwrap_or(it.label) } else { it.label };
            let row = item_row(&label, it.icon, bdata.sidebar_hues.get(&key).copied().unwrap_or(0.0) as f32, bdata.sidebar_brights.get(&key).copied().unwrap_or(0.0) as f32);
            attach_dnd(&row, list, paths, &id, &key, shown.clone());
            list.append(&row);
            if id == "devices" { dev_rows.push((paths_mut.len(), it.path.clone())); }
            paths_mut.push(Some(it.path));
        }
    }
    drop(paths_mut);
    for (idx, p) in dev_rows {
        if let Some(row) = list.row_at_index(idx as i32) { attach_usage_bar(&row, p); }
    }

    if let Some(callbacks) = cbs {
        // o menu (popover + gestos) é criado uma única vez por lista, mesmo que ela seja remontada
        let done = unsafe { list.data::<bool>("gv-ctx-menu").is_some() };
        if !done {
            unsafe { list.set_data("gv-ctx-menu", true); }
            attach_list_context_menu(list, paths, callbacks);
        }
    }
}

fn query_fs_usage(path: &std::path::Path) -> Option<(u64, u64)> {
    let f = gio::File::for_path(path);
    if let Ok(info) = f.query_filesystem_info("filesystem::size,filesystem::free", gio::Cancellable::NONE) {
        if info.has_attribute("filesystem::size") && info.has_attribute("filesystem::free") {
            let total = info.attribute_uint64("filesystem::size");
            let free = info.attribute_uint64("filesystem::free");
            if total > 0 && free <= total {
                return Some((total, free));
            }
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        unsafe {
            let mut st: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c_path.as_ptr(), &mut st) == 0 {
                let bsize = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
                let total = (st.f_blocks as u64).saturating_mul(bsize);
                let free = (st.f_bavail as u64).saturating_mul(bsize);
                if total > 0 {
                    return Some((total, free.min(total)));
                }
            }
        }
    }
    None
}

// Barra de uso desenhada à mão: o espaço livre fica sempre visível (trilho com contorno), independente do tema.
fn usage_bar() -> (gtk::DrawingArea, Rc<Cell<f64>>) {
    let frac = Rc::new(Cell::new(0.0f64));
    let area = gtk::DrawingArea::builder().content_height(8).hexpand(true).build();
    let f = frac.clone();
    area.set_draw_func(move |a, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let fg = a.color();
        #[allow(deprecated)]
        let accent = a.style_context().lookup_color("accent_bg_color")
            .or_else(|| a.style_context().lookup_color("theme_selected_bg_color"))
            .unwrap_or_else(|| gtk::gdk::RGBA::new(0.21, 0.52, 0.89, 1.0));
        let r = h / 2.0;
        let pill = |cr: &gtk::cairo::Context, x: f64, wd: f64| {
            cr.new_sub_path();
            cr.arc(x + r, r, r, std::f64::consts::FRAC_PI_2, 3.0 * std::f64::consts::FRAC_PI_2);
            cr.arc(x + wd - r, r, r, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
            cr.close_path();
        };
        // trilho (espaço livre)
        pill(cr, 0.5, w - 1.0);
        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.16);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.40);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        // parte usada
        let used = f.get().clamp(0.0, 1.0);
        if used > 0.0 {
            let wd = (w * used).max(h);
            pill(cr, 0.0, wd);
            if used >= 0.9 { cr.set_source_rgb(0.88, 0.30, 0.28); }
            else { cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 1.0); }
            let _ = cr.fill();
        }
    });
    (area, frac)
}

// Linha de dispositivo: [ícone] | nome / barra / "X livres de Y". O ícone fica à esquerda, centrado na altura.
fn attach_usage_bar(row: &gtk::ListBoxRow, path: std::path::PathBuf) {
    let Some(outer) = row.child().and_then(|c| c.downcast::<gtk::Box>().ok()) else { return };
    let Some(name) = outer.last_child().and_then(|c| c.downcast::<gtk::Label>().ok()) else { return };
    if let Some(img) = outer.first_child() { img.set_valign(gtk::Align::Center); }
    outer.remove(&name);
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).valign(gtk::Align::Center).build();
    let (bar, frac) = usage_bar();
    let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).label("…").build();
    sub.add_css_class("dim-label");
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrFloat::new_scale(0.85));
    sub.set_attributes(Some(&attrs));
    col.append(&name);
    col.append(&bar);
    col.append(&sub);
    outer.append(&col);

    glib::spawn_future_local(async move {
        let res = gio::spawn_blocking(move || query_fs_usage(&path)).await;
        if let Ok(Some((total, free))) = res {
            frac.set((total.saturating_sub(free)) as f64 / total as f64);
            bar.queue_draw();
            let free_s = glib::format_size_full(free, glib::FormatSizeFlags::IEC_UNITS);
            let total_s = glib::format_size_full(total, glib::FormatSizeFlags::IEC_UNITS);
            sub.set_text(&crate::i18n::trf("free_of", &[("free", &free_s), ("total", &total_s)]));
        } else {
            bar.set_visible(false);
            sub.set_visible(false);
        }
    });
}

fn first_label(w: &gtk::Widget) -> Option<String> {
    if let Some(l) = w.downcast_ref::<gtk::Label>() { return Some(l.text().to_string()); }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(t) = first_label(&ch) { return Some(t); }
        c = ch.next_sibling();
    }
    None
}

fn row_label_text(row: &gtk::ListBoxRow) -> String {
    row.child().and_then(|c| first_label(&c)).unwrap_or_default()
}

fn attach_list_context_menu(
    list: &gtk::ListBox,
    paths: &Rc<RefCell<Vec<Option<PathBuf>>>>,
    cbs: SidebarCallbacks,
) {
    let popover = crate::ctxmenu::new_popover(list);
    // montado a cada abertura, para seguir a preferência de ícones (colorido, simbólico ou nenhum)
    let fill = |pop: &gtk::Popover, target: &std::path::Path| {
        use crate::{ctxmenu::Entry, menu::icon_for};
        let mk = |key: &str, ic: &[&str], act: &str| Entry::new(crate::i18n::tr(key), icon_for(ic), act);
        // a Rede não se remove, só se oculta (volta pelo editor de marcadores)
        let remove = if crate::network::is_dir(target) { mk("hide_shortcut", &["view-conceal", "list-remove"], "sb.remove") }
            else { mk("remove_shortcut", &["list-remove", "edit-delete"], "sb.remove") };
        crate::ctxmenu::set_sections(pop, vec![
            vec![mk("open", &["document-open"], "sb.open"), mk("open_tab", &["tab-new", "window-new"], "sb.open-tab"), mk("open_window", &["window-new"], "sb.open-window")],
            vec![mk("rename_shortcut", &["edit-rename", "document-edit"], "sb.rename"), mk("sidebar_color", &["applications-graphics", "color-select", "preferences-color"], "sb.color"), remove],
        ]);
    };
    let pop_destroy = popover.clone();
    list.connect_destroy(move |_| {
        pop_destroy.unparent();
    });

    let current_target: Rc<RefCell<Option<(PathBuf, String)>>> = Rc::new(RefCell::new(None));
    let group = gio::SimpleActionGroup::new();

    {
        let (tgt, cb) = (current_target.clone(), cbs.open_current.clone());
        let act = gio::SimpleAction::new("open", None);
        act.connect_activate(move |_, _| {
            if let Some((p, _)) = tgt.borrow().clone() {
                cb(p);
            }
        });
        group.add_action(&act);
    }
    {
        let (tgt, cb) = (current_target.clone(), cbs.open_new_tab.clone());
        let act = gio::SimpleAction::new("open-tab", None);
        act.connect_activate(move |_, _| {
            if let Some((p, _)) = tgt.borrow().clone() {
                cb(p);
            }
        });
        group.add_action(&act);
    }
    {
        let (tgt, cb) = (current_target.clone(), cbs.open_new_window.clone());
        let act = gio::SimpleAction::new("open-window", None);
        act.connect_activate(move |_, _| {
            if let Some((p, _)) = tgt.borrow().clone() {
                cb(p);
            }
        });
        group.add_action(&act);
    }
    {
        let (tgt, refresh_cb, parent_w) = (current_target.clone(), cbs.refresh_sidebar.clone(), list.clone());
        let act = gio::SimpleAction::new("rename", None);
        act.connect_activate(move |_, _| {
            let Some((p, old_lbl)) = tgt.borrow().clone() else { return };
            let top = parent_w.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let dlg = gtk::Window::builder()
                .modal(true)
                .title(crate::i18n::tr("rename_shortcut"))
                .default_width(340)
                .build();
            if let Some(ref w) = top {
                dlg.set_transient_for(Some(w));
            }
            let box_v = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(10)
                .margin_start(14)
                .margin_end(14)
                .margin_top(14)
                .margin_bottom(14)
                .build();
            let entry = gtk::Entry::builder().text(&old_lbl).build();
            entry.set_activates_default(true);
            let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
            let b_cancel = gtk::Button::with_label(&crate::i18n::tr("cancel"));
            let b_ok = gtk::Button::with_label(&crate::i18n::tr("ok"));
            b_ok.add_css_class("suggested-action");
            dlg.set_default_widget(Some(&b_ok));

            {
                let d = dlg.clone();
                b_cancel.connect_clicked(move |_| d.close());
            }
            {
                let (d, ent, path_ref, ref_cb) = (dlg.clone(), entry.clone(), p.clone(), refresh_cb.clone());
                let apply_fn = move || {
                    let mut bd = crate::bookmarks::BookmarksData::load();
                    bd.set_sidebar_label(&path_ref, &ent.text());
                    ref_cb();
                    d.close();
                };
                let af1 = apply_fn.clone();
                b_ok.connect_clicked(move |_| af1());
                entry.connect_activate(move |_| apply_fn());
            }

            btns.append(&b_cancel);
            btns.append(&b_ok);
            box_v.append(&entry);
            box_v.append(&btns);
            dlg.set_child(Some(&box_v));
            dlg.present();
        });
        group.add_action(&act);
    }
    {
        let (tgt, refresh_cb) = (current_target.clone(), cbs.refresh_sidebar.clone());
        let act = gio::SimpleAction::new("remove", None);
        act.connect_activate(move |_, _| {
            let Some((p, _)) = tgt.borrow().clone() else { return };
            let mut bd = crate::bookmarks::BookmarksData::load();
            bd.hide_sidebar_entry(&p);
            refresh_cb();
        });
        group.add_action(&act);
    }

    // slider de cor do item da lateral (rotação de matiz do ícone, salva por caminho)
    let cur_row: Rc<RefCell<Option<gtk::ListBoxRow>>> = Rc::new(RefCell::new(None));
    {
        let hue_pop = gtk::Popover::new();
        hue_pop.set_parent(list);
        let hp = hue_pop.clone();
        list.connect_destroy(move |_| hp.unparent());
        let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_start(10).margin_end(10).margin_top(10).margin_bottom(10).build();
        let adj = gtk::Adjustment::new(0.0, 0.0, 360.0, 1.0, 15.0, 0.0);
        let scale = crate::view::hue_scale(&adj);
        let badj = gtk::Adjustment::new(0.0, -100.0, 100.0, 1.0, 10.0, 0.0);
        let bscale = crate::view::bright_scale(&badj);
        let def = gtk::Button::with_label(&crate::i18n::tr("theme_default"));
        bx.append(&gtk::Label::builder().label(crate::i18n::tr("sidebar_color")).xalign(0.0).build());
        bx.append(&gtk::Label::builder().label(crate::i18n::tr("hue_label")).xalign(0.0).css_classes(["dim-label"]).build());
        bx.append(&scale);
        bx.append(&gtk::Label::builder().label(crate::i18n::tr("bright_label")).xalign(0.0).css_classes(["dim-label"]).build());
        bx.append(&bscale);
        bx.append(&def);
        hue_pop.set_child(Some(&bx));
        let busy = Rc::new(Cell::new(false));
        let apply = {
            let (tgt, row, busy, adj, badj) = (current_target.clone(), cur_row.clone(), busy.clone(), adj.clone(), badj.clone());
            Rc::new(move || {
                if busy.get() { return; }
                let Some((p, _)) = tgt.borrow().clone() else { return };
                let (hue, bright) = (adj.value(), badj.value());
                if let Some(hb) = row.borrow().as_ref().and_then(|r| r.child()).and_then(|c| c.first_child()).and_downcast::<crate::huebin::HueBin>() { hb.set_tint(hue as f32, bright as f32); }
                let mut bd = crate::bookmarks::BookmarksData::load();
                bd.set_sidebar_tint(&p.to_string_lossy(), hue, bright);
            })
        };
        { let ap = apply.clone(); adj.connect_value_changed(move |_| ap()); }
        { let ap = apply.clone(); badj.connect_value_changed(move |_| ap()); }
        { let (a, b, hp) = (adj.clone(), badj.clone(), hue_pop.clone()); def.connect_clicked(move |_| { a.set_value(0.0); b.set_value(0.0); hp.popdown(); }); }
        let (tgt, row, hp, a, b, busy, l) = (current_target.clone(), cur_row.clone(), hue_pop.clone(), adj.clone(), badj.clone(), busy.clone(), list.clone());
        let act = gio::SimpleAction::new("color", None);
        act.connect_activate(move |_, _| {
            let Some((p, _)) = tgt.borrow().clone() else { return };
            crate::view::sync_hue_class(&scale);
            busy.set(true);
            let bd = crate::bookmarks::BookmarksData::load();
            a.set_value(bd.sidebar_hues.get(&*p.to_string_lossy()).copied().unwrap_or(0.0));
            b.set_value(bd.sidebar_brights.get(&*p.to_string_lossy()).copied().unwrap_or(0.0));
            busy.set(false);
            if let Some(r) = row.borrow().as_ref() {
                if let Some(bnd) = r.compute_bounds(&l) { hp.set_pointing_to(Some(&gdk::Rectangle::new(bnd.x() as i32, bnd.y() as i32, bnd.width() as i32, bnd.height() as i32))); }
            }
            hp.popup();
        });
        group.add_action(&act);
    }

    // menu de uma categoria própria (botão direito no cabeçalho): Renomear / Remover
    let cat_pop = crate::ctxmenu::new_popover(list);
    { let cp = cat_pop.clone(); list.connect_destroy(move |_| cp.unparent()); }
    let cat_target: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    for (name, remove) in [("cat-rename", false), ("cat-remove", true)] {
        let (ct, l, refresh) = (cat_target.clone(), list.clone(), cbs.refresh_sidebar.clone());
        let act = gio::SimpleAction::new(name, None);
        act.connect_activate(move |_, _| {
            let Some(id) = ct.borrow().clone() else { return };
            let Some(win) = l.root().and_then(|r| r.downcast::<gtk::Window>().ok()) else { return };
            if remove { crate::categories::remove(&win, &id, refresh.clone()); } else { crate::categories::rename(&win, &id, refresh.clone()); }
        });
        group.add_action(&act);
    }

    list.insert_action_group("sb", Some(&group));

    let gesture = gtk::GestureClick::builder()
        .button(3)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let (pop, l_ref, p_ref, tgt_ref, row_ref) = (popover.clone(), list.clone(), paths.clone(), current_target.clone(), cur_row.clone());
    let (cat_pop2, cat_tgt) = (cat_pop.clone(), cat_target.clone());
    gesture.connect_pressed(move |g, _n, x, y| {
        let Some(row) = l_ref.row_at_y(y as i32) else { return };
        let idx = row.index();
        if idx < 0 { return; }
        let target = p_ref.borrow().get(idx as usize).cloned().flatten();
        let Some(target_p) = target else {
            // cabeçalho de seção: só as categorias próprias têm menu
            let sec: Option<String> = unsafe { row.data::<String>("gv-section").map(|p| p.as_ref().clone()) };
            if let Some(cid) = sec.as_deref().and_then(crate::bookmarks::category_of_section) {
                *cat_tgt.borrow_mut() = Some(cid.to_string());
                g.set_state(gtk::EventSequenceState::Claimed);
                use crate::{ctxmenu::Entry, menu::icon_for};
                crate::ctxmenu::set_sections(&cat_pop2, vec![vec![
                    Entry::new(crate::i18n::tr("rename_category"), icon_for(&["edit-rename", "document-edit"]), "sb.cat-rename"),
                    Entry::new(crate::i18n::tr("remove_category"), icon_for(&["list-remove", "edit-delete"]), "sb.cat-remove"),
                ]]);
                cat_pop2.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                cat_pop2.popup();
            }
            return;
        };
        let lbl = row_label_text(&row);
        *tgt_ref.borrow_mut() = Some((target_p.clone(), lbl));
        *row_ref.borrow_mut() = Some(row.clone());
        g.set_state(gtk::EventSequenceState::Claimed);
        fill(&pop, &target_p);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.popup();
    });
    list.add_controller(gesture);
}
