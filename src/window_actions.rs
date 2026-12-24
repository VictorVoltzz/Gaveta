// Ações extras da janela (menu superior completo, estilo Nemo). Fica separado de window.rs só para não
// inchar o arquivo: é um submódulo dele e enxerga as funções e tipos privados (`Ui`, `current`, `navigate`…).
use super::*;

pub(super) struct Handles {
    pub b_side: gtk::ToggleButton,
    pub b_prev: gtk::ToggleButton,
    pub b_tree: gtk::ToggleButton,
    pub b_loc: gtk::Button,
    pub b_thumbs: gtk::Button,
    pub status: gtk::Label,
    pub open_prefs: Rc<dyn Fn()>,
}

// Estado que o menu superior consulta cada vez que abre.
pub(super) fn menu_state(ui: &Ui) -> crate::menubar::State {
    let mut s = crate::menubar::State::default();
    let Some(t) = current(ui) else { return s };
    let ps = selected_paths(&t);
    s.count = ps.len();
    s.dirs = ps.iter().filter(|p| p.is_dir()).count();
    s.links = ps.iter().filter(|p| p.symlink_metadata().map_or(false, |m| m.file_type().is_symlink())).count();
    s.content_type = ps.first().map(|p| crate::openwith::content_type_of(p));
    s.split = t.group.upgrade().map_or(false, |g| g.panes.borrow().len() > 1);
    s.clipboard = super::clip_available();
    s.undo_label = ui.undo_stack.borrow().last().map(|op| op.label());
    s.redo_label = ui.redo_stack.borrow().last().map(|op| op.label());
    s.folder = tab_path(&t);
    s.paths = ps;
    s
}

// Janela pequena com uma linha de texto (padrão de seleção, endereço de servidor).
fn ask_text(parent: &gtk::ApplicationWindow, title: &str, label: &str, ok_label: &str, ok: Rc<dyn Fn(String)>) {
    let win = gtk::Window::builder().transient_for(parent).modal(true).title(title).default_width(420).build();
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
        .margin_top(16).margin_bottom(16).margin_start(16).margin_end(16).build();
    col.append(&gtk::Label::builder().label(label).xalign(0.0).wrap(true).build());
    let entry = gtk::Entry::builder().hexpand(true).activates_default(true).build();
    col.append(&entry);
    let row = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    let go = gtk::Button::with_label(ok_label);
    go.add_css_class("suggested-action");
    row.append(&cancel);
    row.append(&go);
    col.append(&row);
    win.set_child(Some(&col));
    win.set_default_widget(Some(&go));
    { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
    let fire = { let (w, e) = (win.clone(), entry.clone()); Rc::new(move || { let t = e.text().to_string(); w.close(); if !t.trim().is_empty() { ok(t); } }) };
    { let f = fire.clone(); go.connect_clicked(move |_| f()); }
    { let f = fire; entry.connect_activate(move |_| f()); }
    win.present();
    entry.grab_focus();
}

// Padrão estilo shell ("*.txt", "foto?.png") -> expressão regular ancorada.
fn glob_to_regex(g: &str) -> String {
    let mut r = String::from("^");
    for c in g.chars() {
        match c { '*' => r.push_str(".*"), '?' => r.push('.'), c => r.push_str(&regex::escape(&c.to_string())) }
    }
    r.push('$');
    r
}

fn other_pane_path(t: &Tab) -> Option<PathBuf> {
    let g = t.group.upgrade()?;
    let panes = g.panes.borrow();
    if panes.len() != 2 { return None; }
    panes.get(1 - g.active.get().min(1)).and_then(|p| tab_path(p))
}

fn do_transfer(u: &Rc<Ui>, srcs: Vec<PathBuf>, dest: PathBuf, mv: bool) {
    // não faz sentido mover para onde já está, nem uma pasta para dentro dela mesma
    let srcs: Vec<PathBuf> = srcs.into_iter().filter(|s| !(mv && s.parent() == Some(dest.as_path())) && !dest.starts_with(s)).collect();
    if srcs.is_empty() { return; }
    let on_done: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(|_| {});
    transfer_recorded(u, srcs, dest, mv, on_done);
}

// Cria links simbólicos de `srcs` dentro de `dest`. No mesmo lugar do original o link recebe " (1)", " (2)"…
// (antes da extensão); em outra pasta mantém o nome igual. Devolve os links criados.
pub(super) fn create_links(srcs: &[PathBuf], dest: &Path) -> Vec<PathBuf> {
    let mut made = vec![];
    for src in srcs {
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let same_place = src.parent() == Some(dest);
        let mut link = dest.join(&name);
        if same_place || link.symlink_metadata().is_ok() {
            let (stem, ext) = if src.is_dir() { (name.clone(), String::new()) } else {
                (src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone()),
                 src.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default())
            };
            let mut n = 1;
            loop {
                link = dest.join(format!("{stem} ({n}){ext}"));
                if link.symlink_metadata().is_err() { break; }
                n += 1;
            }
        }
        let target = std::fs::canonicalize(src.parent().unwrap_or(Path::new("/"))).map(|d| d.join(&name)).unwrap_or_else(|_| src.clone());
        if std::os::unix::fs::symlink(&target, &link).is_ok() { made.push(link); }
    }
    made
}

