// Propriedades: Geral (inclui as dimensões da imagem e a troca do ícone), Permissões, Abrir com e Emblemas.
// Ícone personalizado e emblemas ficam nos metadados do arquivo (metadata::custom-icon, metadata::emblems),
// o mesmo padrão do Nemo/Nautilus. Vários itens selecionados: só um resumo na aba Geral.
use gtk::{gio, glib, prelude::*};
use std::{os::unix::fs::PermissionsExt, path::{Path, PathBuf}, rc::Rc};

const QUERY: &str = "standard::*,time::*,owner::user,owner::group,metadata::custom-icon,metadata::emblems";

const EMBLEMS: &[&str] = &[
    "emblem-important", "emblem-favorite", "emblem-default", "emblem-ok", "emblem-new", "emblem-urgent",
    "emblem-photos", "emblem-documents", "emblem-music", "emblem-videos", "emblem-system", "emblem-readonly",
    "emblem-unreadable", "emblem-shared", "emblem-web", "emblem-synchronizing",
];

// Tamanho total e número de itens (recursivo), para pastas.
fn tree_stats(p: &Path) -> (u64, usize) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return (0, 0) };
    if !m.is_dir() { return (m.len(), 1); }
    let (mut bytes, mut n) = (0u64, 0usize);
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let (b, c) = tree_stats(&e.path());
            bytes += b;
            n += c;
        }
    }
    (bytes, n)
}

fn size_text(b: u64) -> String {
    let human = glib::format_size_full(b, glib::FormatSizeFlags::IEC_UNITS).to_string();
    crate::i18n::trf("size_bytes", &[("size", &human), ("bytes", &b.to_string())])
}

fn set_meta(file: &gio::File, f: impl FnOnce(&gio::FileInfo)) {
    let i = gio::FileInfo::new();
    f(&i);
    let _ = file.set_attributes_from_info(&i, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
}

// Datas guardadas como número (segundos): time::access, time::created.
fn when_attr(info: &gio::FileInfo, key: &str) -> String {
    when(info.attribute_as_string(key).and_then(|s| s.parse::<i64>().ok()).and_then(|t| glib::DateTime::from_unix_local(t).ok()))
}

fn when(d: Option<glib::DateTime>) -> String { crate::i18n::format_date(d) }

fn grid_row(g: &gtk::Grid, row: i32, label: &str, value: &gtk::Widget) {
    let l = gtk::Label::builder().label(label).xalign(1.0).yalign(0.0).build();
    l.add_css_class("dim-label");
    value.set_halign(gtk::Align::Start);
    g.attach(&l, 0, row, 1, 1);
    g.attach(value, 1, row, 1, 1);
}

fn text_value(t: &str) -> gtk::Label {
    gtk::Label::builder().label(t).xalign(0.0).selectable(true).wrap(true).build()
}

// Troca o alvo do symlink sem apagar o nome se a criação falhar (grava um temporário e renomeia por cima).
fn set_symlink_target(link: &Path, new_target: &str) -> Result<(), String> {
    let new_target = new_target.trim();
    let cur = std::fs::read_link(link).map_err(|e| e.to_string())?;
    if new_target.is_empty() || cur.to_string_lossy() == new_target { return Ok(()); }
    let name = link.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "link".into());
    let tmp = link.with_file_name(format!(".gaveta-link-{name}"));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(new_target, &tmp).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&tmp, link) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

