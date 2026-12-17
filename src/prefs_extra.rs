// Páginas maiores das preferências: editor do mosaico, marcadores e favoritos, idiomas e seletor de tema.
use crate::{bookmarks::{BookmarksData, EntryItem}, i18n, icon, icons, settings::{self, Mosaic, Settings}};
use gtk::{gdk, glib, prelude::*};
use std::{cell::{Cell, RefCell}, path::{Path, PathBuf}, rc::Rc};

pub type Cfg = Rc<RefCell<Settings>>;

// ---------------------------------------------------------------- tema GTK

fn theme_dirs() -> Vec<PathBuf> {
    let mut v = vec![glib::home_dir().join(".themes"), glib::user_data_dir().join("themes")];
    v.extend(glib::system_data_dirs().into_iter().map(|d| d.join("themes")));
    v
}

// Temas que trazem uma pasta gtk-4.0, mais os embutidos no GTK.
pub fn gtk_themes() -> Vec<String> {
    let mut names: Vec<String> = ["Adwaita", "Adwaita-dark", "HighContrast", "HighContrastInverse"].iter().map(|s| s.to_string()).collect();
    for d in theme_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if e.path().join("gtk-4.0").is_dir() {
                let n = e.file_name().to_string_lossy().into_owned();
                if !names.contains(&n) { names.push(n); }
            }
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    names
}

// Lista com busca por digitação: o primeiro item é "Padrão do sistema".
pub fn theme_selector(cfg: &Cfg) -> gtk::Box {
    let themes = gtk_themes();
    let mut labels = vec![i18n::tr("theme_system")];
    labels.extend(themes.iter().cloned());
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dd = gtk::DropDown::from_strings(&refs);
    dd.set_enable_search(true);
    dd.set_expression(Some(&gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<&gtk::Expression>, "string")));
    dd.set_hexpand(true);
    let cur = cfg.borrow().gtk_theme.clone();
    if let Some(i) = themes.iter().position(|t| *t == cur) { dd.set_selected(i as u32 + 1); }
    {
        let (c, th) = (cfg.clone(), themes.clone());
        dd.connect_selected_notify(move |d| {
            let name = if d.selected() == 0 { String::new() } else { th.get(d.selected() as usize - 1).cloned().unwrap_or_default() };
            settings::apply_theme(&name);
            let mut s = c.borrow_mut();
            s.gtk_theme = name;
            s.save();
        });
    }
    let hint = gtk::Label::builder().label(i18n::tr("theme_hint")).xalign(0.0).wrap(true).build();
    hint.add_css_class("dim-label");
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    b.append(&dd);
    b.append(&hint);
    b
}

// ---------------------------------------------------------------- idiomas

pub fn languages_page(cfg: &Cfg, win: &gtk::Window) -> gtk::Box {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).vexpand(true).build();
    let help = gtk::Label::builder().label(i18n::tr("lang_help")).xalign(0.0).wrap(true).build();
    help.add_css_class("dim-label");
    page.append(&help);

    let search = gtk::SearchEntry::new();
    page.append(&search);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::Single);

    let sys_code = i18n::resolve_system();
    let mut rows: Vec<(String, String)> = vec![(String::new(), i18n::trf("lang_system", &[("name", &i18n::endonym(&sys_code))]))];
    let mut cats: Vec<(String, String)> = i18n::catalogs().into_iter().map(|c| { let n = i18n::endonym(&c); (c, n) }).collect();
    cats.sort_by_key(|(_, n)| n.to_lowercase());
    rows.extend(cats);
    let cur = cfg.borrow().language.clone();
    for (code, name) in &rows {
        let row = gtk::ListBoxRow::new();
        row.set_widget_name(code);
        row.set_child(Some(&gtk::Label::builder().label(name).xalign(0.0).margin_start(10).margin_end(10).margin_top(6).margin_bottom(6).build()));
        list.append(&row);
        if cur.eq_ignore_ascii_case(code) { list.select_row(Some(&row)); }
    }
    {
        let s = search.clone();
        list.set_filter_func(move |row| {
            let q = s.text().to_lowercase();
            q.is_empty() || row.child().and_downcast::<gtk::Label>().map_or(true, |l| l.text().to_lowercase().contains(&q))
        });
        let l = list.clone();
        search.connect_search_changed(move |_| l.invalidate_filter());
    }
    let note = gtk::Label::builder().xalign(0.0).wrap(true).build();
    note.add_css_class("dim-label");
    {
        let (c, n) = (cfg.clone(), note.clone());
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let code = row.widget_name().to_string();
            let mut s = c.borrow_mut();
            if s.language == code { return; }
            s.language = code;
            s.save();
            n.set_text(&i18n::tr("lang_restart_hint"));
        });
    }
    let sc = gtk::ScrolledWindow::builder().child(&list).vexpand(true).min_content_height(200).build();
    page.append(&sc);
    page.append(&note);

    let btns = gtk::Box::builder().spacing(8).build();
    let open = gtk::Button::with_label(&i18n::tr("lang_open_folder"));
    open.connect_clicked(|_| {
        let d = i18n::languages_dir();
        let _ = std::fs::create_dir_all(&d);
        let _ = gtk::gio::AppInfo::launch_default_for_uri(&gtk::gio::File::for_path(d).uri(), gtk::gio::AppLaunchContext::NONE);
    });
    let reopen = gtk::Button::with_label(&i18n::tr("lang_reopen"));
    reopen.add_css_class("suggested-action");
    {
        let (w, n) = (win.clone(), note.clone());
        reopen.connect_clicked(move |_| { if !i18n::relaunch(&w) { n.set_text(&i18n::tr("lang_restart_fail")); } });
    }
    btns.append(&open);
    btns.append(&reopen);
    page.append(&btns);
    page
}