fn transfer(u: &Rc<Ui>, mv: bool, dest: &str) {
    let Some(t) = current(u) else { return };
    let srcs = selected_paths(&t);
    if srcs.is_empty() { return; }
    match dest {
        "home" => do_transfer(u, srcs, glib::home_dir(), mv),
        "desktop" => do_transfer(u, srcs, glib::user_special_dir(glib::UserDirectory::Desktop).unwrap_or_else(|| glib::home_dir().join("Desktop")), mv),
        "other" => { if let Some(p) = other_pane_path(&t) { do_transfer(u, srcs, p, mv); } }
        "browse" => {
            let dlg = gtk::FileDialog::new();
            dlg.set_title(&i18n::tr(if mv { "move_to" } else { "copy_to" }));
            let u2 = u.clone();
            dlg.select_folder(Some(&u.win), None::<&gio::Cancellable>, move |r| {
                if let Some(p) = r.ok().and_then(|f| f.path()) { do_transfer(&u2, srcs, p, mv); }
            });
        }
        _ => {}
    }
}

// Nome livre ao lado do original: "arquivo (cópia).txt", "arquivo (cópia 2).txt"…
fn sibling_name(p: &Path, suffix: &str) -> PathBuf {
    let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    let (stem, ext) = if p.is_dir() { (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), String::new()) } else {
        (p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
         p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default())
    };
    let mut cand = dir.join(format!("{stem}{suffix}{ext}"));
    let mut n = 2;
    while cand.symlink_metadata().is_ok() {
        cand = dir.join(format!("{stem}{} {n}){ext}", suffix.trim_end_matches(')')));
        n += 1;
    }
    cand
}

pub(super) fn copy_tree_pub(src: &Path, dst: &Path) -> std::io::Result<()> { copy_tree(src, dst) }

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(src)?;
    if md.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(src)?, dst)
    } else if md.is_dir() {
        std::fs::create_dir(dst)?;
        for e in std::fs::read_dir(src)? { let e = e?; copy_tree(&e.path(), &dst.join(e.file_name()))?; }
        Ok(())
    } else {
        std::fs::copy(src, dst).map(|_| ())
    }
}

// Pasta alvo de "Abrir no terminal"/"Abrir como administrador": a pasta selecionada, ou a atual.
fn target_dir(t: &Tab) -> Option<PathBuf> {
    let sel = selected_paths(t);
    match sel.as_slice() { [p] if p.is_dir() => Some(p.clone()), _ => tab_path(t) }
}

fn reveal(u: &Rc<Ui>, target: PathBuf) {
    if target.is_dir() { navigate(u, &gio::File::for_path(&target)); return; }
    let Some(parent) = target.parent() else { return };
    navigate(u, &gio::File::for_path(parent));
    if let Some(t) = current(u) { select_after(&t, vec![target]); }
}