// "Destino do link:" + campo editável + botão que segue o link (mesmo ícone do menu de contexto).
fn link_target_row(win: &gtk::Window, parent: &gtk::Window, path: &Path, target: &str) -> gtk::Box {
    let row = gtk::Box::builder().spacing(6).hexpand(true).build();
    let entry = gtk::Entry::builder().text(target).hexpand(true).width_chars(28).build();
    let go = gtk::Button::new();
    let img = gtk::Image::builder().pixel_size(16).build();
    match crate::menu::icon_for(&["go-jump"]) {
        Some(g) => img.set_from_gicon(&g),
        None => img.set_icon_name(Some("go-jump")),
    }
    go.set_child(Some(&img));
    go.set_tooltip_text(Some(&crate::i18n::tr("mn_follow_link")));
    go.set_valign(gtk::Align::Center);
    row.append(&entry);
    row.append(&go);
    let path = path.to_path_buf();
    let apply = {
        let (entry, path, win) = (entry.clone(), path.clone(), win.clone());
        Rc::new(move || -> bool {
            let typed = entry.text();
            if typed.trim().is_empty() {
                if let Ok(cur) = std::fs::read_link(&path) { entry.set_text(cur.to_string_lossy().as_ref()); }
                return true;
            }
            match set_symlink_target(&path, &typed) {
                Ok(()) => true,
                Err(e) => {
                    if let Ok(cur) = std::fs::read_link(&path) { entry.set_text(cur.to_string_lossy().as_ref()); }
                    gtk::AlertDialog::builder().message(crate::i18n::tr("link_target_failed")).detail(&e).build().show(Some(&win));
                    false
                }
            }
        })
    };
    {
        let apply = apply.clone();
        entry.connect_activate(move |_| { apply(); });
    }
    {
        let apply = apply.clone();
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| { apply(); });
        entry.add_controller(focus);
    }
    {
        let (apply, win, parent, path) = (apply.clone(), win.clone(), parent.clone(), path.clone());
        go.connect_clicked(move |_| {
            if !apply() { return; }
            win.close();
            let arg = path.to_string_lossy().into_owned().to_variant();
            let _ = parent.activate_action("win.reveal-path", Some(&arg));
        });
    }
    row
}

fn page_box() -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_start(16).margin_end(16).margin_top(14).margin_bottom(14).build()
}

fn show_icon(img: &gtk::Image, info: &gio::FileInfo, path: &Path) {
    let custom = info.attribute_string("metadata::custom-icon").filter(|u| !u.is_empty())
        .and_then(|u| gio::File::for_uri(&u).path());
    // .desktop: o ícone declarado no Icon=, igual ao da grade/lista
    let desktop = if info.file_type() != gio::FileType::Directory
        && crate::icon::is_desktop_file(path, info.content_type().as_deref())
    {
        let mtime = info.modification_date_time().map_or(0, |d| d.to_unix());
        crate::icon::desktop_icon(path, mtime, info.size())
    } else {
        None
    };
    match custom {
        Some(p) => img.set_from_file(Some(p)),
        None => match desktop.or_else(|| info.icon()) {
            Some(g) => img.set_from_gicon(&g),
            None => img.set_icon_name(Some("text-x-generic")),
        },
    }
}

