// Página "Plugins" das preferências: filtro, lista (Estado | Nome | Descrição | Origem | Configuração),
// Ativar todos / Desativar todos / Excluir / Aplicar, e a janela de configuração gerada do manifesto.
// As mudanças de estado só valem ao clicar em Aplicar. Regra: nenhum widget é destruído dentro de sinal dele mesmo
// (fechar janelas e remover itens passam por `idle_add_local_once`).
use crate::{i18n, icons, plugins::{self, Info, Plugin}, settings::Settings};
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};

mod entry {
    use super::*;

    mod imp {
        use super::*;

        #[derive(Default, glib::Properties)]
        #[properties(wrapper_type = super::PEntry)]
        pub struct PEntry {
            #[property(get, set)]
            pub enabled: Cell<bool>,
            pub info: RefCell<Option<Info>>,
        }

        #[glib::object_subclass]
        impl ObjectSubclass for PEntry {
            const NAME: &'static str = "GavetaPluginEntry";
            type Type = super::PEntry;
        }

        #[glib::derived_properties]
        impl ObjectImpl for PEntry {}
    }

    glib::wrapper! { pub struct PEntry(ObjectSubclass<imp::PEntry>); }

    impl PEntry {
        pub fn new(info: Info, enabled: bool) -> Self {
            let e: Self = glib::Object::builder().property("enabled", enabled).build();
            e.imp().info.replace(Some(info));
            e
        }
        pub fn info(&self) -> Info { self.imp().info.borrow().clone().unwrap() }
        pub fn plugin(&self) -> Plugin { self.info().plugin }
    }
}
use entry::PEntry;

fn tooltip(i: &Info) -> String {
    let p = &i.plugin;
    let mut t = vec![format!("{} — {}", p.id, p.man.version)];
    if !p.man.permissions.is_empty() { t.push(i18n::trf("plugin_permissions", &[("list", &p.man.permissions.join(", "))])); }
    if let Some(f) = &i.failed { t.push(format!("⚠ {f}")); }
    for w in p.problems.iter().chain(p.warnings.iter()) { t.push(format!("⚠ {w}")); }
    t.join("\n")
}

fn key_sorter(f: fn(&PEntry) -> String) -> gtk::CustomSorter {
    gtk::CustomSorter::new(move |a, b| {
        let k = |o: &glib::Object| o.downcast_ref::<PEntry>().map(|e| f(e).to_lowercase()).unwrap_or_default();
        k(a).cmp(&k(b)).into()
    })
}

fn text_column(title: &str, width: i32, expand: bool, get: fn(&PEntry) -> String) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, i| {
        i.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build()));
    });
    let tip = title == i18n::tr("col_name");
    f.connect_bind(move |_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(e), Some(l)) = (li.item().and_downcast::<PEntry>(), li.child().and_downcast::<gtk::Label>()) {
            l.set_label(&get(&e));
            if tip { l.set_tooltip_text(Some(&tooltip(&e.info()))); }
        }
    });
    let c = gtk::ColumnViewColumn::new(Some(title), Some(f));
    if expand { c.set_expand(true); } else { c.set_fixed_width(width); }
    c.set_resizable(true);
    c.set_sorter(Some(&key_sorter(get)));
    c
}

