// Preferências dos cantos personalizados (página Aparência).
use crate::{corners::{self, ShapedBin}, i18n, settings::Settings};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

type Cfg = Rc<RefCell<Settings>>;

// Seletor de preset com busca por digitação e uma amostra do formato ao lado do nome.
fn preset_dropdown(current: &str, on_select: Rc<dyn Fn(String)>) -> (gtk::DropDown, Vec<String>) {
    let all = corners::presets();
    let mut ids: Vec<String> = vec!["css".into()];
    let mut names: Vec<String> = vec![i18n::tr("corner_css")];
    for p in &all { ids.push(p.id.clone()); names.push(corners::display_name(p)); }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let dd = gtk::DropDown::from_strings(&refs);
    dd.set_enable_search(true);
    dd.set_expression(Some(&gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<&gtk::Expression>, "string")));
    if let Some(i) = ids.iter().position(|i| i == current) { dd.set_selected(i as u32); }

    let by_name: Rc<HashMap<String, String>> = Rc::new(names.iter().cloned().zip(ids.iter().cloned()).collect());
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let sw_child = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sw_child.set_size_request(14, 8);
        let swatch = ShapedBin::new(&sw_child, "");
        swatch.set_bg_classes(&["gv-swatch"]);
        swatch.set_zoom(0.55);
        swatch.set_size_request(40, 30);
        let row = gtk::Box::builder().spacing(10).build();
        row.append(&swatch);
        row.append(&gtk::Label::builder().xalign(0.0).hexpand(true).valign(gtk::Align::Center).build());
        item.set_child(Some(&row));
    });
    {
        let by_name = by_name.clone();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(name) = item.item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()) else { return };
            let Some(row) = item.child() else { return };
            if let Some(sw) = row.first_child().and_downcast::<ShapedBin>() {
                sw.set_preset(by_name.get(&name).and_then(|id| corners::find(id)));
            }
            if let Some(l) = row.last_child().and_downcast::<gtk::Label>() { l.set_text(&name); }
        });
    }
    dd.set_factory(Some(&factory));
    dd.set_list_factory(Some(&factory));
    let ids2 = ids.clone();
    dd.connect_selected_notify(move |d| { if let Some(id) = ids2.get(d.selected() as usize) { on_select(id.clone()); } });
    (dd, ids)
}

// Seletor do modo de mesclagem das peças do canto.
fn blend_dropdown(current: &str, on_select: Rc<dyn Fn(String)>) -> gtk::DropDown {
    let names: Vec<String> = corners::BLEND_MODES.iter().map(|(_, k)| i18n::tr(k)).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let dd = gtk::DropDown::from_strings(&refs);
    dd.set_size_request(170, -1);
    if let Some(i) = corners::BLEND_MODES.iter().position(|(id, _)| *id == current) { dd.set_selected(i as u32); }
    dd.connect_selected_notify(move |d| {
        if let Some((id, _)) = corners::BLEND_MODES.get(d.selected() as usize) { on_select(id.to_string()); }
    });
    dd
}