// Resolve o link até o arquivo ou pasta final. Pasta: entra nela. Arquivo: abre a pasta e o seleciona.
fn follow_path(u: &Rc<Ui>, p: &Path) {
    match std::fs::canonicalize(p) {
        Ok(target) => reveal(u, target),
        Err(_) => movable_dialog(&u.win, &i18n::tr("mn_follow_link"), &i18n::tr("mn_follow_missing"), &p.display().to_string(), None, None),
    }
}

pub(super) fn register(ui: &Rc<Ui>, win: &gtk::ApplicationWindow, h: Handles) {
    let add = |name: &str, f: Rc<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        win.add_action(&a);
    };
    let add_s = |name: &str, f: Rc<dyn Fn(String)>| {
        let a = gio::SimpleAction::new(name, Some(&String::static_variant_type()));
        a.connect_activate(move |_, v| { if let Some(s) = v.and_then(|v| v.get::<String>()) { f(s); } });
        win.add_action(&a);
    };

    // ---- Arquivo ----
    {
        let u = ui.clone();
        add_s("new-from-template", Rc::new(move |src| {
            let Some(t) = current(&u) else { return };
            let Some(base) = tab_path(&t) else { return };
            let (stem, ext) = if src.is_empty() {
                (i18n::tr("mn_empty_doc_name"), ".txt".to_string())
            } else {
                let p = PathBuf::from(&src);
                (p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                 p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default())
            };
            let mut cand = base.join(format!("{stem}{ext}"));
            let mut n = 1u32;
            while cand.exists() { cand = base.join(format!("{stem} ({n}){ext}")); n += 1; }
            let created = if src.is_empty() { std::fs::write(&cand, "").is_ok() } else { std::fs::copy(&src, &cand).is_ok() };
            if created {
                record_undo(&u, UndoOp { kind: UndoKind::Created, pairs: vec![(PathBuf::from(&src), cand.clone())], created_dir: false });
            }
            // sem recarregar a pasta (o monitor já mostra o item): seleciona e abre a edição do nome
            select_after(&t, vec![cand.clone()]);
            inline_rename(&u, &t, cand);
        }));
    }
    {
        let u = ui.clone();
        add("open-new-window", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let Ok(exe) = std::env::current_exe() else { return };
            for p in selected_paths(&t).iter().filter(|p| p.is_dir()) { let _ = std::process::Command::new(&exe).arg(p).spawn(); }
        }));
    }
    {
        let u = ui.clone();
        add("open-as-root", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let (Some(dir), Ok(exe)) = (target_dir(&t), std::env::current_exe()) else { return };
            // pkexec limpa o ambiente: repassa o que o GTK precisa para abrir a janela na sessão atual
            let mut cmd = std::process::Command::new("pkexec");
            cmd.arg("env");
            for k in ["DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "GDK_BACKEND"] {
                if let Ok(v) = std::env::var(k) { cmd.arg(format!("{k}={v}")); }
            }
            let _ = cmd.arg(exe).arg(dir).spawn();
        }));
    }
    {
        let u = ui.clone();
        add("follow-link", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            if let [p] = selected_paths(&t).as_slice() { follow_path(&u, p); }
        }));
    }
    {
        let u = ui.clone();
        add_s("reveal-path", Rc::new(move |s| follow_path(&u, Path::new(&s))));
    }
    {
        let u = ui.clone();
        add("open-containing", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            if let [p] = selected_paths(&t).as_slice() {
                let real = favorites::real_target(p).unwrap_or_else(|| p.clone());
                if let Some(parent) = real.parent() {
                    navigate(&u, &gio::File::for_path(parent));
                    if let Some(t) = current(&u) { select_after(&t, vec![real]); }
                }
            }
        }));
    }
    {
        let u = ui.clone();
        add("connect-server", Rc::new(move || {
            let u2 = u.clone();
            ask_text(&u.win, &i18n::tr("mn_connect_server_title"), &i18n::tr("mn_connect_server_hint"), &i18n::tr("mn_connect"), Rc::new(move |text| {
                let file = gio::File::for_commandline_arg(text.trim());
                let op = gtk::MountOperation::new(Some(&u2.win));
                let (u3, f2) = (u2.clone(), file.clone());
                file.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, move |res| {
                    let ok = match &res { Ok(()) => true, Err(e) => e.matches(gio::IOErrorEnum::AlreadyMounted) };
                    if ok {
                        match f2.path() {
                            Some(p) => navigate(&u3, &gio::File::for_path(p)),
                            None => movable_dialog(&u3.win, &i18n::tr("mn_connect_server_title"), &i18n::tr("mn_connect_nopath"), "", None, None),
                        }
                    } else if let Err(e) = res {
                        movable_dialog(&u3.win, &i18n::tr("mn_connect_server_title"), &i18n::tr("mn_connect_failed"), &e.to_string(), None, None);
                    }
                });
            }));
        }));
    }
    {
        let w = win.clone();
        add("close-all", Rc::new(move || { if let Some(app) = w.application() { for x in app.windows() { x.close(); } } }));
    }

    // ---- Editar ----
    {
        let u = ui.clone();
        add("paste-into", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let sel = selected_paths(&t);
            let [dest] = sel.as_slice() else { return };
            if !dest.is_dir() { return; }
            let dest = dest.clone();
            let u2 = u.clone();
            super::with_clip(move |clip| {
                let Some((srcs, cut)) = clip else { return };
                if cut { super::clip_consumed(); }
                let on_done: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(|_| {});
                transfer_recorded(&u2, srcs, dest, cut, on_done);
            });
        }));
    }
    { let u = ui.clone(); add_s("copy-to-dest", Rc::new(move |d| transfer(&u, false, &d))); }
    { let u = ui.clone(); add_s("move-to-dest", Rc::new(move |d| transfer(&u, true, &d))); }
    {
        let u = ui.clone();
        add("select-pattern", Rc::new(move || {
            let u2 = u.clone();
            ask_text(&u.win, &i18n::tr("mn_select_pattern_title"), &i18n::tr("mn_select_pattern_hint"), &i18n::tr("mn_select"), Rc::new(move |pat| {
                let Some(t) = current(&u2) else { return };
                let Ok(spec) = regex::Regex::new(&glob_to_regex(pat.trim())) else { return };
                t.sel.unselect_all();
                for i in 0..t.sel.n_items() {
                    if let Some(info) = t.sel.item(i).and_downcast::<gio::FileInfo>() {
                        if spec.is_match(info.display_name().as_str()) { t.sel.select_item(i, false); }
                    }
                }
            }));
        }));
    }
    {
        let u = ui.clone();
        add("duplicate", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let (srcs, suffix) = (selected_paths(&t), i18n::tr("mn_copy_suffix"));
            if srcs.is_empty() { return; }
            let pairs: Vec<(PathBuf, PathBuf)> = srcs.iter().map(|p| (p.clone(), sibling_name(p, &suffix))).collect();
            let u2 = u.clone();
            // fora da thread principal: pastas grandes não travam a janela
            glib::spawn_future_local(async move {
                let work = pairs.clone();
                let done = gio::spawn_blocking(move || {
                    work.into_iter().filter(|(src, dst)| copy_tree(src, dst).is_ok()).collect::<Vec<_>>()
                }).await.unwrap_or_default();
                record_undo(&u2, UndoOp { kind: UndoKind::Copy, pairs: done, created_dir: false });
            });
        }));
    }
    {
        let u = ui.clone();
        add("pin", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            crate::pins::toggle(&selected_paths(&t));
        }));
    }
    {
        let u = ui.clone();
        add("make-link", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            let srcs = selected_paths(&t);
            let Some(dir) = tab_path(&t) else { return };
            let made = create_links(&srcs, &dir);
            if !made.is_empty() {
                record_undo(&u, UndoOp { kind: UndoKind::Link, pairs: srcs.iter().cloned().zip(made.iter().cloned()).collect(), created_dir: false });
                select_after(&t, made);
            }
        }));
    }
    {
        let u = ui.clone();
        add("empty-trash", Rc::new(move || {
            let trash = glib::user_data_dir().join("Trash");
            let empty = Rc::new(move || {
                let t = trash.clone();
                std::thread::spawn(move || {
                    for sub in ["files", "info", "expunged"] {
                        let Ok(rd) = std::fs::read_dir(t.join(sub)) else { continue };
                        for e in rd.flatten() {
                            let p = e.path();
                            if std::fs::symlink_metadata(&p).map_or(false, |m| m.is_dir()) { let _ = std::fs::remove_dir_all(&p); } else { let _ = std::fs::remove_file(&p); }
                        }
                    }
                });
            });
            if Settings::load().confirm_delete {
                movable_dialog(&u.win, &i18n::tr("mn_empty_trash"), &i18n::tr("mn_empty_trash_q"), &i18n::tr("cannot_undo"), Some(&i18n::tr("mn_empty_trash_ok")), Some(empty));
            } else {
                empty();
            }
        }));
    }

    // ---- Exibir ----
    { let b = h.b_side.clone(); add("toggle-sidebar", Rc::new(move || b.set_active(!b.is_active()))); }
    { let b = h.b_tree.clone(); add("sidebar-tree", Rc::new(move || b.set_active(true))); }
    { let b = h.b_tree.clone(); add("sidebar-places", Rc::new(move || b.set_active(false))); }
    { let b = h.b_prev.clone(); add("toggle-preview", Rc::new(move || b.set_active(!b.is_active()))); }
    { let b = h.b_loc.clone(); add("edit-location", Rc::new(move || b.emit_clicked())); }
    { let b = h.b_thumbs.clone(); add("toggle-thumbnails", Rc::new(move || b.emit_clicked())); }
    {
        let st = h.status.clone();
        st.set_visible(Settings::load().show_statusbar);
        add("toggle-statusbar", Rc::new(move || {
            let on = !st.is_visible();
            st.set_visible(on);
            let mut c = Settings::load();
            c.show_statusbar = on;
            c.save();
        }));
    }
    {
        let u = ui.clone();
        add("reset-view", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            set_view_mode(&u, &t, false, false);
            if let Some(p) = tab_path(&t) {
                let mut f = u.folders.borrow_mut();
                f.folders.remove(&p.to_string_lossy().into_owned());
                f.save();
            }
        }));
    }

    // ---- Ir ----
    {
        let u = ui.clone();
        add("go-templates", Rc::new(move || {
            let p = glib::user_special_dir(glib::UserDirectory::Templates).unwrap_or_else(|| glib::home_dir().join("Modelos"));
            if p.is_dir() { navigate(&u, &gio::File::for_path(p)); }
        }));
    }
    {
        let u = ui.clone();
        add("split-same-location", Rc::new(move || {
            let Some(t) = current(&u) else { return };
            if let Some(p) = other_pane_path(&t) { navigate(&u, &gio::File::for_path(p)); }
        }));
    }
    {
        let u = ui.clone();
        add("split-switch-pane", Rc::new(move || {
            let Some(g) = current_group(&u) else { return };
            if g.panes.borrow().len() == 2 { let n = 1 - g.active.get().min(1); activate_pane(&u, &g, n); }
        }));
    }

    // ---- Abas (só atalhos, como no Nemo) ----
    let tab_step = |u: Rc<Ui>, delta: isize, move_it: bool| -> Rc<dyn Fn()> {
        Rc::new(move || {
            let n = u.nb.n_pages() as isize;
            let Some(c) = u.nb.current_page().map(|x| x as isize) else { return };
            if n < 2 { return; }
            if move_it {
                let np = (c + delta).clamp(0, n - 1);
                if np != c { if let Some(pg) = u.nb.nth_page(Some(c as u32)) { u.nb.reorder_child(&pg, Some(np as u32)); } }
            } else {
                u.nb.set_current_page(Some((c + delta).rem_euclid(n) as u32));
            }
        })
    };
    add("tabs-prev", tab_step(ui.clone(), -1, false));
    add("tabs-next", tab_step(ui.clone(), 1, false));
    add("tabs-move-left", tab_step(ui.clone(), -1, true));
    add("tabs-move-right", tab_step(ui.clone(), 1, true));

    // ---- Ajuda ----
    {
        let op = h.open_prefs.clone();
        add("shortcuts", Rc::new(move || { crate::prefs::request_category("shortcuts"); op(); }));
    }
}

