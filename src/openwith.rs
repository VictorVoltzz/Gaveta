// "Abrir com": listas de aplicativos por tipo de arquivo, o seletor reutilizável (janela "Outro aplicativo…" e
// aba "Abrir com" das Propriedades) e o lançamento dos aplicativos.
use crate::i18n::{tr, trf};
use gtk::{gio, glib, prelude::*};
use std::{cell::{Cell, RefCell}, collections::HashSet, path::{Path, PathBuf}, rc::Rc};

pub fn content_type_of(p: &Path) -> String {
    gio::File::for_path(p)
        .query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).ok()
        .and_then(|i| i.content_type()).map(|c| c.to_string())
        .unwrap_or_else(|| if p.is_dir() { "inode/directory".into() } else { "application/octet-stream".into() })
}

// Tipo comum da seleção (o do primeiro item, se forem todos iguais; senão também o do primeiro).
pub fn common_type(paths: &[PathBuf]) -> String {
    paths.first().map(|p| content_type_of(p)).unwrap_or_default()
}

fn id_of(a: &gio::AppInfo) -> String { a.id().map(|s| s.to_string()).unwrap_or_else(|| a.name().to_string()) }

pub fn default_app(ct: &str) -> Option<gio::AppInfo> { gio::AppInfo::default_for_type(ct, false) }

pub fn recommended(ct: &str) -> Vec<gio::AppInfo> {
    let mut seen = HashSet::new();
    gio::AppInfo::recommended_for_type(ct).into_iter().filter(|a| seen.insert(id_of(a))).collect()
}

// Todos os outros aplicativos do sistema que aparecem em menus.
pub fn others(ct: &str) -> Vec<gio::AppInfo> {
    let skip: HashSet<String> = recommended(ct).iter().chain(default_app(ct).iter()).map(id_of).collect();
    let mut seen = HashSet::new();
    let mut v: Vec<gio::AppInfo> = gio::AppInfo::all().into_iter().filter(|a| a.should_show() && !skip.contains(&id_of(a)) && seen.insert(id_of(a))).collect();
    v.sort_by_key(|a| a.display_name().to_lowercase());
    v
}

pub fn app_by_id(id: &str) -> Option<gio::AppInfo> {
    gio::DesktopAppInfo::new(id).map(|d| d.upcast::<gio::AppInfo>())
}

pub fn launch(parent: Option<&gtk::Window>, app: &gio::AppInfo, paths: &[PathBuf]) {
    let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
    if let Err(e) = app.launch(&files, gio::AppLaunchContext::NONE) {
        let msg = trf("error_generic", &[("error", &e.to_string())]);
        gtk::AlertDialog::builder().message(msg.as_str()).build().show(parent);
    }
}

// ---------------------------------------------------------------- seletor

pub struct Chooser {
    pub root: gtk::Box,
    selected: Rc<RefCell<Option<gio::AppInfo>>>,
}

impl Chooser {
    pub fn selected(&self) -> Option<gio::AppInfo> { self.selected.borrow().clone() }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Sec { Default, Recommended, Other }

fn section_header(title: &str, collapsed: bool) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);
    row.set_cursor_from_name(Some("pointer"));
    let b = gtk::Box::builder().spacing(6).margin_top(4).margin_bottom(4).margin_start(8).margin_end(8).build();
    let arrow = gtk::Image::from_gicon(&crate::icons::themed(&[if collapsed { "pan-end-symbolic" } else { "pan-down-symbolic" }], true));
    arrow.set_pixel_size(12);
    arrow.add_css_class("dim-label");
    let l = gtk::Label::builder().label(title).xalign(0.0).hexpand(true).build();
    l.add_css_class("heading");
    b.append(&arrow);
    b.append(&l);
    row.set_child(Some(&b));
    row
}