// Permissões de um ou vários itens. Com vários, cada caixa mostra o estado comum (marcada, desmarcada ou
// "misto"); mexer numa caixa muda só aquele bit em todos os itens.
fn perms_page(paths: Vec<PathBuf>, owner_line: Option<String>) -> gtk::Box {
    let perms = page_box();
    if let Some(t) = owner_line { perms.append(&text_value(&t)); }
    let modes = move |ps: &[PathBuf]| -> Vec<u32> { ps.iter().map(|p| std::fs::metadata(p).map(|m| m.permissions().mode()).unwrap_or(0)).collect() };
    let paths = Rc::new(paths);
    let pg = gtk::Grid::builder().column_spacing(16).row_spacing(6).build();
    for (c, t) in [crate::i18n::tr("perm_read"), crate::i18n::tr("perm_write"), crate::i18n::tr("perm_exec")].iter().enumerate() {
        pg.attach(&gtk::Label::new(Some(t)), c as i32 + 1, 0, 1, 1);
    }
    let checks: Rc<Vec<gtk::CheckButton>> = Rc::new((0..9).map(|_| gtk::CheckButton::new()).collect());
    let busy = Rc::new(std::cell::Cell::new(false));
    let refresh = {
        let (checks, paths, busy) = (checks.clone(), paths.clone(), busy.clone());
        Rc::new(move || {
            busy.set(true);
            let ms = modes(&paths);
            for (i, c) in checks.iter().enumerate() {
                let bit = 0o400u32 >> i;
                let on = ms.iter().filter(|m| **m & bit != 0).count();
                c.set_inconsistent(false);
                if on == ms.len() && !ms.is_empty() { c.set_active(true); }
                else if on == 0 { c.set_active(false); }
                else { c.set_active(true); c.set_inconsistent(true); }
            }
            busy.set(false);
        })
    };
    refresh();
    for (r, t) in [crate::i18n::tr("owner"), crate::i18n::tr("group"), crate::i18n::tr("others")].iter().enumerate() {
        pg.attach(&gtk::Label::builder().label(t.as_str()).xalign(0.0).build(), 0, r as i32 + 1, 1, 1);
        for c in 0..3 { pg.attach(&checks[r * 3 + c], c as i32 + 1, r as i32 + 1, 1, 1); }
    }
    perms.append(&pg);
    let perr = gtk::Label::builder().xalign(0.0).wrap(true).build();
    perr.add_css_class("error");
    perms.append(&perr);
    for (i, c) in checks.iter().enumerate() {
        let (paths, perr, busy, refresh) = (paths.clone(), perr.clone(), busy.clone(), refresh.clone());
        c.connect_toggled(move |c| {
            if busy.get() { return; }
            let bit = 0o400u32 >> i;
            let on = c.is_active();
            let mut err = String::new();
            for p in paths.iter() {
                let old = std::fs::metadata(p).map(|m| m.permissions().mode()).unwrap_or(0);
                let m = if on { old | bit } else { old & !bit };
                if m != old {
                    if let Err(e) = std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)) { err = crate::i18n::trf("perm_error", &[("error", &e.to_string())]); }
                }
            }
            perr.set_text(&err);
            refresh();
        });
    }
    perms
}

// Aba "Abrir com": o mesmo seletor da janela "Outro aplicativo…".
fn open_with_page(win: &gtk::Window, paths: &[PathBuf]) -> gtk::Box {
    let pg = page_box();
    let ct = crate::openwith::common_type(paths);
    let chooser = crate::openwith::chooser(win, &ct, Rc::new(|_| {}), None);
    chooser.root.set_vexpand(true);
    pg.append(&chooser.root);
    // o Chooser só guarda o estado interno; o widget raiz continua vivo enquanto a aba existir
    unsafe { pg.set_data("gv-chooser", chooser); }
    pg
}