// ---------- criar pasta e renomear no próprio lugar ----------

pub(super) fn new_folder(u: &Rc<Ui>) {
    let Some(t) = current(u) else { return };
    let Some(base) = tab_path(&t) else { return };
    let name = i18n::tr("new_folder");
    let mut cand = base.join(&name);
    let mut n = 1u32;
    while cand.exists() { cand = base.join(format!("{name} {n}")); n += 1; }
    if std::fs::create_dir_all(&cand).is_err() { return; }
    record_undo(u, UndoOp { kind: UndoKind::Created, pairs: vec![(PathBuf::new(), cand.clone())], created_dir: true });
    select_after(&t, vec![cand.clone()]);
    inline_rename(u, &t, cand);
}

fn find_label(w: &gtk::Widget, name: &str) -> Option<gtk::Label> {
    if let Some(l) = w.downcast_ref::<gtk::Label>() { if l.text() == name && l.is_mapped() { return Some(l.clone()); } }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(l) = find_label(&ch, name) { return Some(l); }
        c = ch.next_sibling();
    }
    None
}

// Rola a lista até o item (se já estiver na lista ordenada) para ele existir como widget e ficar à vista.
fn scroll_to_path(t: &Tab, path: &Path) { scroll_to_path_flags(t, path, gtk::ListScrollFlags::NONE); }