fn app_row(a: &gio::AppInfo) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let b = gtk::Box::builder().spacing(10).margin_top(4).margin_bottom(4).margin_start(18).margin_end(8).build();
    let icon = a.icon().unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
    b.append(&gtk::Image::builder().pixel_size(28).gicon(&icon).build());
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).valign(gtk::Align::Center).build();
    col.append(&gtk::Label::builder().label(a.display_name().as_str()).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
    if let Some(d) = a.description().filter(|d| !d.is_empty()) {
        let l = gtk::Label::builder().label(d.as_str()).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        l.add_css_class("dim-label");
        col.append(&l);
    }
    b.append(&col);
    row.set_child(Some(&b));
    row
}

// `with_ok`: chamado quando o usuário dá duplo clique num aplicativo (o diálogo trata como OK).
pub fn chooser(parent: &gtk::Window, ct: &str, on_pick: Rc<dyn Fn(bool)>, on_activate: Option<Rc<dyn Fn()>>) -> Chooser {
    let ct = ct.to_string();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
    let selected: Rc<RefCell<Option<gio::AppInfo>>> = Rc::new(RefCell::new(None));
    let extra: Rc<RefCell<Vec<gio::AppInfo>>> = Rc::new(RefCell::new(vec![])); // aplicativos escolhidos pelo botão de pasta
    let collapsed: Rc<RefCell<HashSet<Sec>>> = Rc::new(RefCell::new(HashSet::new()));
    let rows: Rc<RefCell<Vec<Result<gio::AppInfo, Sec>>>> = Rc::new(RefCell::new(vec![]));
    let busy = Rc::new(Cell::new(false));

    let top = gtk::Box::builder().spacing(6).build();
    let filter = gtk::SearchEntry::builder().hexpand(true).placeholder_text(tr("filter_apps")).build();
    let pick = gtk::Button::builder().icon_name("folder-open-symbolic").tooltip_text(tr("choose_program")).build();
    top.append(&filter);
    top.append(&pick);
    root.append(&top);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.add_css_class("navigation-sidebar");
    root.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).min_content_height(260).build());

    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    status.add_css_class("dim-label");
    let (b_add, b_rm, b_def, b_reset) = (
        gtk::Button::with_label(&tr("add_to_list")), gtk::Button::with_label(&tr("remove_from_list")),
        gtk::Button::with_label(&tr("set_default")), gtk::Button::with_label(&tr("restore_defaults")),
    );
    let bar = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).max_children_per_line(4).column_spacing(6).row_spacing(6).homogeneous(false).build();
    for b in [&b_add, &b_rm, &b_def, &b_reset] { bar.append(b); }
    root.append(&bar);
    root.append(&status);

    let rebuild: Rc<dyn Fn()> = {
        let (list, ct, sel, extra, coll, rows, filter, busy, onp) = (list.clone(), ct.clone(), selected.clone(), extra.clone(), collapsed.clone(), rows.clone(), filter.clone(), busy.clone(), on_pick.clone());
        let b = (b_add.clone(), b_rm.clone(), b_def.clone());
        Rc::new(move || {
            busy.set(true);
            let keep = sel.borrow().as_ref().map(id_of);
            while let Some(r) = list.row_at_index(0) { list.remove(&r); }
            rows.borrow_mut().clear();
            let q = filter.text().to_lowercase();
            let filtering = !q.is_empty();
            let matches = |a: &gio::AppInfo| !filtering || a.display_name().to_lowercase().contains(&q) || id_of(a).to_lowercase().contains(&q);
            let def = default_app(&ct);
            let def_id = def.as_ref().map(id_of);
            let rec: Vec<gio::AppInfo> = recommended(&ct).into_iter().filter(|a| Some(id_of(a)) != def_id).collect();
            let rec_ids: HashSet<String> = rec.iter().map(id_of).collect();
            let mut oth = others(&ct);
            for e in extra.borrow().iter() {
                let id = id_of(e);
                if Some(&id) != def_id.as_ref() && !rec_ids.contains(&id) && !oth.iter().any(|o| id_of(o) == id) { oth.insert(0, e.clone()); }
            }
            let mut reselect: Option<i32> = None;
            let mut idx = 0i32;
            for (sec, title, apps) in [
                (Sec::Default, tr("current_default_app"), def.into_iter().collect::<Vec<_>>()),
                (Sec::Recommended, tr("recommended_apps"), rec),
                (Sec::Other, tr("other_apps"), oth),
            ] {
                let apps: Vec<gio::AppInfo> = apps.into_iter().filter(|a| matches(a)).collect();
                if apps.is_empty() { continue; }
                let is_coll = !filtering && coll.borrow().contains(&sec);
                list.append(&section_header(&title, is_coll));
                rows.borrow_mut().push(Err(sec));
                idx += 1;
                if is_coll { continue; }
                for a in apps {
                    if keep.as_deref() == Some(id_of(&a).as_str()) && reselect.is_none() { reselect = Some(idx); }
                    list.append(&app_row(&a));
                    rows.borrow_mut().push(Ok(a));
                    idx += 1;
                }
            }
            if let Some(i) = reselect { if let Some(r) = list.row_at_index(i) { list.select_row(Some(&r)); } }
            else { *sel.borrow_mut() = None; }
            busy.set(false);
            let has = sel.borrow().is_some();
            for x in [&b.0, &b.1, &b.2] { x.set_sensitive(has); }
            onp(has);
        })
    };

    {
        let (sel, rows, onp, busy) = (selected.clone(), rows.clone(), on_pick.clone(), busy.clone());
        let (b_add, b_rm, b_def) = (b_add.clone(), b_rm.clone(), b_def.clone());
        list.connect_row_selected(move |_, row| {
            if busy.get() { return; }
            let app = row.and_then(|r| rows.borrow().get(r.index() as usize).and_then(|e| e.as_ref().ok().cloned()));
            let has = app.is_some();
            for x in [&b_add, &b_rm, &b_def] { x.set_sensitive(has); }
            *sel.borrow_mut() = app;
            onp(has);
        });
    }
    {
        // clicar num cabeçalho recolhe/expande a seção; duplo clique num aplicativo = OK
        let (rows, coll, rb) = (rows.clone(), collapsed.clone(), rebuild.clone());
        let click = gtk::GestureClick::builder().button(1).build();
        let l = list.clone();
        click.connect_released(move |g, n, _, y| {
            let Some(row) = l.row_at_y(y as i32) else { return };
            let entry = rows.borrow().get(row.index() as usize).cloned();
            match entry {
                Some(Err(sec)) => {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    { let mut c = coll.borrow_mut(); if !c.remove(&sec) { c.insert(sec); } }
                    let rb = rb.clone();
                    glib::idle_add_local_once(move || rb()); // o cabeçalho clicado é destruído pela remontagem
                }
                Some(Ok(_)) if n == 2 => { if let Some(f) = &on_activate { f(); } }
                _ => {}
            }
        });
        list.add_controller(click);
    }
    { let rb = rebuild.clone(); filter.connect_search_changed(move |_| rb()); }

    // botão de pasta: escolher um programa que não está na lista
    {
        let (w, ex, sel, rb, st, ct) = (parent.clone(), extra.clone(), selected.clone(), rebuild.clone(), status.clone(), ct.clone());
        pick.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::new();
            dlg.set_title(&tr("choose_program"));
            if Path::new("/usr/bin").is_dir() { dlg.set_initial_folder(Some(&gio::File::for_path("/usr/bin"))); }
            let (ex, sel, rb, st, _ct) = (ex.clone(), sel.clone(), rb.clone(), st.clone(), ct.clone());
            dlg.open(Some(&w), gio::Cancellable::NONE, move |r| {
                let Ok(f) = r else { return };
                let Some(path) = f.path() else { return };
                let app: Option<gio::AppInfo> = if path.extension().map_or(false, |e| e == "desktop") {
                    gio::DesktopAppInfo::from_filename(&path).map(|d| d.upcast())
                } else {
                    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                    gio::AppInfo::create_from_commandline(glib::shell_quote(&path).to_string_lossy().as_ref(), name.as_deref(), gio::AppInfoCreateFlags::NONE).ok()
                };
                match app {
                    Some(a) => {
                        *sel.borrow_mut() = Some(a.clone());
                        ex.borrow_mut().insert(0, a);
                        rb();
                        st.set_text("");
                    }
                    None => st.set_text(&trf("error_generic", &[("error", &path.display().to_string())])),
                }
            });
        });
    }

    let report = {
        let st = status.clone();
        move |r: Result<(), glib::Error>, ok: &str| st.set_text(&match r { Ok(()) => ok.to_string(), Err(e) => trf("error_generic", &[("error", e.message())]) })
    };
    {
        let (sel, ct, rb, rp) = (selected.clone(), ct.clone(), rebuild.clone(), report.clone());
        b_add.connect_clicked(move |_| {
            let Some(a) = sel.borrow().clone() else { return };
            rp(a.add_supports_type(&ct), &tr("added_to_list"));
            rb();
        });
    }
    {
        let (sel, ct, rb, rp, st) = (selected.clone(), ct.clone(), rebuild.clone(), report.clone(), status.clone());
        b_rm.connect_clicked(move |_| {
            let Some(a) = sel.borrow().clone() else { return };
            if !a.can_remove_supports_type() { st.set_text(&tr("cannot_remove_from_list")); return; }
            rp(a.remove_supports_type(&ct), &tr("removed_from_list"));
            rb();
        });
    }
    {
        let (sel, ct, rb, rp) = (selected.clone(), ct.clone(), rebuild.clone(), report.clone());
        b_def.connect_clicked(move |_| {
            let Some(a) = sel.borrow().clone() else { return };
            rp(a.set_as_default_for_type(&ct), &tr("default_updated"));
            rb();
        });
    }
    {
        let (ct, rb, st) = (ct.clone(), rebuild.clone(), status.clone());
        b_reset.connect_clicked(move |_| {
            gio::AppInfo::reset_type_associations(&ct);
            st.set_text(&tr("defaults_restored"));
            rb();
        });
    }

    rebuild();
    Chooser { root, selected }
}