pub fn page(cfg: Rc<RefCell<Settings>>, win: &gtk::Window, on_change: Rc<dyn Fn()>) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).vexpand(true).build();
    let heading = gtk::Label::builder().label(i18n::tr("plugins_heading")).xalign(0.0).build();
    heading.add_css_class("heading");
    root.append(&heading);

    let search = gtk::SearchEntry::builder().placeholder_text(i18n::tr("plugins_filter")).hexpand(true).build();
    root.append(&search);

    let store = gio::ListStore::new::<PEntry>();
    let apply = gtk::Button::with_label(&i18n::tr("apply"));
    apply.add_css_class("suggested-action");
    apply.set_sensitive(false);
    let fill = {
        let (store, apply, cfg) = (store.clone(), apply.clone(), cfg.clone());
        move || {
            store.remove_all();
            let on = cfg.borrow().plugins_enabled.clone();
            for info in plugins::list() {
                let enabled = !info.plugin.broken() && on.contains(&info.plugin.id);
                let e = PEntry::new(info, enabled);
                let a = apply.clone();
                e.connect_enabled_notify(move |_| a.set_sensitive(true));
                store.append(&e);
            }
            apply.set_sensitive(false);
        }
    };
    fill();

    let cv = gtk::ColumnView::new(None::<gtk::SingleSelection>);
    let needle: Rc<RefCell<String>> = Rc::default();
    let filter = gtk::CustomFilter::new({
        let needle = needle.clone();
        move |o| {
            let n = needle.borrow();
            if n.is_empty() { return true; }
            let Some(e) = o.downcast_ref::<PEntry>() else { return true };
            let p = e.plugin();
            [p.name(), p.description(), p.origin()].iter().any(|s| s.to_lowercase().contains(n.as_str()))
        }
    });
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let sorted = gtk::SortListModel::new(Some(filtered), cv.sorter());
    let sel = gtk::SingleSelection::new(Some(sorted));
    sel.set_autoselect(false);
    sel.set_can_unselect(true);
    {
        let (needle, filter) = (needle.clone(), filter.clone());
        search.connect_search_changed(move |s| {
            *needle.borrow_mut() = s.text().to_lowercase();
            filter.changed(gtk::FilterChange::Different);
        });
    }

    // Estado
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, i| {
        let c = gtk::CheckButton::new();
        c.set_halign(gtk::Align::Center);
        i.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&c));
    });
    f.connect_bind(|_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(e), Some(c)) = (li.item().and_downcast::<PEntry>(), li.child().and_downcast::<gtk::CheckButton>()) else { return };
        c.set_sensitive(!e.plugin().broken());
        let b = e.bind_property("enabled", &c, "active").bidirectional().sync_create().build();
        unsafe { c.set_data("binding", b); }
    });
    f.connect_unbind(|_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        if let Some(c) = li.child() {
            unsafe { if let Some(b) = c.steal_data::<glib::Binding>("binding") { b.unbind(); } }
        }
    });
    let col_on = gtk::ColumnViewColumn::new(Some(&i18n::tr("col_state")), Some(f));
    col_on.set_fixed_width(80);

    let col_name = text_column(&i18n::tr("col_name"), 200, false, |e| e.plugin().name());
    let col_desc = text_column(&i18n::tr("col_description"), 0, true, |e| e.plugin().description());
    let col_origin = text_column(&i18n::tr("col_origin"), 140, false, |e| e.plugin().origin());

    // Configuração: sem título; botão de engrenagem só nos plugins com `[[setting]]`
    let f = gtk::SignalListItemFactory::new();
    {
        let win = win.clone();
        f.connect_setup(move |_, i| {
            let li = i.downcast_ref::<gtk::ListItem>().unwrap();
            let b = gtk::Button::builder().halign(gtk::Align::Center).build();
            b.add_css_class("flat");
            b.set_child(Some(&gtk::Image::from_gicon(&icons::themed(&["emblem-system-symbolic", "preferences-system-symbolic"], true))));
            b.set_tooltip_text(Some(&i18n::tr("plugin_configure")));
            let (lw, win) = (li.downgrade(), win.clone());
            b.connect_clicked(move |_| {
                let Some(e) = lw.upgrade().and_then(|l| l.item()).and_downcast::<PEntry>() else { return };
                open_settings(&win, e.plugin());
            });
            li.set_child(Some(&b));
        });
    }
    f.connect_bind(|_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(e), Some(b)) = (li.item().and_downcast::<PEntry>(), li.child()) { b.set_visible(e.plugin().has_settings()); }
    });
    let col_cfg = gtk::ColumnViewColumn::new(None, Some(f));
    col_cfg.set_fixed_width(70);

    for c in [&col_on, &col_name, &col_desc, &col_origin, &col_cfg] { cv.append_column(c); }
    cv.set_model(Some(&sel));
    cv.sort_by_column(Some(&col_name), gtk::SortType::Ascending);
    root.append(&gtk::ScrolledWindow::builder().child(&cv).vexpand(true).min_content_height(260).build());

    let empty = gtk::Label::builder().label(i18n::trf("plugins_empty", &[("dir", &plugins::plugins_dir().to_string_lossy())])).xalign(0.0).wrap(true).selectable(true).build();
    empty.add_css_class("dim-label");
    empty.set_visible(store.n_items() == 0);
    root.append(&empty);

    // botões
    let on_all = gtk::Button::with_label(&i18n::tr("enable_all"));
    let off_all = gtk::Button::with_label(&i18n::tr("disable_all"));
    let delete = gtk::Button::with_label(&i18n::tr("delete"));
    delete.set_sensitive(false);
    let open_dir = gtk::Button::with_label(&i18n::tr("plugins_open_folder"));
    let row = gtk::Box::builder().spacing(8).build();
    let spacer = gtk::Box::builder().hexpand(true).build();
    for w in [on_all.upcast_ref::<gtk::Widget>(), off_all.upcast_ref(), delete.upcast_ref(), open_dir.upcast_ref(), spacer.upcast_ref(), apply.upcast_ref()] { row.append(w); }
    root.append(&row);
    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    status.add_css_class("dim-label");
    root.append(&status);

    open_dir.connect_clicked(|_| {
        let d = plugins::plugins_dir();
        let _ = std::fs::create_dir_all(&d);
        let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(d).uri(), gio::AppLaunchContext::NONE);
    });
    for (btn, on) in [(&on_all, true), (&off_all, false)] {
        let store = store.clone();
        btn.connect_clicked(move |_| {
            for i in 0..store.n_items() {
                if let Some(e) = store.item(i).and_downcast::<PEntry>() { if !e.plugin().broken() { e.set_enabled(on); } }
            }
        });
    }
    {
        let d = delete.clone();
        sel.connect_selected_notify(move |s| d.set_sensitive(s.selected_item().is_some()));
    }
    {
        let (win, sel, store, cfg, status, on_change, empty) = (win.clone(), sel.clone(), store.clone(), cfg.clone(), status.clone(), on_change.clone(), empty.clone());
        delete.connect_clicked(move |_| {
            let Some(e) = sel.selected_item().and_downcast::<PEntry>() else { return };
            let p = e.plugin();
            let d = gtk::AlertDialog::builder()
                .message(i18n::trf("plugin_delete_one", &[("name", &p.name())]).as_str())
                .detail(i18n::trf("plugin_delete_detail", &[("dir", &p.dir.to_string_lossy())]).as_str()).build();
            let (cancel, del) = (i18n::tr("cancel"), i18n::tr("delete"));
            d.set_buttons(&[&cancel, &del]);
            d.set_cancel_button(0);
            d.set_default_button(0);
            let (store, cfg, status, on_change, empty) = (store.clone(), cfg.clone(), status.clone(), on_change.clone(), empty.clone());
            d.choose(Some(&win), gio::Cancellable::NONE, move |r| {
                if !matches!(r, Ok(1)) { return; }
                match plugins::delete_plugin(&p.id) {
                    Ok(()) => {
                        { let mut c = cfg.borrow_mut(); c.plugins_enabled.retain(|x| x != &p.id); c.save(); plugins::reload(&c); }
                        if let Some(pos) = store.find(&e) { store.remove(pos); }
                        empty.set_visible(store.n_items() == 0);
                        status.set_text(&i18n::tr("plugin_deleted"));
                        on_change();
                    }
                    Err(err) => status.set_text(&i18n::trf("delete_failed", &[("errors", &err)])),
                }
            });
        });
    }
    {
        let (cfg, store, on_change, status) = (cfg.clone(), store.clone(), on_change.clone(), status.clone());
        apply.connect_clicked(move |b| {
            let mut on: Vec<String> = vec![];
            for i in 0..store.n_items() {
                if let Some(e) = store.item(i).and_downcast::<PEntry>() { if e.enabled() && !e.plugin().broken() { on.push(e.plugin().id); } }
            }
            {
                let mut c = cfg.borrow_mut();
                c.plugins_enabled = on;
                c.save();
                plugins::reload(&c);
            }
            on_change();
            b.set_sensitive(false);
            status.set_text(&i18n::tr("changes_applied"));
        });
    }
    root
}