pub fn open(parent: &gtk::Window, paths: Vec<PathBuf>, on_changed: Rc<dyn Fn()>) {
    let win = gtk::Window::builder().transient_for(parent).title(crate::i18n::tr("props_title")).default_width(500).default_height(580).build();
    let nb = gtk::Notebook::new();
    win.set_child(Some(&nb));

    // ---- vários itens: resumo ----
    if paths.len() != 1 {
        let pg = page_box();
        pg.append(&gtk::Label::builder().label(crate::i18n::trn("selected_summary", paths.len() as u64)).xalign(0.0).build());
        let total = text_value(&crate::i18n::tr("calculating"));
        pg.append(&total);
        nb.append_page(&pg, Some(&gtk::Label::new(Some(&crate::i18n::tr("tab_general")))));
        let paths_stats = paths.clone();
        glib::spawn_future_local(async move {
            if let Ok((b, n)) = gio::spawn_blocking(move || paths_stats.iter().map(|p| tree_stats(p)).fold((0, 0), |a, x| (a.0 + x.0, a.1 + x.1))).await {
                total.set_label(&crate::i18n::trf("total_size", &[("size", &size_text(b)), ("n", &n.to_string())]));
            }
        });
        nb.append_page(&perms_page(paths.clone(), None), Some(&gtk::Label::new(Some(&crate::i18n::tr("tab_permissions")))));
        if paths.iter().all(|p| !p.is_dir()) {
            nb.append_page(&open_with_page(&win, &paths), Some(&gtk::Label::new(Some(&crate::i18n::tr("open_with")))));
        }
        win.present();
        return;
    }

    let p = paths[0].clone();
    let file = gio::File::for_path(&p);
    let is_link = std::fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    let info = match file.query_info(QUERY, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).or_else(|e| {
        if is_link { file.query_info(QUERY, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE) } else { Err(e) }
    }) {
        Ok(i) => i,
        Err(e) => {
            let msg = crate::i18n::tr("cannot_read_props");
            gtk::AlertDialog::builder().message(msg.as_str()).detail(e.message()).build().show(Some(parent));
            return;
        }
    };
    let is_dir = info.file_type() == gio::FileType::Directory;
    let ct = info.content_type().map(|c| c.to_string()).unwrap_or_default();

    // ---------------- Geral ----------------
    let general = page_box();
    let head = gtk::Box::builder().spacing(12).build();
    let img = gtk::Image::builder().pixel_size(64).build();
    show_icon(&img, &info, &p);
    let name = gtk::Entry::builder().text(info.display_name().as_str()).hexpand(true).valign(gtk::Align::Center).build();
    head.append(&img);
    head.append(&name);
    general.append(&head);
    {
        let (p, w, cb) = (p.clone(), win.clone(), on_changed.clone());
        name.connect_activate(move |e| {
            let new = e.text().to_string();
            if new.is_empty() || new.contains('/') { return; }
            if std::fs::rename(&p, p.with_file_name(&new)).is_ok() { w.close(); cb(); }
        });
    }
    let icon_row = gtk::Box::builder().spacing(8).build();
    let pick = gtk::Button::with_label(&crate::i18n::tr("change_icon"));
    let reset = gtk::Button::with_label(&crate::i18n::tr("default_icon"));
    icon_row.append(&pick);
    icon_row.append(&reset);
    general.append(&icon_row);
    let refresh_icon = {
        let (file, img, p) = (file.clone(), img.clone(), p.clone());
        move || {
            if let Ok(i) = file.query_info(QUERY, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) { show_icon(&img, &i, &p); }
        }
    };
    {
        let (file, w, cb, refresh) = (file.clone(), win.clone(), on_changed.clone(), refresh_icon.clone());
        pick.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::new();
            dlg.set_title(&crate::i18n::tr("choose_icon"));
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(&crate::i18n::tr("images")));
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dlg.set_filters(Some(&filters));
            let (file, cb, refresh) = (file.clone(), cb.clone(), refresh.clone());
            dlg.open(Some(&w), gio::Cancellable::NONE, move |r| {
                if let Ok(chosen) = r {
                    set_meta(&file, |i| i.set_attribute_string("metadata::custom-icon", &chosen.uri()));
                    refresh();
                    cb();
                }
            });
        });
    }
    {
        let (file, cb, refresh) = (file.clone(), on_changed.clone(), refresh_icon.clone());
        reset.connect_clicked(move |_| {
            set_meta(&file, |i| i.set_attribute_string("metadata::custom-icon", ""));
            refresh();
            cb();
        });
    }

    let g = gtk::Grid::builder().column_spacing(12).row_spacing(8).margin_top(6).build();
    let desc = if ct.is_empty() { "—".to_string() } else { format!("{} ({ct})", gio::content_type_get_description(&ct)) };
    let size = text_value(&if is_dir { crate::i18n::tr("calculating") } else { String::new() });
    if !is_dir { size.set_label(&size_text(info.size().max(0) as u64)); }
    let mut row = 0;
    let mut add = |label: &str, w: &gtk::Widget| { grid_row(&g, row, label, w); row += 1; };
    add(&crate::i18n::tr("type_label"), text_value(&desc).upcast_ref());
    if let Ok(target) = std::fs::read_link(&p) {
        let row = link_target_row(&win, parent, &p, &target.to_string_lossy());
        add(&crate::i18n::tr("link_target_label"), row.upcast_ref());
        row.set_halign(gtk::Align::Fill);
        row.set_hexpand(true);
    }
    add(&if is_dir { crate::i18n::tr("content") } else { crate::i18n::tr("size") }, size.upcast_ref());
    add(&crate::i18n::tr("location"), text_value(&p.parent().map(|d| d.display().to_string()).unwrap_or_default()).upcast_ref());
    add(&crate::i18n::tr("modified"), text_value(&when(info.modification_date_time())).upcast_ref());
    add(&crate::i18n::tr("accessed"), text_value(&when_attr(&info, "time::access")).upcast_ref());
    add(&crate::i18n::tr("created"), text_value(&when_attr(&info, "time::created")).upcast_ref());
    if let Some((_, w, h)) = gtk::gdk_pixbuf::Pixbuf::file_info(&p) {
        add(&crate::i18n::tr("dimensions"), text_value(&crate::i18n::trf("dimensions_value", &[("w", &w.to_string()), ("h", &h.to_string())])).upcast_ref());
    }
    general.append(&g);
    if is_dir {
        let p2 = p.clone();
        glib::spawn_future_local(async move {
            if let Ok((b, n)) = gio::spawn_blocking(move || tree_stats(&p2)).await {
                let n = n.saturating_sub(1);
                let label = crate::i18n::trn("dir_stats", n as u64).replace("{size}", &size_text(b));
                size.set_label(&label);
            }
        });
    }
    nb.append_page(&general, Some(&gtk::Label::new(Some(&crate::i18n::tr("tab_general")))));

    // ---------------- Permissões ----------------
    let perms = perms_page(vec![p.clone()], Some(crate::i18n::trf("owner_group", &[
        ("user", &info.attribute_string("owner::user").map(|s| s.to_string()).unwrap_or_else(|| "—".into())),
        ("group", &info.attribute_string("owner::group").map(|s| s.to_string()).unwrap_or_else(|| "—".into())),
    ])));
    nb.append_page(&perms, Some(&gtk::Label::new(Some(&crate::i18n::tr("tab_permissions")))));

    // ---------------- Abrir com (só arquivos) ----------------
    if !is_dir && !ct.is_empty() {
        nb.append_page(&open_with_page(&win, &[p.clone()]), Some(&gtk::Label::new(Some(&crate::i18n::tr("open_with")))));
    }

    // ---------------- Emblemas ----------------
    let em = page_box();
    em.append(&gtk::Label::builder().label(crate::i18n::tr("emblems_hint")).xalign(0.0).build());
    let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).max_children_per_line(8).homogeneous(true).build();
    let current: Vec<String> = info.attribute_stringv("metadata::emblems").iter().map(|s| s.to_string()).collect();
    let theme = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    let shown: Vec<&str> = EMBLEMS.iter().copied().filter(|n| theme.as_ref().map_or(true, |t| t.has_icon(n))).collect();
    let buttons: Rc<Vec<(String, gtk::ToggleButton)>> = Rc::new(shown.iter().map(|n| {
        let b = gtk::ToggleButton::builder().tooltip_text(*n).build();
        b.set_child(Some(&gtk::Image::builder().icon_name(*n).pixel_size(32).build()));
        b.set_active(current.iter().any(|c| c == n));
        flow.append(&b);
        (n.to_string(), b)
    }).collect());
    for (_, b) in buttons.iter() {
        let (buttons, file, cb) = (buttons.clone(), file.clone(), on_changed.clone());
        b.connect_toggled(move |_| {
            let on: Vec<String> = buttons.iter().filter(|(_, b)| b.is_active()).map(|(n, _)| n.clone()).collect();
            let refs: Vec<&str> = on.iter().map(|s| s.as_str()).collect();
            set_meta(&file, |i| i.set_attribute_stringv("metadata::emblems", refs.as_slice()));
            cb();
        });
    }
    em.append(&gtk::ScrolledWindow::builder().child(&flow).vexpand(true).build());
    nb.append_page(&em, Some(&gtk::Label::new(Some(&crate::i18n::tr("emblems")))));

    win.present();
}