// Janela "Abrir com": mostra o seletor e, no OK, abre os arquivos no aplicativo escolhido.
pub fn dialog(parent: &gtk::Window, paths: Vec<PathBuf>) {
    if paths.is_empty() { return; }
    let ct = common_type(&paths);
    let win = gtk::Window::builder().transient_for(parent).modal(true).title(tr("open_with")).default_width(520).default_height(560).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_start(14).margin_end(14).margin_top(14).margin_bottom(14).build();
    let name = if paths.len() == 1 { paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { crate::i18n::trn("selected_summary", paths.len() as u64) };
    root.append(&gtk::Label::builder().label(trf("choose_app_for", &[("name", &name)])).xalign(0.0).wrap(true).build());
    let ok = gtk::Button::with_label(&tr("ok"));
    ok.add_css_class("suggested-action");
    ok.set_sensitive(false);
    let ch: Rc<RefCell<Option<Rc<Chooser>>>> = Rc::new(RefCell::new(None));
    let do_ok: Rc<dyn Fn()> = {
        let (ch, w, p) = (ch.clone(), win.clone(), paths.clone());
        let par = parent.clone();
        Rc::new(move || {
            if let Some(a) = ch.borrow().as_ref().and_then(|c| c.selected()) { launch(Some(&par), &a, &p); w.close(); }
        })
    };
    let chooser = Rc::new({
        let ok = ok.clone();
        chooser(&win, &ct, Rc::new(move |has| ok.set_sensitive(has)), Some(do_ok.clone()))
    });
    *ch.borrow_mut() = Some(chooser.clone());
    chooser.root.set_vexpand(true);
    root.append(&chooser.root);
    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let cancel = gtk::Button::with_label(&tr("cancel"));
    { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
    { let f = do_ok.clone(); ok.connect_clicked(move |_| f()); }
    btns.append(&cancel);
    btns.append(&ok);
    root.append(&btns);
    win.set_child(Some(&root));
    win.present();
}