// ---------------------------------------------------------------- janela de configuração (gerada do manifesto)

type Getter = Box<dyn Fn() -> toml::Value>;

fn field(p: &Plugin, s: &plugins::Setting, cur: &toml::Value, win: &gtk::Window) -> (gtk::Widget, Getter) {
    let str_of = |v: &toml::Value| v.as_str().map(str::to_string).unwrap_or_default();
    match s.kind.as_str() {
        "switch" => {
            let w = gtk::Switch::builder().active(cur.as_bool().unwrap_or(false)).halign(gtk::Align::End).valign(gtk::Align::Center).build();
            let w2 = w.clone();
            (w.upcast(), Box::new(move || toml::Value::Boolean(w2.is_active())))
        }
        "number" => {
            let (min, max) = (s.min.unwrap_or(f64::MIN / 2.0).max(-1e12), s.max.unwrap_or(1e12));
            let step = s.step.unwrap_or(1.0);
            let w = gtk::SpinButton::with_range(min, max, step);
            w.set_digits(if step.fract() == 0.0 { 0 } else { 2 });
            w.set_value(cur.as_float().or_else(|| cur.as_integer().map(|i| i as f64)).unwrap_or(0.0));
            let w2 = w.clone();
            let int = step.fract() == 0.0;
            (w.upcast(), Box::new(move || if int { toml::Value::Integer(w2.value() as i64) } else { toml::Value::Float(w2.value()) }))
        }
        "choice" => {
            let labels: Vec<String> = s.choices.iter().map(|c| p.tr(c.label())).collect();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let w = gtk::DropDown::from_strings(&refs);
            let cur = str_of(cur);
            w.set_selected(s.choices.iter().position(|c| c.value() == cur).unwrap_or(0) as u32);
            let (w2, vals): (_, Vec<String>) = (w.clone(), s.choices.iter().map(|c| c.value().to_string()).collect());
            (w.upcast(), Box::new(move || toml::Value::String(vals.get(w2.selected() as usize).cloned().unwrap_or_default())))
        }
        "folder" | "file" => {
            let ent = gtk::Entry::builder().text(str_of(cur)).hexpand(true).placeholder_text(p.tr(&s.placeholder)).build();
            let btn = gtk::Button::with_label(&i18n::tr("plugin_choose"));
            let (e2, win, folder) = (ent.clone(), win.clone(), s.kind == "folder");
            btn.connect_clicked(move |_| {
                let dlg = gtk::FileDialog::new();
                let e3 = e2.clone();
                let done = move |r: Result<gio::File, glib::Error>| { if let Some(p) = r.ok().and_then(|f| f.path()) { e3.set_text(&p.to_string_lossy()); } };
                if folder { dlg.select_folder(Some(&win), gio::Cancellable::NONE, done); } else { dlg.open(Some(&win), gio::Cancellable::NONE, done); }
            });
            let b = gtk::Box::builder().spacing(6).build();
            b.append(&ent);
            b.append(&btn);
            (b.upcast(), Box::new(move || toml::Value::String(ent.text().to_string())))
        }
        kind => {
            let w: gtk::Editable = if kind == "password" {
                let e = gtk::PasswordEntry::builder().show_peek_icon(true).hexpand(true).build();
                e.set_text(&str_of(cur));
                e.upcast()
            } else {
                gtk::Entry::builder().text(str_of(cur)).hexpand(true).placeholder_text(p.tr(&s.placeholder)).build().upcast()
            };
            let w2 = w.clone();
            (w.upcast(), Box::new(move || toml::Value::String(w2.text().to_string())))
        }
    }
}