// ---------------------------------------------------------------- marcadores e favoritos

fn confirm(parent: &gtk::Window, title: &str, msg: &str, on_ok: Rc<dyn Fn()>) {
    let dlg = gtk::Window::builder().transient_for(parent).modal(true).title(title).default_width(380).build();
    let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    bx.append(&gtk::Label::builder().label(msg).wrap(true).xalign(0.0).build());
    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    let ok = gtk::Button::with_label(&i18n::tr("remove_selected"));
    ok.add_css_class("destructive-action");
    { let d = dlg.clone(); cancel.connect_clicked(move |_| d.close()); }
    { let d = dlg.clone(); ok.connect_clicked(move |_| { d.close(); on_ok(); }); }
    btns.append(&cancel);
    btns.append(&ok);
    bx.append(&btns);
    dlg.set_child(Some(&bx));
    dlg.present();
}

#[derive(Clone, Copy, PartialEq)]
enum Kind { Bookmarks, Favorites }

fn list_of(d: &mut BookmarksData, k: Kind) -> &mut Vec<EntryItem> {
    if k == Kind::Bookmarks { &mut d.bookmarks } else { &mut d.favorites }
}

pub fn bookmarks_page(win: &gtk::Window, on_apply: Rc<dyn Fn()>) -> gtk::Box {
    let data = Rc::new(RefCell::new(BookmarksData::load()));
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();

    // sincronização e importação
    let sync = gtk::CheckButton::with_label(&i18n::tr("sync_bookmarks_nemo"));
    sync.set_active(data.borrow().sync_nemo);
    page.append(&sync);
    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    status.add_css_class("dim-label");

    let lists: Vec<(Kind, gtk::ListBox)> = [Kind::Bookmarks, Kind::Favorites].into_iter().map(|k| {
        let l = gtk::ListBox::new();
        l.set_selection_mode(gtk::SelectionMode::Multiple);
        l.add_css_class("boxed-list");
        (k, l)
    }).collect();

    let rb_cell: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let rebuild: Rc<dyn Fn()> = {
        let (d, ls, rb_cell) = (data.clone(), lists.clone(), rb_cell.clone());
        let busy = Rc::new(Cell::new(false));
        Rc::new(move || {
            busy.set(true);
            for (k, lb) in &ls {
                lb.remove_all();
                let items: Vec<EntryItem> = list_of(&mut d.borrow_mut(), *k).clone();
                for (i, it) in items.iter().enumerate() {
                    let row = gtk::ListBoxRow::new();
                    let hb = gtk::Box::builder().spacing(10).margin_start(10).margin_end(10).margin_top(6).margin_bottom(6).build();
                    let chk = gtk::CheckButton::new();
                    chk.set_active(it.enabled);
                    let (d2, k2) = (d.clone(), *k);
                    chk.connect_toggled(move |c| { if let Some(e) = list_of(&mut d2.borrow_mut(), k2).get_mut(i) { e.enabled = c.is_active(); } });
                    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
                    let name = if it.label.is_empty() { Path::new(&it.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| it.path.clone()) } else { it.label.clone() };
                    col.append(&gtk::Label::builder().label(&name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
                    let p = gtk::Label::builder().label(&it.path).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
                    p.add_css_class("dim-label");
                    col.append(&p);
                    hb.append(&chk);
                    hb.append(&col);
                    row.set_child(Some(&hb));
                    {
                        let (d3, k3, rbc) = (d.clone(), *k, rb_cell.clone());
                        crate::reorder::attach(&row, if *k == Kind::Bookmarks { "pref-bookmarks" } else { "pref-favorites" }, i, Rc::new(move |from, dst, after| {
                            crate::reorder::move_item(list_of(&mut d3.borrow_mut(), k3), from, dst, after);
                            if let Some(rb) = rbc.borrow().as_ref() { rb(); }
                        }));
                    }
                    lb.append(&row);
                }
            }
            busy.set(false);
        })
    };
    *rb_cell.borrow_mut() = Some(rebuild.clone());
    rebuild();

    let imp_btn = gtk::Button::with_label(&i18n::tr("import_nemo_bookmarks"));
    {
        let (d, rb, st, ap) = (data.clone(), rebuild.clone(), status.clone(), on_apply.clone());
        imp_btn.connect_clicked(move |_| {
            let (b, f) = d.borrow_mut().import_from_nemo();
            rb();
            ap();
            let mut msg = i18n::trf("imported_bookmarks", &[("b", &b.to_string()), ("f", &f.to_string())]);
            if !crate::bookmarks::favorites_available() { msg.push(' '); msg.push_str(&i18n::tr("favorites_unavailable")); }
            st.set_text(&msg);
        });
    }
    {
        let (d, rb, st, ap) = (data.clone(), rebuild.clone(), status.clone(), on_apply.clone());
        sync.connect_toggled(move |c| {
            d.borrow_mut().set_sync(c.is_active());
            rb();
            ap();
            st.set_text(&i18n::tr(if c.is_active() { "sync_on_note" } else { "sync_off_note" }));
        });
    }
    imp_btn.set_halign(gtk::Align::Start);
    page.append(&imp_btn);
    page.append(&status);

    // as duas listas, cada uma com seus botões
    for (k, lb) in &lists {
        let title = gtk::Label::builder().label(i18n::tr(if *k == Kind::Bookmarks { "bookmarks" } else { "favorites" })).xalign(0.0).build();
        title.add_css_class("heading");
        page.append(&title);
        page.append(&gtk::ScrolledWindow::builder().child(lb).min_content_height(110).max_content_height(110).build());
        let bar = gtk::Box::builder().spacing(8).build();
        let (b_all, b_none, b_rm) = (
            gtk::Button::with_label(&i18n::tr("select_all")),
            gtk::Button::with_label(&i18n::tr("unselect_all")),
            gtk::Button::with_label(&i18n::tr("remove_selected")),
        );
        for (btn, on) in [(&b_all, true), (&b_none, false)] {
            let (d, rb, kk) = (data.clone(), rebuild.clone(), *k);
            btn.connect_clicked(move |_| { for e in list_of(&mut d.borrow_mut(), kk).iter_mut() { e.enabled = on; } rb(); });
        }
        {
            let (d, rb, kk, l, w) = (data.clone(), rebuild.clone(), *k, lb.clone(), win.clone());
            b_rm.connect_clicked(move |_| {
                let idx: Vec<usize> = l.selected_rows().iter().map(|r| r.index() as usize).collect();
                if idx.is_empty() { return; }
                let (d2, rb2) = (d.clone(), rb.clone());
                confirm(&w, &i18n::tr("confirm_remove_title"), &i18n::trf("confirm_remove_msg", &[("n", &idx.len().to_string())]), Rc::new(move || {
                    let mut dd = d2.borrow_mut();
                    let v = list_of(&mut dd, kk);
                    let mut sorted = idx.clone();
                    sorted.sort_unstable_by(|a, b| b.cmp(a));
                    for i in sorted { if i < v.len() { v.remove(i); } }
                    drop(dd);
                    rb2();
                }));
            });
        }
        bar.append(&b_all);
        bar.append(&b_none);
        bar.append(&b_rm);
        page.append(&bar);
    }

    let apply = gtk::Button::with_label(&i18n::tr("apply_changes"));
    apply.add_css_class("suggested-action");
    apply.set_halign(gtk::Align::End);
    {
        let (d, st) = (data.clone(), status.clone());
        apply.connect_clicked(move |_| {
            d.borrow().save();
            on_apply();
            st.set_text(&i18n::tr("changes_applied"));
        });
    }
    page.append(&apply);
    page
}

// ---------------------------------------------------------------- editor do mosaico

const BOX_PX: i32 = 240;
const GRID: f32 = 20.0; // divisões da grade (snap de 5%)

pub fn mosaic_editor(cfg: &Cfg, on_refresh: Rc<dyn Fn()>) -> gtk::Box {
    let state = Rc::new(RefCell::new(cfg.borrow().mosaic_now()));
    let snap = Rc::new(Cell::new(true));

    // fundo: o ícone de pasta do tema; por cima, uma área transparente com grade, cruz, círculo e as três peças
    let bg = gtk::Image::from_gicon(&icons::themed(&["folder"], false));
    bg.set_pixel_size(BOX_PX);
    let area = gtk::DrawingArea::builder().content_width(BOX_PX).content_height(BOX_PX).build();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&bg));
    overlay.add_overlay(&area);
    let frame = gtk::Frame::new(None);
    frame.set_child(Some(&overlay));
    frame.set_halign(gtk::Align::Start);
    frame.set_valign(gtk::Align::Start);
    frame.set_overflow(gtk::Overflow::Hidden);

    let readout = gtk::Label::builder().xalign(0.0).build();
    readout.add_css_class("dim-label");
    let update_readout = {
        let (st, r) = (state.clone(), readout.clone());
        Rc::new(move || { let m = *st.borrow(); r.set_text(&format!("X {:.0}%   Y {:.0}%   {:.0}%", m.x * 100.0, m.y * 100.0, m.size * 100.0)); })
    };
    update_readout();

    {
        let (st, sn) = (state.clone(), snap.clone());
        area.set_draw_func(move |a, cr, w, h| {
            let (wf, hf) = (w as f64, h as f64);
            let fg = a.color();
            let (fr, fgc, fb) = (fg.red() as f64, fg.green() as f64, fg.blue() as f64);
            let m = *st.borrow();

            if sn.get() {
                cr.set_line_width(1.0);
                for i in 1..GRID as i32 {
                    let major = i % 5 == 0;
                    cr.set_source_rgba(fr, fgc, fb, if major { 0.26 } else { 0.11 });
                    let (px, py) = ((i as f64 / GRID as f64 * wf).round() + 0.5, (i as f64 / GRID as f64 * hf).round() + 0.5);
                    cr.move_to(px, 0.0); cr.line_to(px, hf);
                    cr.move_to(0.0, py); cr.line_to(wf, py);
                    let _ = cr.stroke();
                }
            }

            // peças do mosaico
            let colors = [(0.25, 0.62, 0.96), (0.95, 0.45, 0.35), (0.30, 0.82, 0.55)];
            for ((cx, cy, ang, side), (r, g, b)) in icon::mosaic_slots(m.x, m.y, m.size).iter().zip(colors) {
                let _ = cr.save();
                cr.translate(*cx as f64 * wf, *cy as f64 * hf);
                cr.rotate((*ang as f64).to_radians());
                let (sw, sh) = (*side as f64 * wf, *side as f64 * hf);
                cr.rectangle(-sw / 2.0, -sh / 2.0, sw, sh);
                cr.set_source_rgba(r, g, b, 0.60);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                cr.set_line_width(1.2);
                let _ = cr.stroke();
                let _ = cr.restore();
            }

            // cruz tracejada pelo ponto central + círculo arrastável
            let (px, py) = (m.x as f64 * wf, m.y as f64 * hf);
            cr.set_source_rgba(0.95, 0.30, 0.30, 0.85);
            cr.set_line_width(1.0);
            cr.set_dash(&[5.0, 4.0], 0.0);
            cr.move_to(px, 0.0); cr.line_to(px, hf);
            cr.move_to(0.0, py); cr.line_to(wf, py);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
            cr.arc(px, py, 7.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.95, 0.30, 0.30, 1.0);
            cr.set_line_width(2.0);
            let _ = cr.stroke();
        });
    }

    // clicar ou arrastar em qualquer ponto leva o círculo até lá
    let drag = gtk::GestureDrag::new();
    {
        let start = Rc::new(Cell::new((0.0f64, 0.0f64)));
        let place = {
            let (st, a, sn, ur) = (state.clone(), area.clone(), snap.clone(), update_readout.clone());
            Rc::new(move |x: f64, y: f64| {
                let (w, h) = (a.width().max(1) as f32, a.height().max(1) as f32);
                let (mut nx, mut ny) = ((x as f32 / w).clamp(0.05, 0.95), (y as f32 / h).clamp(0.05, 0.95));
                if sn.get() { nx = (nx * GRID).round() / GRID; ny = (ny * GRID).round() / GRID; }
                let mut m = *st.borrow();
                m.x = nx;
                m.y = ny;
                *st.borrow_mut() = m;
                icon::set_mosaic(m.x, m.y, m.size);
                a.queue_draw();
                ur();
            })
        };
        let (s1, p1) = (start.clone(), place.clone());
        drag.connect_drag_begin(move |_, x, y| { s1.set((x, y)); p1(x, y); });
        drag.connect_drag_update(move |_, dx, dy| { let (sx, sy) = start.get(); place(sx + dx, sy + dy); });
    }
    area.add_controller(drag);

    // controles
    let controls = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).hexpand(true).build();
    let snap_chk = gtk::CheckButton::with_label(&i18n::tr("snap_grid"));
    snap_chk.set_active(true);
    { let (sn, a) = (snap.clone(), area.clone()); snap_chk.connect_toggled(move |b| { sn.set(b.is_active()); a.queue_draw(); }); }
    controls.append(&snap_chk);

    let sz_row = gtk::Box::builder().spacing(8).build();
    sz_row.append(&gtk::Label::new(Some(&i18n::tr("size_percent"))));
    let adj = gtk::Adjustment::new((state.borrow().size * 100.0) as f64, 40.0, 160.0, 5.0, 10.0, 0.0);
    let scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&adj));
    scale.set_hexpand(true);
    scale.set_draw_value(false);
    let spin = gtk::SpinButton::new(Some(&adj), 5.0, 0); // mesmo ajuste: slider e campo andam juntos
    sz_row.append(&scale);
    sz_row.append(&spin);
    controls.append(&sz_row);
    {
        let (st, a, sn, ur) = (state.clone(), area.clone(), snap.clone(), update_readout.clone());
        adj.connect_value_changed(move |ad| {
            let mut v = ad.value() as f32 / 100.0;
            if sn.get() { v = (v * GRID).round() / GRID; }
            let mut m = *st.borrow();
            m.size = v;
            *st.borrow_mut() = m;
            icon::set_mosaic(m.x, m.y, m.size);
            a.queue_draw();
            ur();
        });
    }
    controls.append(&readout);

    // onde guardar
    let icon_theme = settings::icon_theme_name();
    let r_global = gtk::CheckButton::with_label(&i18n::tr("mosaic_global"));
    let r_theme = gtk::CheckButton::with_label(&i18n::trf("mosaic_theme", &[("name", &icon_theme)]));
    r_theme.set_group(Some(&r_global));
    if cfg.borrow().mosaic_per_theme { r_theme.set_active(true); } else { r_global.set_active(true); }
    { let c = cfg.clone(); r_theme.connect_toggled(move |b| { let mut d = c.borrow_mut(); d.mosaic_per_theme = b.is_active(); d.save(); }); }
    controls.append(&r_global);
    controls.append(&r_theme);

    let m_status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    m_status.add_css_class("dim-label");
    let btns = gtk::Box::builder().spacing(8).build();
    let reset = gtk::Button::with_label(&i18n::tr("reset_default"));
    {
        let (st, a, ad, r, ur) = (state.clone(), area.clone(), adj.clone(), on_refresh.clone(), update_readout.clone());
        reset.connect_clicked(move |_| {
            let def = Mosaic::default();
            *st.borrow_mut() = def;
            ad.set_value((def.size * 100.0) as f64);
            icon::set_mosaic(def.x, def.y, def.size);
            a.queue_draw();
            ur();
            r();
        });
    }
    let save = gtk::Button::with_label(&i18n::tr("save_mosaic"));
    save.add_css_class("suggested-action");
    {
        let (c, st, ms, r) = (cfg.clone(), state.clone(), m_status.clone(), on_refresh);
        save.connect_clicked(move |_| {
            let m = *st.borrow();
            match c.borrow_mut().save_mosaic(m) {
                Ok(p) => ms.set_text(&i18n::trf("saved_in", &[("path", &p)])),
                Err(e) => ms.set_text(&i18n::trf("save_error", &[("error", &e)])),
            }
            r();
        });
    }
    btns.append(&reset);
    btns.append(&save);
    controls.append(&btns);
    controls.append(&m_status);

    let hint = gtk::Label::builder().label(i18n::tr("mosaic_hint")).xalign(0.0).wrap(true).build();
    hint.add_css_class("dim-label");
    controls.prepend(&hint);

    let root = gtk::Box::builder().spacing(18).build();
    root.append(&frame);
    root.append(&controls);
    let _ = gdk::Display::default();
    root
}