// Devolve o foco do teclado ao item (sem alterar a seleção): ao fechar o campo de nome, o foco voltava ao primeiro
// item e a página subia até o topo.
fn focus_item(t: &Tab, path: &Path) { scroll_to_path_flags(t, path, gtk::ListScrollFlags::FOCUS); }

fn scroll_to_path_flags(t: &Tab, path: &Path, flags: gtk::ListScrollFlags) {
    let pos = (0..t.sel.n_items()).find(|&i| {
        t.sel.item(i).and_downcast::<gio::FileInfo>()
            .and_then(|f| f.attribute_object("standard::file").and_downcast::<gio::File>())
            .and_then(|f| f.path()).map_or(false, |p| p == path)
    });
    let Some(pos) = pos else { return };
    if t.list_view.get() { t.list.scroll_to(pos, None::<&gtk::ColumnViewColumn>, flags, None); }
    else { t.grid.scroll_to(pos, flags, None); }
}

// Troca o nome do item por um campo de texto, na própria grade/lista. Enter ou sair do campo confirma, Esc cancela.
// O item pode demorar um instante para aparecer (pasta recém-criada): tenta por ~1 s, rolando até ele a cada tentativa
// (a pasta pode voltar ao topo quando o item novo entra na lista ordenada).
pub(super) fn inline_rename(u: &Rc<Ui>, t: &Rc<Tab>, path: PathBuf) {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
    let (u, t) = (u.clone(), t.clone());
    let tries = Cell::new(0u32);
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        scroll_to_path(&t, &path); // item fora da tela não tem widget ainda
        if let Some(label) = find_label(t.stack.upcast_ref(), &name) {
            begin_edit(&u, &t, &path, &name, &label);
            // o foco no campo e novas atualizações da pasta podem mexer na rolagem: confirma depois que assentou
            let (t2, p2) = (t.clone(), path.clone());
            if t.list_view.get() { glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || scroll_to_path(&t2, &p2)); }
            return glib::ControlFlow::Break;
        }
        tries.set(tries.get() + 1);
        if tries.get() > 20 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
}