pub fn section(cfg: &Cfg) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();

    // modo
    let modes = [("css", "corner_mode_css"), ("theme", "corner_mode_theme"), ("custom", "corner_mode_custom")];
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(6).build();
    let first: Rc<RefCell<Option<gtk::CheckButton>>> = Rc::new(RefCell::new(None));
    let cur = cfg.borrow().corner_mode.clone();
    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    status.add_css_class("dim-label");

    // uma linha por área
    let areas_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(6).build();
    let mut area_dds: Vec<gtk::DropDown> = vec![];
    let set_area = {
        let c = cfg.clone();
        move |area: &str, id: String| {
            {
                let mut d = c.borrow_mut();
                if id == "css" { d.corner_areas.remove(area); } else { d.corner_areas.insert(area.to_string(), id); }
                d.save();
            }
            corners::apply_all(&c.borrow());
        }
    };
    // posição do preset na lista dos seletores (0 = padrão do tema; os demais seguem a ordem do catálogo)
    let index_of = |id: &str| -> u32 { corners::presets().iter().position(|p| p.id == id).map_or(0, |i| i as u32 + 1) };
    let set_blend = {
        let c = cfg.clone();
        move |area: &str, id: String| {
            {
                let mut d = c.borrow_mut();
                if id == "normal" { d.corner_blends.remove(area); } else { d.corner_blends.insert(area.to_string(), id); }
                d.save();
            }
            corners::apply_all(&c.borrow());
        }
    };
    let dds: Rc<RefCell<Vec<gtk::DropDown>>> = Rc::new(RefCell::new(vec![]));
    let bdds: Rc<RefCell<Vec<gtk::DropDown>>> = Rc::new(RefCell::new(vec![]));
    let all = {
        let d2 = dds.clone();
        // "Todas as áreas": move o seletor de cada área (cada um grava a própria escolha)
        preset_dropdown("css", Rc::new(move |id| { for dd in d2.borrow().iter() { dd.set_selected(index_of(&id)); } })).0
    };
    let all_blend = {
        let d2 = bdds.clone();
        blend_dropdown("normal", Rc::new(move |id| {
            let i = corners::BLEND_MODES.iter().position(|(m, _)| *m == id).unwrap_or(0) as u32;
            for dd in d2.borrow().iter() { dd.set_selected(i); }
        }))
    };
    // cabeçalho das duas colunas de seletores
    let head_row = gtk::Box::builder().spacing(10).build();
    head_row.append(&gtk::Box::builder().hexpand(true).build());
    let blend_head = gtk::Label::builder().label(i18n::tr("blend_mode")).xalign(0.0).build();
    blend_head.add_css_class("dim-label");
    blend_head.set_size_request(170, -1);
    head_row.append(&blend_head);
    areas_box.append(&head_row);
    let all_row = gtk::Box::builder().spacing(10).build();
    all_row.append(&gtk::Label::builder().label(i18n::tr("corner_all_areas")).xalign(0.0).hexpand(true).build());
    all_row.append(&all);
    all_row.append(&all_blend);
    areas_box.append(&all_row);
    areas_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let mut area_bdds: Vec<gtk::DropDown> = vec![];
    for (area, key) in corners::AREA_LIST {
        let row = gtk::Box::builder().spacing(10).build();
        row.append(&gtk::Label::builder().label(i18n::tr(key)).xalign(0.0).hexpand(true).build());
        let curid = cfg.borrow().corner_areas.get(area).cloned().unwrap_or_else(|| "css".into());
        let sa = set_area.clone();
        let (dd, _) = preset_dropdown(&curid, Rc::new(move |id| sa(area, id)));
        row.append(&dd);
        let curblend = cfg.borrow().corner_blends.get(area).cloned().unwrap_or_else(|| "normal".into());
        let sb = set_blend.clone();
        let bdd = blend_dropdown(&curblend, Rc::new(move |id| sb(area, id)));
        row.append(&bdd);
        areas_box.append(&row);
        area_dds.push(dd);
        area_bdds.push(bdd);
    }
    *dds.borrow_mut() = area_dds;
    *bdds.borrow_mut() = area_bdds;
    areas_box.set_sensitive(cur == "custom");

    for (mode, key) in modes {
        let chk = gtk::CheckButton::with_label(&i18n::tr(key));
        let leader = first.borrow().clone();
        match leader { Some(f) => chk.set_group(Some(&f)), None => *first.borrow_mut() = Some(chk.clone()) }
        chk.set_active(cur == mode || (mode == "css" && !["theme", "custom"].contains(&cur.as_str())));
        let (c, ab) = (cfg.clone(), areas_box.clone());
        chk.connect_toggled(move |b| {
            if !b.is_active() { return; }
            { let mut d = c.borrow_mut(); d.corner_mode = mode.to_string(); d.save(); }
            ab.set_sensitive(mode == "custom");
            corners::apply_all(&c.borrow());
        });
        list.append(&chk);
    }
    root.append(&list);
    root.append(&areas_box);

    let btns = gtk::Box::builder().spacing(8).build();
    let open = gtk::Button::with_label(&i18n::tr("corner_open_folder"));
    open.connect_clicked(|_| {
        let d = corners::user_dir();
        let _ = std::fs::create_dir_all(&d);
        let _ = gtk::gio::AppInfo::launch_default_for_uri(&gtk::gio::File::for_path(d).uri(), gtk::gio::AppLaunchContext::NONE);
    });
    let reload = gtk::Button::with_label(&i18n::tr("corner_reload"));
    { let c = cfg.clone(); reload.connect_clicked(move |_| { corners::reload_catalog(); corners::apply_all(&c.borrow()); }); }
    let save = gtk::Button::with_label(&i18n::tr("corner_save_theme"));
    {
        let (c, st) = (cfg.clone(), status.clone());
        save.connect_clicked(move |_| match corners::save_to_theme(&c.borrow()) {
            Ok(p) => st.set_text(&i18n::trf("corner_saved", &[("path", &p.to_string_lossy())])),
            Err(e) => st.set_text(&i18n::trf("corner_save_error", &[("error", &e)])),
        });
    }
    btns.append(&open);
    btns.append(&reload);
    btns.append(&save);
    root.append(&btns);
    root.append(&status);
    let _ = glib::MainContext::default();
    root
}