pub fn open_settings(parent: &gtk::Window, p: Plugin) {
    let win = gtk::Window::builder().transient_for(parent).modal(true).default_width(480)
        .title(i18n::trf("plugin_settings_title", &[("name", &p.name())])).build();
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    let values = p.values();
    let mut getters: Vec<(String, Getter)> = vec![];
    for s in &p.man.setting {
        let cur = values.get(&s.key).cloned().unwrap_or_else(|| p.default_of(s));
        let (w, g) = field(&p, s, &cur, &win);
        let item = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        let label = p.tr(&s.label);
        let title = gtk::Label::builder().label(if label.is_empty() { s.key.clone() } else { label }).xalign(0.0).build();
        if s.kind == "switch" {
            // interruptor ao lado do título
            let r = gtk::Box::builder().spacing(10).build();
            title.set_hexpand(true);
            r.append(&title);
            r.append(&w);
            item.append(&r);
        } else {
            item.append(&title);
            item.append(&w);
        }
        if !s.description.is_empty() {
            let d = gtk::Label::builder().label(p.tr(&s.description)).xalign(0.0).wrap(true).build();
            d.add_css_class("dim-label");
            item.append(&d);
        }
        col.append(&item);
        getters.push((s.key.clone(), g));
    }
    let sc = gtk::ScrolledWindow::builder().child(&col).vexpand(true).min_content_height(160).max_content_height(560).propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never).build();
    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).margin_start(16).margin_end(16).margin_bottom(14).build();
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    let save = gtk::Button::with_label(&i18n::tr("plugin_save"));
    save.add_css_class("suggested-action");
    btns.append(&cancel);
    btns.append(&save);
    let outer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    outer.append(&sc);
    outer.append(&btns);
    win.set_child(Some(&outer));
    let close = { let w = win.downgrade(); move || { let w = w.clone(); glib::idle_add_local_once(move || { if let Some(w) = w.upgrade() { w.close(); } }); } };
    { let c = close.clone(); cancel.connect_clicked(move |_| c()); }
    let getters = Rc::new(getters);
    save.connect_clicked(move |_| {
        let map: BTreeMap<String, toml::Value> = getters.iter().map(|(k, g)| (k.clone(), g())).collect();
        if let Err(e) = p.save_values(&map) { eprintln!("plugin {}: não foi possível gravar as configurações: {e}", p.id); }
        plugins::values_changed(&p.id);
        close();
    });
    win.present();
}