// Campo de edição do nome: na lista, um Entry no lugar do nome; na grade, um popover com TextView que quebra linha e
// cresce até caber o nome inteiro, por cima dos ícones vizinhos (o usuário vê tudo o que está digitando).
enum Editor { Line(gtk::Entry), Wrap(gtk::Popover, gtk::TextView) }

impl Editor {
    fn text(&self) -> String {
        match self {
            Editor::Line(e) => e.text().to_string(),
            Editor::Wrap(_, tv) => { let b = tv.buffer(); b.text(&b.start_iter(), &b.end_iter(), false).replace(['\n', '\r'], "") }
        }
    }
}

fn begin_edit(u: &Rc<Ui>, t: &Rc<Tab>, path: &Path, name: &str, label: &gtk::Label) {
    let Some(parent) = label.parent().and_downcast::<gtk::Box>() else { return };
    let stem = if path.is_dir() { name.chars().count() } else { Path::new(name).file_stem().map_or(0, |s| s.to_string_lossy().chars().count()) } as i32;
    let editor = Rc::new(if t.list_view.get() {
        let entry = gtk::Entry::builder().text(name).hexpand(true).build();
        parent.insert_child_after(&entry, Some(label));
        label.set_visible(false);
        Editor::Line(entry)
    } else {
        let tv = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false)
            .top_margin(4).bottom_margin(4).left_margin(6).right_margin(6).build();
        tv.buffer().set_text(name);
        // ScrolledWindow dá ao popover uma altura estável: cresce com as linhas (até um limite) em vez de depender
        // da medida do TextView com quebra de linha, que fazia o popover sumir em nomes longos
        let sw = gtk::ScrolledWindow::builder().child(&tv).hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(240)
            .build();
        sw.set_size_request(parent.width().max(label.width()).max(160) + 24, -1);
        tv.set_hexpand(true);
        // altura = a que o texto ocupa na largura real do campo; reajusta a cada digitação
        let fit = { let (sw, tv) = (sw.clone(), tv.clone()); let w = parent.width().max(label.width()).max(160) + 24;
            move || {
                // mede o texto com a mesma largura útil do campo (largura − margens − folga), quebrando por caractere se preciso
                let b = tv.buffer();
                let text = b.text(&b.start_iter(), &b.end_iter(), false);
                let lay = tv.create_pango_layout(Some(&text));
                lay.set_width((w - 12 - 6) * gtk::pango::SCALE);
                lay.set_wrap(gtk::pango::WrapMode::WordChar);
                sw.set_min_content_height((lay.pixel_size().1 + 8 + 6).min(240));
            } };
        fit();
        { let fit = fit.clone(); tv.buffer().connect_changed(move |_| fit()); }
        glib::idle_add_local_once(fit);
        let pop = gtk::Popover::builder().has_arrow(false).autohide(false).position(gtk::PositionType::Bottom).child(&sw).build();
        pop.add_css_class("menu");
        // preso à grade (não à célula): a célula pode ser reciclada enquanto se edita e levaria o popover junto
        pop.set_parent(&t.grid);
        if let Some(r) = label.compute_bounds(&t.grid) {
            pop.set_pointing_to(Some(&gdk::Rectangle::new(r.x() as i32, r.y() as i32, r.width() as i32, r.height() as i32)));
            pop.set_offset(0, -(r.height() as i32) - 4);
        }
        label.set_opacity(0.0); // mantém o espaço do nome; o campo fica por cima
        Editor::Wrap(pop, tv)
    });
    let done = Rc::new(Cell::new(false));
    if let Some(app) = u.win.application() { crate::shortcuts::suspend(&app); }
    // clique em qualquer outro lugar da janela (o campo, em popover, é outra superfície e não passa por aqui) sai do modo
    let outside = gtk::GestureClick::new();
    outside.set_button(0);
    outside.set_propagation_phase(gtk::PropagationPhase::Capture);
    u.win.add_controller(outside.clone());
    let finish = {
        let (u, t, editor, label, parent, done, outside) = (u.clone(), t.clone(), editor.clone(), label.clone(), parent.clone(), done.clone(), outside.clone());
        let (path, name) = (path.to_path_buf(), name.to_string());
        Rc::new(move |commit: bool| {
            if done.replace(true) { return; }
            u.win.remove_controller(&outside);
            if let Some(app) = u.win.application() { crate::shortcuts::apply(&app); }
            let new = editor.text().trim().to_string();
            match &*editor {
                Editor::Line(e) => { parent.remove(e); label.set_visible(true); }
                Editor::Wrap(p, _) => { p.popdown(); p.unparent(); label.set_opacity(1.0); }
            }
            if !commit || new.is_empty() || new == name || new.contains('/') { focus_item(&t, &path); return; }
            let Some(dir) = path.parent() else { return };
            let dest = dir.join(&new);
            if dest.symlink_metadata().is_ok() {
                movable_dialog(&u.win, &i18n::tr("rename"), &i18n::tr("mn_rename_exists"), "", None, None);
                return;
            }
            match std::fs::rename(&path, &dest) {
                Ok(()) => {
                    record_undo(&u, UndoOp { kind: UndoKind::Rename, pairs: vec![(path.clone(), dest.clone())], created_dir: false });
                    select_after(&t, vec![dest.clone()]);
                    // a lista se reordena e pode voltar ao topo: reapresenta o item depois que ela assentar
                    for ms in [120u64, 400] {
                        let (t, d) = (t.clone(), dest.clone());
                        glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || scroll_to_path(&t, &d));
                    }
                }
                Err(e) => movable_dialog(&u.win, &i18n::tr("rename"), &i18n::tr("mn_rename_failed"), &e.to_string(), None, None),
            }
        })
    };
    // O campo não pode ser removido de dentro dos próprios sinais dele (ativar, Esc, perder o foco): o GTK ainda está
    // usando o widget naquele instante e passava a gerar "gtk_widget_get_parent: assertion 'GTK_IS_WIDGET'" sem parar.
    // Por isso o término é adiado para o próximo ciclo ocioso.
    let later = |f: &Rc<dyn Fn(bool)>, commit: bool| { let f = f.clone(); glib::idle_add_local_once(move || f(commit)); };
    let finish: Rc<dyn Fn(bool)> = finish;
    {
        let (f, editor, win) = (finish.clone(), editor.clone(), u.win.clone());
        outside.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::None); // não consome o clique: ele ainda age no que foi clicado
            if let Editor::Line(e) = &*editor {
                // na lista o campo é um Entry dentro da própria janela: clicar nele não sai do modo
                if let Some(w) = win.pick(x, y, gtk::PickFlags::DEFAULT) { if &w == e.upcast_ref::<gtk::Widget>() || w.is_ancestor(e) { return; } }
            }
            later(&f, true);
        });
    }
    let keys = gtk::EventControllerKey::new();
    match &*editor {
        Editor::Line(entry) => {
            { let f = finish.clone(); entry.connect_activate(move |_| later(&f, true)); }
            { let f = finish.clone(); keys.connect_key_pressed(move |_, k, _, _| { if k == gdk::Key::Escape { later(&f, false); glib::Propagation::Stop } else { glib::Propagation::Proceed } }); }
            entry.add_controller(keys);
            let focus = gtk::EventControllerFocus::new();
            { let f = finish; focus.connect_leave(move |_| later(&f, true)); }
            entry.add_controller(focus);
            entry.grab_focus();
            entry.select_region(0, stem);
        }
        Editor::Wrap(pop, tv) => {
            // captura: Enter confirma (sem quebrar linha) e Esc cancela antes de o TextView/popover tratarem a tecla
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            { let f = finish.clone(); keys.connect_key_pressed(move |_, k, _, m| {
                if k == gdk::Key::Escape { later(&f, false); glib::Propagation::Stop }
                else if matches!(k, gdk::Key::Return | gdk::Key::KP_Enter) && !m.contains(gdk::ModifierType::SHIFT_MASK) { later(&f, true); glib::Propagation::Stop }
                else { glib::Propagation::Proceed }
            }); }
            tv.add_controller(keys);
            let focus = gtk::EventControllerFocus::new();
            // clicar fora (perder o foco) confirma; perdas nos primeiros instantes (a grade reassentando o foco) só devolvem o foco
            let born = std::time::Instant::now();
            { let (f, tv) = (finish, tv.clone()); focus.connect_leave(move |_| {
                if born.elapsed() < std::time::Duration::from_millis(400) { let tv = tv.clone(); glib::idle_add_local_once(move || { tv.grab_focus(); }); }
                else { later(&f, true) }
            }); }
            tv.add_controller(focus);
            pop.popup();
            tv.grab_focus();
            let b = tv.buffer();
            b.select_range(&b.start_iter(), &b.iter_at_offset(stem));
        }
    }
}
